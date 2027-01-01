// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in, unregistered Windows stereo system effect. Only the APO host supplies
//! the preset. No device enumeration, registry, file or network access here.
#![allow(non_snake_case)]

// windows' implement macro refers to ::windows_core. Use the workspace re-export.
extern crate self as windows_core;
pub use windows::core::*;

mod contract;
use contract::*;

use nocue_headset::equalizer::{Equalizer, MAX_PRESET_BYTES, Preset, SAMPLE_RATES, StreamEqualizer};
use std::{
    ffi::c_void,
    ptr,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use windows::Win32::{
    Foundation::*,
    Media::{Audio::Apo::*, KernelStreaming::AUDIO_EFFECT_TYPE_EQUALIZER, Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT},
    System::{
        Com::{
            CoTaskMemAlloc, IClassFactory, IClassFactory_Impl,
            StructuredStorage::{PROPVARIANT, PropVariantToString},
        },
        Variant::{VT_BSTR, VT_LPWSTR},
    },
};

// The engine owns the COM module. Track live class factories, effects and
// LockServer references independently so an unbalanced unlock cannot unload it.
static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);
struct Live;
impl Live {
    fn acquire() -> Self {
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
}

#[implement(IClassFactory)]
struct Factory {
    _live: Live,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: COM provides a writable output slot for this call.
        unsafe { out.write(ptr::null_mut()) };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let apo: IEffect = Effect { config: OnceLock::new(), running: Mutex::new(None), _live: Live::acquire() }.into();
        // SAFETY: QueryInterface receives the caller's valid IID and output slot.
        unsafe { apo.query(iid, out).ok() }
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        LOCKS
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| if lock.as_bool() { n.checked_add(1) } else { n.checked_sub(1) })
            .map(|_| ())
            .map_err(|_| E_UNEXPECTED.into())
    }
}

// SAFETY: These two extern definitions are the only COM server exports of this DLL.
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 { S_OK } else { S_FALSE }
}

// SAFETY: Matches the Windows DllGetClassObject ABI.
#[unsafe(no_mangle)]
extern "system" fn DllGetClassObject(class: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if class.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: The COM loader supplies two GUIDs and a writable result pointer.
    unsafe {
        out.write(ptr::null_mut());
        if class.read() != CLASS {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory { _live: Live::acquire() }.into();
        factory.query(iid, out)
    }
}

struct Config {
    preset: Option<String>,
    discovery: bool,
}

struct Running {
    max_frames: u32,
    filter: Option<StreamEqualizer>,
}

// The SDK makes both suggested-format pointers optional. windows 0.101.0's
// IAudioProcessingObject_Impl adapter unconditionally writes to those pointers.
// Keep the SDK's exact method order and ABI, with explicit nullable slots.
// SAFETY: This is the IAudioProcessingObject vtable from audioenginebaseapo.h.
#[interface("fd7f2b29-24d0-4b5c-b177-592c39f9ca10")]
unsafe trait IEffect: IUnknown {
    fn Reset(&self) -> HRESULT;
    fn GetLatency(&self, out: *mut i64) -> HRESULT;
    fn GetRegistrationProperties(&self, out: *mut *mut APO_REG_PROPERTIES) -> HRESULT;
    fn Initialize(&self, size: u32, data: *const u8) -> HRESULT;
    fn IsInputFormatSupported(&self, other: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT;
    fn IsOutputFormatSupported(&self, other: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT;
    fn GetInputChannelCount(&self, out: *mut u32) -> HRESULT;
}

#[implement(IEffect, IAudioProcessingObjectConfiguration, IAudioProcessingObjectRT, IAudioSystemEffects2)]
struct Effect {
    config: OnceLock<Config>,
    // Every access uses try_lock. The audio callback will never wait for setup,
    // reset, teardown or an overlapping callback.
    running: Mutex<Option<Running>>,
    _live: Live,
}

fn config(size: u32, data: *const u8) -> Result<Config> {
    if data.is_null() || (size as usize) < size_of::<APOInitBaseStruct>() {
        return Err(E_INVALIDARG.into());
    }
    // SAFETY: Initialize supplies size readable bytes and a native APO header.
    let header = unsafe { data.cast::<APOInitBaseStruct>().read_unaligned() };
    if header.cbSize != size || header.clsid != CLASS {
        return Err(E_INVALIDARG.into());
    }
    // SAFETY: Exact SDK struct sizes, alignment and the common base have been
    // checked before borrowing the caller's property store. No COM pointer
    // escapes Initialize. SystemEffects2 and 3 share a layout for these fields.
    let (store, discovery) = unsafe {
        if size as usize == size_of::<APOInitSystemEffects2>() && data.cast::<APOInitSystemEffects2>().is_aligned() {
            let init = &*data.cast::<APOInitSystemEffects2>();
            (init.pAPOSystemEffectsProperties.as_ref(), init.InitializeForDiscoveryOnly.as_bool())
        } else if size as usize == size_of::<APOInitSystemEffects>() && data.cast::<APOInitSystemEffects>().is_aligned() {
            ((&*data.cast::<APOInitSystemEffects>()).pAPOSystemEffectsProperties.as_ref(), false)
        } else {
            return Err(E_INVALIDARG.into());
        }
    };
    let Some(store) = store else {
        return Ok(Config { preset: None, discovery });
    };
    // SAFETY: Read one known property while the caller owns its COM references.
    let value = unsafe { store.GetValue(&PRESET) }?;
    Ok(Config { preset: property_text(&value)?, discovery })
}

fn property_text(value: &PROPVARIANT) -> Result<Option<String>> {
    if value.is_empty() {
        return Ok(None);
    }
    if !matches!(value.vt(), VT_LPWSTR | VT_BSTR) {
        return Err(E_INVALIDARG.into());
    }
    if value.vt() == VT_BSTR {
        // SAFETY: The tag selects the owned BSTR. It carries an explicit
        // length, so reject any hidden suffix before C-string conversion.
        let text = unsafe { &value.Anonymous.Anonymous.Anonymous.bstrVal };
        if text.len() > MAX_PRESET_BYTES || text.contains(&0) {
            return Err(E_INVALIDARG.into());
        }
    }
    let mut chars = [0_u16; MAX_PRESET_BYTES + 1];
    // SAFETY: The property owns the source and the bounded output includes the terminator.
    unsafe { PropVariantToString(value, &mut chars) }?;
    let n = chars.iter().position(|&c| c == 0).ok_or(E_INVALIDARG)?;
    let preset = String::from_utf16(&chars[..n]).map_err(|_| E_INVALIDARG)?;
    Preset::parse(&preset).map_err(|_| E_INVALIDARG)?;
    Ok(Some(preset))
}

fn format(media: &IAudioMediaType) -> Result<UNCOMPRESSEDAUDIOFORMAT> {
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    // SAFETY: A live COM media type fills a caller-provided native struct.
    unsafe { media.GetUncompressedAudioFormat(&mut f) }?;
    if f.guidFormatType != KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        || f.dwSamplesPerFrame != 2
        || f.dwBytesPerSampleContainer != 4
        || f.dwValidBitsPerSample != 32
        || !matches!(f.dwChannelMask, 0 | 3)
        || f.fFramesPerSecond.fract() != 0.0
        || !SAMPLE_RATES.contains(&(f.fFramesPerSecond as u32))
    {
        return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
    }
    Ok(f)
}

unsafe fn supported(other: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> Result<()> {
    // SAFETY: Both optional caller-owned media interfaces live through this call.
    let (other, media) = unsafe { (IAudioMediaType::from_raw_borrowed(&other), IAudioMediaType::from_raw_borrowed(&requested)) };
    let media = media.ok_or(E_POINTER)?;
    let f = format(media)?;
    if let Some(other) = other
        && format(other)? != f
    {
        return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
    }
    if !out.is_null() {
        // SAFETY: When requested, transfer one COM reference to the caller.
        unsafe { out.write(media.clone().into_raw()) };
    }
    Ok(())
}

// Only used with plain SDK registration data or a GUID. The caller frees it.
fn com_value<T: Copy>(value: T) -> Result<*mut T> {
    // SAFETY: The COM allocator gives suitably aligned storage for both SDK types.
    unsafe {
        let allocation = CoTaskMemAlloc(size_of::<T>()).cast::<T>();
        if allocation.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        allocation.write(value);
        Ok(allocation)
    }
}

impl IAudioSystemEffects_Impl for Effect_Impl {}

impl IAudioSystemEffects2_Impl for Effect_Impl {
    fn GetEffectsList(&self, ids: *mut *mut GUID, count: *mut u32, _event: HANDLE) -> Result<()> {
        if ids.is_null() || count.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: The caller supplies two writable slots. The preset is immutable
        // after initialization, so there is no change event to signal.
        unsafe {
            ids.write(ptr::null_mut());
            count.write(0);
            if self.config.get().ok_or(APOERR_NOT_INITIALIZED)?.preset.is_some() {
                ids.write(com_value(AUDIO_EFFECT_TYPE_EQUALIZER)?);
                count.write(1);
            }
        }
        Ok(())
    }
}

impl IEffect_Impl for Effect_Impl {
    unsafe fn Initialize(&self, size: u32, data: *const u8) -> HRESULT {
        if self.config.get().is_some() {
            return APOERR_ALREADY_INITIALIZED;
        }
        match config(size, data) {
            Ok(cfg) => self.config.set(cfg).map_or(APOERR_ALREADY_INITIALIZED, |()| S_OK),
            Err(error) => error.code(),
        }
    }
    unsafe fn GetLatency(&self, out: *mut i64) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: The caller supplies a latency output slot.
        unsafe { out.write(0) };
        S_OK
    }
    unsafe fn GetInputChannelCount(&self, out: *mut u32) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: The caller supplies a channel count output slot.
        unsafe { out.write(2) };
        S_OK
    }
    unsafe fn IsInputFormatSupported(&self, other: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        // SAFETY: Forward the host's format arguments unchanged.
        unsafe { supported(other, requested, out) }.into()
    }
    unsafe fn IsOutputFormatSupported(&self, other: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        // SAFETY: Forward the host's format arguments unchanged.
        unsafe { supported(other, requested, out) }.into()
    }
    unsafe fn Reset(&self) -> HRESULT {
        if self.config.get().is_none() {
            return APOERR_NOT_INITIALIZED;
        }
        let Ok(mut state) = self.running.try_lock() else { return APOERR_APO_LOCKED };
        if let Some(filter) = state.as_mut().and_then(|s| s.filter.as_mut()) {
            filter.reset();
        }
        S_OK
    }
    unsafe fn GetRegistrationProperties(&self, out: *mut *mut APO_REG_PROPERTIES) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        let mut props = APO_REG_PROPERTIES {
            clsid: CLASS,
            Flags: APO_FLAG(APO_FLAG_DEFAULT.0 | APO_FLAG_INPLACE.0),
            u32MajorVersion: 1,
            u32MinInputConnections: 1,
            u32MaxInputConnections: 1,
            u32MinOutputConnections: 1,
            u32MaxOutputConnections: 1,
            u32MaxInstances: u32::MAX,
            u32NumAPOInterfaces: 1,
            iidAPOInterfaceList: [IAudioProcessingObject::IID],
            ..Default::default()
        };
        for (dest, source) in [
            (&mut props.szFriendlyName, "noCUE stereo EQ (prototype)"),
            (&mut props.szCopyrightInfo, "noCUE contributors, GPL-3.0-or-later"),
        ] {
            for (c, value) in dest.iter_mut().zip(source.encode_utf16()) {
                *c = value;
            }
        }
        match com_value(props) {
            Ok(pointer) => {
                // SAFETY: Return the COM allocation in the caller's output slot.
                unsafe { out.write(pointer) };
                S_OK
            }
            Err(error) => error.code(),
        }
    }
}

fn connection(list: *const *const APO_CONNECTION_DESCRIPTOR) -> Result<(UNCOMPRESSEDAUDIOFORMAT, u32)> {
    // SAFETY: LockForProcess requires one caller-owned descriptor pointer per
    // connection for this call. The media type is borrowed only while it is live.
    let desc = unsafe { list.as_ref().and_then(|p| p.as_ref()) }.ok_or(E_POINTER)?;
    if desc.u32Signature != DESCRIPTOR || desc.u32MaxFrameCount == 0 || desc.u32MaxFrameCount > 192_000 {
        return Err(APOERR_INVALID_CONNECTION_FORMAT.into());
    }
    Ok((format(desc.pFormat.as_ref().ok_or(E_POINTER)?)?, desc.u32MaxFrameCount))
}

impl IAudioProcessingObjectConfiguration_Impl for Effect_Impl {
    fn LockForProcess(
        &self,
        nin: u32,
        inputs: *const *const APO_CONNECTION_DESCRIPTOR,
        nout: u32,
        outputs: *const *const APO_CONNECTION_DESCRIPTOR,
    ) -> Result<()> {
        let cfg = self.config.get().ok_or(APOERR_NOT_INITIALIZED)?;
        if cfg.discovery {
            return Err(E_UNEXPECTED.into());
        }
        if nin != 1 || nout != 1 {
            return Err(APOERR_NUM_CONNECTIONS_INVALID.into());
        }
        let (input, max_frames) = connection(inputs)?;
        let (output, capacity) = connection(outputs)?;
        if input != output {
            return Err(APOERR_INVALID_CONNECTION_FORMAT.into());
        }
        if max_frames > capacity {
            return Err(APOERR_INVALID_OUTPUT_MAXFRAMECOUNT.into());
        }
        let mut state = self.running.try_lock().map_err(|_| APOERR_APO_LOCKED)?;
        if state.is_some() {
            return Err(APOERR_APO_LOCKED.into());
        }
        let filter = cfg
            .preset
            .as_deref()
            .map(|text| Equalizer::from_preset(input.fFramesPerSecond as u32, text).map(Equalizer::into_stream).map_err(|_| E_INVALIDARG))
            .transpose()?;
        *state = Some(Running { max_frames, filter });
        Ok(())
    }

    fn UnlockForProcess(&self) -> Result<()> {
        let mut state = self.running.try_lock().map_err(|_| APOERR_APO_LOCKED)?;
        state.take().ok_or(APOERR_ALREADY_UNLOCKED)?;
        Ok(())
    }
}

fn valid_property(p: &APO_CONNECTION_PROPERTY) -> bool {
    matches!(p.u32Signature, PROPERTY | PROPERTY_V2)
}

impl IAudioProcessingObjectRT_Impl for Effect_Impl {
    fn CalcInputFrames(&self, count: u32) -> u32 {
        count
    }
    fn CalcOutputFrames(&self, count: u32) -> u32 {
        count
    }

    fn APOProcess(&self, nin: u32, inputs: *const *const APO_CONNECTION_PROPERTY, nout: u32, outputs: *mut *mut APO_CONNECTION_PROPERTY) {
        if nout != 1 {
            return;
        }
        // SAFETY: The engine owns both arrays for the call. Copy the input
        // metadata before borrowing output because in-place processing is legal.
        let (input, output) = unsafe {
            let input = if nin == 1 { inputs.as_ref().and_then(|p| p.as_ref()).copied() } else { None };
            (input, outputs.as_ref().and_then(|p| p.as_mut()))
        };
        let Some(output) = output.filter(|p| valid_property(p)) else { return };
        output.u32ValidFrameCount = 0;
        output.u32BufferFlags = BUFFER_INVALID;
        let Some(input) = input.filter(valid_property) else { return };
        let Ok(mut state) = self.running.try_lock() else { return };
        let Some(run) = state.as_mut() else { return };
        let n = input.u32ValidFrameCount;
        if n > run.max_frames || !matches!(input.u32BufferFlags, BUFFER_VALID | BUFFER_SILENT) {
            return;
        }
        let dest = output.pBuffer as *mut Frame;
        let source = input.pBuffer as *const Frame;
        let silent = input.u32BufferFlags == BUFFER_SILENT;
        if n == 0 {
            output.u32BufferFlags = input.u32BufferFlags;
            return;
        }
        if dest.is_null() || !dest.is_aligned() || (!silent && (source.is_null() || !source.is_aligned())) {
            return;
        }
        // SAFETY: The host provides writable output and, for valid input, readable
        // stereo f32 frames up to the negotiated capacities. n <= 192000, in-place
        // buffers can overlap, and silent input may point at uninitialized memory.
        let frames = unsafe {
            if silent {
                ptr::write_bytes(dest, 0, n as usize);
            } else {
                ptr::copy(source, dest, n as usize);
            }
            std::slice::from_raw_parts_mut(dest, n as usize)
        };
        if let Some(filter) = run.filter.as_mut() {
            filter.process(frames);
        }
        // Silence can still produce a tail from the preceding block.
        output.u32BufferFlags = if silent && frames.iter().all(|v| *v == [0.0, 0.0]) { BUFFER_SILENT } else { BUFFER_VALID };
        output.u32ValidFrameCount = n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PRESET_TEXT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/audio/noCUE-Dialogue.txt"));

    #[test]
    fn validate_the_property_before_loading_the_stream() {
        assert!(matches!(property_text(&PROPVARIANT::default()), Ok(None)));
        assert_eq!(property_text(&PROPVARIANT::from(PRESET_TEXT)).ok().flatten().as_deref(), Some(PRESET_TEXT));
        assert!(property_text(&PROPVARIANT::from(7_u32)).is_err());
        for text in [format!("{PRESET_TEXT}\0hidden"), format!("{PRESET_TEXT}Include: unknown"), " ".repeat(MAX_PRESET_BYTES + 1)] {
            assert!(property_text(&PROPVARIANT::from(text.as_str())).is_err());
        }
    }

    #[test]
    fn malformed_or_unrelated_initializers_never_borrow_a_store() {
        assert!(config(0, ptr::null()).is_err());
        let size = size_of::<APOInitSystemEffects2>() as u32;
        let mut init = APOInitSystemEffects2::default();
        init.APOInit.cbSize = size;
        assert!(config(size, ptr::from_ref(&init).cast()).is_err());
        init.APOInit.clsid = CLASS;
        assert!(config(size - 1, ptr::from_ref(&init).cast()).is_err());
        assert!(config(size, ptr::from_ref(&init).cast()).is_ok_and(|c| c.preset.is_none()));
    }

    #[test]
    fn rejects_unrelated_classes_and_missing_output_slots() {
        let mut result = ptr::null_mut();
        assert_eq!(DllGetClassObject(&GUID::zeroed(), &IClassFactory::IID, &mut result), CLASS_E_CLASSNOTAVAILABLE);
        assert!(result.is_null());
        assert_eq!(DllGetClassObject(&CLASS, &IClassFactory::IID, ptr::null_mut()), E_POINTER);
        assert_eq!(DllGetClassObject(&CLASS, &IAudioProcessingObject::IID, &mut result), E_NOINTERFACE);
        assert!(result.is_null());
    }
}
