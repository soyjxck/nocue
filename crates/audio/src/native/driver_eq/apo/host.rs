// SPDX-License-Identifier: GPL-3.0-or-later
//! Exercise an actual DLL without registering it or enumerating audio devices.
//! Only the sibling nocue_apo.dll and system DLLs are loaded.
#![allow(non_snake_case)]
extern crate self as windows_core;
pub use windows::core::*;

mod contract;
use contract::*;

use nocue_headset::equalizer::{Equalizer, MAX_PRESET_BYTES, Preset};
use std::{
    ffi::c_void,
    io::Read,
    mem::{ManuallyDrop, transmute},
    os::windows::ffi::OsStrExt,
    ptr,
};
use windows::Win32::{
    Foundation::*,
    Media::{
        Audio::{Apo::*, WAVEFORMATEX},
        KernelStreaming::AUDIO_EFFECT_TYPE_EQUALIZER,
        Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    },
    System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IClassFactory, StructuredStorage::PROPVARIANT},
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    UI::Shell::PropertiesSystem::{IPropertyStore, PSCreateMemoryPropertyStore},
};

type TestResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type GetClass = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnload = unsafe extern "system" fn() -> HRESULT;
const DEFAULT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/audio/noCUE-Dialogue.txt"));

#[implement(IAudioMediaType)]
struct Format(UNCOMPRESSEDAUDIOFORMAT);
impl IAudioMediaType_Impl for Format_Impl {
    fn IsCompressedFormat(&self) -> Result<BOOL> {
        Ok(false.into())
    }
    fn IsEqual(&self, _: Ref<IAudioMediaType>) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        ptr::null_mut()
    }
    fn GetUncompressedAudioFormat(&self, out: *mut UNCOMPRESSEDAUDIOFORMAT) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: The queried format is copied to the caller's output slot.
        unsafe { out.write(self.0) };
        Ok(())
    }
}

fn media(rate: f32, channels: u32) -> IAudioMediaType {
    Format(UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        dwSamplesPerFrame: channels,
        dwBytesPerSampleContainer: 4,
        dwValidBitsPerSample: 32,
        fFramesPerSecond: rate,
        dwChannelMask: 3,
    })
    .into()
}

fn create(factory: &IClassFactory, text: Option<&str>, discovery: bool) -> Result<IAudioProcessingObject> {
    // SAFETY: The factory implements the requested interface, the store lives
    // in memory only, and all initialization fields remain alive until return.
    unsafe {
        let apo: IAudioProcessingObject = factory.CreateInstance(None)?;
        let mut raw = ptr::null_mut();
        PSCreateMemoryPropertyStore(&IPropertyStore::IID, &mut raw)?;
        let store = IPropertyStore::from_raw(raw);
        if let Some(value) = text {
            // The Windows memory store may convert a length-prefixed BSTR
            // to a terminated string. Reject hidden text before that conversion.
            if value.contains('\0') {
                return Err(E_INVALIDARG.into());
            }
            store.SetValue(&PRESET, &PROPVARIANT::from(value))?;
            store.Commit()?;
        }
        let size = size_of::<APOInitSystemEffects2>() as u32;
        let mut init = APOInitSystemEffects2 {
            APOInit: APOInitBaseStruct { cbSize: size, clsid: CLASS },
            pAPOSystemEffectsProperties: ManuallyDrop::new(Some(store)),
            InitializeForDiscoveryOnly: discovery.into(),
            ..Default::default()
        };
        // Use the ABI directly, without representing struct padding as bytes.
        let initialize = apo.vtable().Initialize;
        let result = initialize(apo.as_raw(), size, ptr::from_ref(&init).cast());
        ManuallyDrop::drop(&mut init.pAPOSystemEffectsProperties);
        result.ok()?;
        Ok(apo)
    }
}

fn lock(config: &IAudioProcessingObjectConfiguration, input: &IAudioMediaType, output: &IAudioMediaType, capacity: u32) -> Result<()> {
    let desc = |media: &IAudioMediaType, count| APO_CONNECTION_DESCRIPTOR {
        Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
        pBuffer: 0,
        u32MaxFrameCount: count,
        pFormat: ManuallyDrop::new(Some(media.clone())),
        u32Signature: DESCRIPTOR,
    };
    let mut i = desc(input, 512);
    let mut o = desc(output, capacity);
    // SAFETY: Both single-element descriptor arrays and both media interfaces
    // live through LockForProcess. Release their owned COM references afterwards.
    unsafe {
        let result = config.LockForProcess(&[&i], &[&o]);
        ManuallyDrop::drop(&mut i.pFormat);
        ManuallyDrop::drop(&mut o.pFormat);
        result
    }
}

fn process(
    rt: &IAudioProcessingObjectRT,
    input: &[Frame],
    output: &mut [Frame],
    flag: APO_BUFFER_FLAGS,
    inplace: bool,
) -> APO_CONNECTION_PROPERTY {
    assert!(input.len() <= output.len() && input.len() <= 512);
    if inplace {
        output[..input.len()].copy_from_slice(input);
    }
    let incoming = APO_CONNECTION_PROPERTY {
        pBuffer: if inplace { output.as_mut_ptr() as usize } else { input.as_ptr() as usize },
        u32ValidFrameCount: input.len() as u32,
        u32BufferFlags: flag,
        u32Signature: PROPERTY,
    };
    let mut outgoing = APO_CONNECTION_PROPERTY_V2 {
        property: APO_CONNECTION_PROPERTY { pBuffer: output.as_mut_ptr() as usize, u32Signature: PROPERTY_V2, ..Default::default() },
        u64QPCTime: 1234,
    };
    // SAFETY: Both backing arrays live through processing, with at least the
    // specified number of frames. In-place input uses the writable output buffer.
    unsafe { rt.APOProcess(1, &ptr::from_ref(&incoming), 1, &mut ptr::from_mut(&mut outgoing.property)) };
    assert_eq!(outgoing.u64QPCTime, 1234);
    outgoing.property
}

fn check_stream(factory: &IClassFactory, preset: &str, rate: u32) -> Result<()> {
    let apo = create(factory, Some(preset), false)?;
    let rt: IAudioProcessingObjectRT = apo.cast()?;
    let cfg: IAudioProcessingObjectConfiguration = apo.cast()?;
    let media = media(rate as f32, 2);
    lock(&cfg, &media, &media, 512)?;
    assert!(lock(&cfg, &media, &media, 512).is_err());
    let mut reference = Equalizer::from_preset(rate, preset).map_err(|_| E_INVALIDARG)?.into_stream();
    let mut data = [[0.0; 2]; 512];
    let mut out = [[0.0; 2]; 513];
    for step in 0..120 {
        let n = [1, 511, 2, 17, 127, 512][step % 6];
        let silent = step % 7 == 1;
        for (i, frame) in data.iter_mut().enumerate() {
            let phase = (step * 512 + i) as f32 * 0.1;
            *frame = [phase.sin() * 0.83, phase.cos() * -0.33];
        }
        if step == 2 {
            data[0] = [f32::INFINITY, f32::NAN];
            data[1] = [10.0, -9.0];
        }
        let mut expected = data;
        if silent {
            expected.fill([0.0; 2]);
        }
        reference.process(&mut expected[..n]);
        out.fill([12.0, 22.0]);
        let flags = if silent { BUFFER_SILENT } else { BUFFER_VALID };
        let result = process(&rt, &data[..n], &mut out, flags, step % 2 == 0);
        assert_eq!(result.u32ValidFrameCount, n as u32);
        assert_eq!(
            result.u32BufferFlags,
            if silent && expected[..n].iter().all(|f| *f == [0.0; 2]) { BUFFER_SILENT } else { BUFFER_VALID }
        );
        assert_eq!(&out[..n], &expected[..n]);
        assert_eq!(out[n], [12.0, 22.0]);
    }
    // SAFETY: The configured instance outlives these synchronous calls.
    unsafe {
        assert_eq!(rt.CalcInputFrames(73), 73);
        assert_eq!(rt.CalcOutputFrames(73), 73);
        apo.Reset()?;
    }
    let quiet = process(&rt, &data, &mut out, BUFFER_SILENT, true);
    assert_eq!(quiet.u32BufferFlags, BUFFER_SILENT);
    assert!(out[..512].iter().all(|v| *v == [0.0, 0.0]));
    let invalid = process(&rt, &data, &mut out, BUFFER_INVALID, false);
    assert_eq!(invalid.u32ValidFrameCount, 0);
    // SAFETY: Only the first call should release the process lock.
    unsafe {
        cfg.UnlockForProcess()?;
        assert!(cfg.UnlockForProcess().is_err());
    }
    assert_eq!(process(&rt, &data, &mut out, BUFFER_VALID, false).u32BufferFlags, BUFFER_INVALID);
    lock(&cfg, &media, &media, 512)?;
    // SAFETY: The new lock is active and no processing call is running.
    unsafe {
        cfg.UnlockForProcess()?;
    }
    Ok(())
}

fn protocol(factory: &IClassFactory) -> Result<()> {
    assert!(create(factory, Some("Include: unsupported"), false).is_err());
    assert!(create(factory, Some(&format!("{DEFAULT}\0Include: unsupported")), false).is_err());
    assert!(create(factory, Some(&DEFAULT.replace("32 -4", "32 -3")), false).is_err());
    assert!(create(factory, Some(&"a".repeat(MAX_PRESET_BYTES + 1)), false).is_err());
    let apo = create(factory, Some(DEFAULT), true)?;
    let good = media(48000.0, 2);
    let cfg: IAudioProcessingObjectConfiguration = apo.cast()?;
    assert!(lock(&cfg, &good, &good, 512).is_err());
    let effects: IAudioSystemEffects2 = apo.cast()?;
    let _: IAudioSystemEffects = apo.cast()?;
    let mut ids = ptr::null_mut();
    let mut count = 0;
    // SAFETY: The DLL returns COM-allocated properties and identifiers.
    // The host frees each exactly once after inspecting it.
    unsafe {
        effects.GetEffectsList(&mut ids, &mut count, HANDLE::default())?;
        assert_eq!(count, 1);
        assert_eq!(ids.as_ref(), Some(&AUDIO_EFFECT_TYPE_EQUALIZER));
        CoTaskMemFree(Some(ids.cast()));
        let props = apo.GetRegistrationProperties()?;
        assert_eq!(props.as_ref().map(|p| p.clsid), Some(CLASS));
        CoTaskMemFree(Some(props.cast()));
        assert_eq!(apo.GetInputChannelCount()?, 2);
        assert_eq!(apo.GetLatency()?, 0);
        apo.IsInputFormatSupported(None, &good)?;
        apo.IsOutputFormatSupported(&good, &good)?;
        // A host may ask only for a yes/no answer, with no suggested format.
        for verify in [apo.vtable().IsInputFormatSupported, apo.vtable().IsOutputFormatSupported] {
            assert_eq!(verify(apo.as_raw(), ptr::null_mut(), good.as_raw(), ptr::null_mut()), S_OK);
            assert_eq!(verify(apo.as_raw(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut()), E_POINTER);
        }
        assert!(apo.IsInputFormatSupported(&good, &media(44_100.0, 2)).is_err());
    }

    let bypass = create(factory, None, false)?;
    let bypass_effects: IAudioSystemEffects2 = bypass.cast()?;
    // SAFETY: An empty store has no effects, so no GUID allocation is expected.
    unsafe {
        bypass_effects.GetEffectsList(&mut ids, &mut count, HANDLE::default())?;
        assert!(ids.is_null());
        assert_eq!(count, 0);
    }
    let cfg: IAudioProcessingObjectConfiguration = bypass.cast()?;
    for bad in [media(32_000.0, 2), media(48_000.0, 1), media(48_000.0, 6), media(f32::NAN, 2), media(48000.5, 2)] {
        assert!(lock(&cfg, &bad, &bad, 512).is_err());
    }
    assert!(lock(&cfg, &good, &media(44100.0, 2), 512).is_err());
    assert!(lock(&cfg, &good, &good, 511).is_err());
    lock(&cfg, &good, &good, 512)?;
    let rt: IAudioProcessingObjectRT = bypass.cast()?;
    let input = [[0.1, -0.4]; 256];
    let mut out = [[0.0; 2]; 256];
    let packet = process(&rt, &input, &mut out, BUFFER_VALID, false);
    assert_eq!(packet.u32ValidFrameCount, 256);
    assert_eq!(out, input);
    let empty = process(&rt, &[], &mut out, BUFFER_VALID, false);
    assert_eq!(empty.u32ValidFrameCount, 0);
    assert_eq!(out, input);
    let mut guarded = [[-0.1, 0.4]; 513];
    let oversized = APO_CONNECTION_PROPERTY {
        pBuffer: guarded.as_mut_ptr() as usize,
        u32ValidFrameCount: 513,
        u32BufferFlags: BUFFER_VALID,
        u32Signature: PROPERTY,
    };
    let mut result = oversized;
    // SAFETY: Both buffers have 513 frames, one above the negotiated maximum.
    unsafe { rt.APOProcess(1, &ptr::from_ref(&oversized), 1, &mut ptr::from_mut(&mut result)) };
    assert_eq!(result.u32BufferFlags, BUFFER_INVALID);
    assert_eq!(result.u32ValidFrameCount, 0);
    assert_eq!(guarded, [[-0.1, 0.4]; 513]);
    // SAFETY: The lock is active and no processing call is running.
    unsafe {
        cfg.UnlockForProcess()?;
    }
    Ok(())
}

fn exercise(text: &str) -> TestResult<()> {
    let path = std::env::current_exe()?.with_file_name("nocue_apo.dll");
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: The matching development DLL is built alongside this executable.
    // The module stays loaded for the entire process and both exports use the
    // specified Windows ABI. No class is obtained from a registered server.
    let (get_class, can_unload) = unsafe {
        let dll = LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let get = GetProcAddress(dll, s!("DllGetClassObject")).ok_or("Missing DllGetClassObject")?;
        let unload = GetProcAddress(dll, s!("DllCanUnloadNow")).ok_or("Missing DllCanUnloadNow")?;
        (
            transmute::<unsafe extern "system" fn() -> isize, GetClass>(get),
            transmute::<unsafe extern "system" fn() -> isize, CanUnload>(unload),
        )
    };
    // SAFETY: The module remains live, the requested GUIDs and output slot
    // are valid. On success the factory owns the returned reference.
    let factory = unsafe {
        assert_eq!(can_unload(), S_OK);
        let mut raw = ptr::null_mut();
        assert_eq!(get_class(&GUID::zeroed(), &IClassFactory::IID, &mut raw), CLASS_E_CLASSNOTAVAILABLE);
        get_class(&CLASS, &IClassFactory::IID, &mut raw).ok()?;
        assert_eq!(can_unload(), S_FALSE);
        IClassFactory::from_raw(raw)
    };
    protocol(&factory)?;
    // SAFETY: The host owns the live factory. Its server lock count starts at zero.
    unsafe {
        assert!(factory.LockServer(false).is_err());
        factory.LockServer(true)?;
        factory.LockServer(false)?;
    }
    for rate in [44_100, 48_000, 96_000, 192_000] {
        check_stream(&factory, text, rate)?;
        println!("Passed {rate} Hz, 120 blocks, in-place and separate buffers.");
    }
    drop(factory);
    // SAFETY: All component references have been dropped before checking.
    assert_eq!(unsafe { can_unload() }, S_OK);
    println!("Passed preset validation, discovery, format checks, bypass, reset and lifetime checks.");
    Ok(())
}

fn main() -> TestResult<()> {
    let mut args = std::env::args_os().skip(1);
    let mut custom = String::new();
    let text = if let Some(path) = args.next() {
        if args.next().is_some() {
            return Err("Supply at most one exported noCUE stereo preset.".into());
        }
        std::fs::File::open(path)?.take(MAX_PRESET_BYTES as u64 + 1).read_to_string(&mut custom)?;
        &custom
    } else {
        DEFAULT
    };
    let preset = Preset::parse(text)?;
    println!("Testing {} in memory. No playback devices are opened.", preset.name);
    // SAFETY: Initialize COM on this host thread for the in-memory store only.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    let result = exercise(text);
    // SAFETY: All COM references were local to exercise and have been released.
    unsafe {
        CoUninitialize();
    }
    result
}
