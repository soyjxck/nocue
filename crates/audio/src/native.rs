// SPDX-License-Identifier: GPL-3.0-or-later
//! WASAPI shared-mode loopback. Both ends are explicitly selected playback devices.
pub(crate) mod driver_eq;

use std::{
    mem::{size_of, size_of_val},
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{ERROR_ALREADY_EXISTS, ERROR_NOT_FOUND, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        Media::{
            Audio::{
                AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED,
                AUDCLNT_E_RESOURCES_INVALIDATED, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
                MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
            },
            Multimedia::WAVE_FORMAT_IEEE_FLOAT,
        },
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ},
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateMutexW, GetCurrentThreadId},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, RegisterClassW,
            UnregisterClassW, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WM_QUIT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
    core::{Error, PCWSTR, w},
};

use crate::{Endpoint, Processor, processor::RATE};

type Frame = [f32; 2];

// Windows normally terminates a console process on Ctrl+C without dropping
// Rust objects. Signal the owner of the active EQ session so it can restore
// both channels on the COM thread. A forced termination remains unrecoverable.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static AUDITION: AtomicBool = AtomicBool::new(false);

fn cancel(wait: bool) {
    INTERRUPTED.store(true, Ordering::SeqCst);
    if wait {
        // Windows may close the process as soon as the close handler returns.
        for _ in 0..160 {
            if !AUDITION.load(Ordering::SeqCst) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

extern "system" fn interrupt(event: u32) -> windows::core::BOOL {
    use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    cancel(!matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT));
    true.into()
}

// A console handler alone misses logoff and shutdown once COM loads USER32.
// Keep the hidden top-level window on another thread so its callback can
// wait for the COM owner to restore the original levels.
fn session_message(message: u32, w: WPARAM, end: impl FnOnce()) -> Option<LRESULT> {
    match message {
        WM_QUERYENDSESSION => Some(LRESULT(1)),
        WM_ENDSESSION | WM_CLOSE => {
            if message == WM_CLOSE || w.0 != 0 {
                end();
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}

unsafe extern "system" fn session_window(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(result) = session_message(message, w, || cancel(true)) {
        return result;
    }
    // SAFETY: Forward the original window and message parameters unchanged.
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn listen_for_shutdown(ready: std::sync::mpsc::Sender<u32>) {
    let class = w!("noCUE Audio EQ session");
    // SAFETY: The callback and class name are static. This thread creates,
    // dispatches messages to and destroys its own window. No Rust pointer
    // is passed to Windows or shared with the owner of the EQ session.
    unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else { return };
        let instance = HINSTANCE::from(module);
        let details = WNDCLASSW { lpfnWndProc: Some(session_window), hInstance: instance, lpszClassName: class, ..Default::default() };
        if RegisterClassW(&details) == 0 {
            return;
        }
        if let Ok(window) = CreateWindowExW(WS_EX_TOOLWINDOW, class, PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)
        {
            if ready.send(GetCurrentThreadId()).is_ok() {
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    DispatchMessageW(&message);
                }
                // An unexpected end to the message loop also ends an audition.
                cancel(false);
            }
            let _ = DestroyWindow(window);
        }
        let _ = UnregisterClassW(class, Some(instance));
    }
}

pub struct ConsoleGuard {
    thread_id: u32,
    listener: Option<thread::JoinHandle<()>>,
}

impl ConsoleGuard {
    pub fn register() -> Result<Self, String> {
        INTERRUPTED.store(false, Ordering::SeqCst);
        let (ready, started) = std::sync::mpsc::channel();
        let listener =
            thread::Builder::new().name("EQ session".into()).spawn(move || listen_for_shutdown(ready)).map_err(|e| e.to_string())?;
        let thread_id = started.recv().map_err(|_| "Could not listen for Windows shutdown. The EQ was left unchanged.")?;
        let guard = Self { thread_id, listener: Some(listener) };
        // SAFETY: A process-lifetime callback with only static atomic state.
        unsafe { windows::Win32::System::Console::SetConsoleCtrlHandler(Some(interrupt), true) }
            .map_err(failed("listen for console cancellation"))?;
        Ok(guard)
    }

    pub fn begin(&self) -> bool {
        // Do not hold up a sign-out while the user is still at the prompt.
        // Either the ending session sees an active audition, or we see its cancellation.
        AUDITION.store(true, Ordering::SeqCst);
        !INTERRUPTED.load(Ordering::SeqCst)
    }

    pub fn cancelled(&self) -> bool {
        INTERRUPTED.load(Ordering::Acquire)
    }
}

impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        AUDITION.store(false, Ordering::SeqCst);
        // SAFETY: Remove the same callback after driver restoration has finished.
        let _ = unsafe { windows::Win32::System::Console::SetConsoleCtrlHandler(Some(interrupt), false) };
        // SAFETY: The listener supplied its thread ID after creating its message queue.
        // WM_QUIT contains no pointers. Never wait for a failed post.
        if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
            && let Some(listener) = self.listener.take()
        {
            let _ = listener.join();
        }
    }
}
const FORMAT: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
    nChannels: 2,
    nSamplesPerSec: RATE,
    nAvgBytesPerSec: RATE * size_of::<Frame>() as u32,
    nBlockAlign: size_of::<Frame>() as u16,
    wBitsPerSample: 32,
    cbSize: 0,
};
const BUFFER_DURATION: i64 = 30 * 10_000; // 30 ms in 100 ns units
const POLL: Duration = Duration::from_millis(5);

fn failed(action: &'static str) -> impl FnOnce(Error) -> String {
    move |error| match error.code() {
        AUDCLNT_E_DEVICE_INVALIDATED | AUDCLNT_E_RESOURCES_INVALIDATED => {
            "A playback device changed or disconnected. Select both outputs again.".into()
        }
        AUDCLNT_E_UNSUPPORTED_FORMAT => format!("Could not {action} in stereo at 48 kHz. Choose another playback device."),
        code => format!("Could not {action} ({code}). Check the playback devices and try again."),
    }
}

// Prevent feedback loops, overlapping auditions and concurrent config edits
// from noCUE processes in the same Windows session.
pub(crate) fn claim_route() -> Result<OwnedHandle, String> {
    // SAFETY: A terminated static name, no inheritance and no initial ownership.
    // Read the calling thread's last error immediately after creation.
    let (result, status) = unsafe {
        let result = CreateMutexW(None, false, w!("Local\\noCUE.Audio.Route"));
        (result, GetLastError())
    };
    let handle = result.map_err(failed("reserve the audio route"))?;
    // SAFETY: Even an existing mutex returns a new handle. Transfer it exactly
    // once so the duplicate path closes it too.
    let guard = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    if status == ERROR_ALREADY_EXISTS {
        return Err("Finish the other noCUE Audio operation before starting a new one.".into());
    }
    Ok(guard)
}

struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, String> {
        // SAFETY: No reserved argument. Both successful HRESULTs require one CoUninitialize.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().map_err(failed("initialize Windows audio"))?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: This local guard outlives all COM interfaces on the calling thread.
        unsafe { CoUninitialize() };
    }
}

fn id(device: &IMMDevice) -> Result<String, String> {
    // SAFETY: GetId allocates a terminated string with the COM task allocator.
    // Copy it before freeing it, including when UTF-16 conversion fails.
    let result = unsafe {
        let value = device.GetId().map_err(failed("identify a playback device"))?;
        if value.is_null() {
            return Err("A playback device has no ID. Check the device and try again.".into());
        }
        let result = value.to_string();
        CoTaskMemFree(Some(value.0.cast()));
        result
    };
    match result {
        Ok(id) if !id.is_empty() => Ok(id),
        _ => Err("A playback device has an invalid ID. Check the device and try again.".into()),
    }
}

fn name(device: &IMMDevice) -> String {
    // SAFETY: Read a single standard property from a live device. The returned
    // PROPVARIANT owns its contents and clears them on drop.
    let property = unsafe { device.OpenPropertyStore(STGM_READ).and_then(|store| store.GetValue(&PKEY_Device_FriendlyName)) };
    match property.map(|value| value.to_string()) {
        Ok(name) if !name.trim().is_empty() => name,
        _ => "Unnamed playback device".into(),
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator, String> {
    // SAFETY: COM is initialized on this thread. The system class supplies IMMDeviceEnumerator.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(failed("find Windows audio devices"))
}

/// Endpoint IDs are opaque. Obtain the GUID from the property store instead of
/// interpreting Windows' current ID format. The selected device must still be live.
pub fn playback_guid(endpoint: &Endpoint) -> Result<String, String> {
    use windows::Win32::Media::Audio::PKEY_AudioEndpoint_GUID;
    let _apartment = Apartment::enter()?;
    let outputs = active_outputs(&enumerator()?)?;
    let mut matches = outputs.iter().filter(|(id, _)| id == &endpoint.id);
    let Some((_, current)) = matches.next() else { return Err("Reconnect the selected playback device and start again.".into()) };
    if matches.next().is_some() || name(current) != endpoint.name {
        return Err("The playback device changed. Select it again.".into());
    }
    // SAFETY: Read-only access to a defined property on the selected render endpoint.
    let property = unsafe { current.OpenPropertyStore(STGM_READ).and_then(|p| p.GetValue(&PKEY_AudioEndpoint_GUID)) }
        .map_err(failed("identify the playback endpoint"))?;
    Ok(property.to_string())
}

/// Replace one existing file with a prepared sibling. Preserve the original's ACL
/// and ask Windows to retain the actual file it replaced for recovery.
pub fn replace_config(current: &std::path::Path, staged: &std::path::Path, backup: &std::path::Path) -> std::io::Result<()> {
    use windows::{
        Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW},
        core::HSTRING,
    };
    let (current, staged, backup) = (HSTRING::from(current), HSTRING::from(staged), HSTRING::from(backup));
    // SAFETY: All paths own their terminated UTF-16 buffers through the call. Reserved fields are null.
    unsafe { ReplaceFileW(&current, &staged, &backup, REPLACE_FILE_FLAGS(0), None, None) }.map_err(std::io::Error::other)
}

fn active_outputs(devices: &IMMDeviceEnumerator) -> Result<Vec<(String, IMMDevice)>, String> {
    // SAFETY: Only enumerate active render endpoints. Each index comes from this collection's count.
    unsafe {
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).map_err(failed("list playback devices"))?;
        let count = outputs.GetCount().map_err(failed("count playback devices"))?;
        let mut result = Vec::new();
        for index in 0..count {
            let device = outputs.Item(index).map_err(failed("read a playback device"))?;
            result.push((id(&device)?, device));
        }
        Ok(result)
    }
}

pub fn endpoints() -> Result<Vec<Endpoint>, String> {
    let _apartment = Apartment::enter()?;
    let devices = enumerator()?;
    // SAFETY: Query the console role of the initialized render device enumerator.
    let default = match unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole) } {
        Ok(device) => Some(id(&device)?),
        Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => None,
        Err(error) => return Err(failed("find the default playback device")(error)),
    };
    Ok(active_outputs(&devices)?
        .into_iter()
        .map(|(id, device)| Endpoint { default: default.as_ref() == Some(&id), id, name: name(&device) })
        .collect())
}

fn select<'a, T>(outputs: &'a [(String, T)], source: &str, target: &str) -> Result<(&'a T, &'a T), String> {
    if source == target {
        return Err("Choose two different playback devices to avoid feedback.".into());
    }
    let find = |id: &str| outputs.iter().find(|(key, _)| key == id).map(|(_, device)| device);
    let from = find(source).ok_or("The source is no longer active. Select a playback device again.")?;
    let to = find(target).ok_or("The target is no longer active. Select a playback device again.")?;
    Ok((from, to))
}

fn open(device: &IMMDevice, loopback: bool) -> Result<(IAudioClient, Vec<Frame>), String> {
    let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if loopback {
        flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }
    let action = if loopback { "open the playback mix" } else { "open the target output" };
    // SAFETY: Both devices came from active_outputs. A successful shared-mode Initialize
    // gives this client exactly FORMAT, with Windows converting to/from the endpoint mix.
    let (client, capacity) = unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(failed(action))?;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER_DURATION, 0, &FORMAT, None).map_err(failed(action))?;
        let capacity = client.GetBufferSize().map_err(failed(action))?;
        (client, capacity)
    };
    // Bound scratch storage and per-poll work even if a driver reports an implausible buffer.
    if !(1..=RATE).contains(&capacity) {
        return Err("Windows returned an invalid audio buffer size. Choose another playback device.".into());
    }
    Ok((client, vec![[0.0; 2]; capacity as usize]))
}

struct Running<'a>(&'a IAudioClient);

impl<'a> Running<'a> {
    fn start(client: &'a IAudioClient) -> Result<Self, String> {
        // SAFETY: Called once on each initialized client with no outstanding buffer.
        unsafe { client.Start() }.map_err(failed("start audio"))?;
        Ok(Self(client))
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        // SAFETY: Stop on the starting thread before releasing either service or its client.
        let _ = unsafe { self.0.Stop() };
    }
}

// SAFETY: For a non-silent, non-null packet that fits, data must point to count
// readable FORMAT frames disjoint from scratch until the copy completes.
unsafe fn copy_packet(scratch: &mut [Frame], data: *const u8, count: u32, flags: u32) -> Option<(&[Frame], bool)> {
    let frames = scratch.get_mut(..count as usize)?;
    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
        frames.fill([0.0; 2]);
    } else if data.is_null() {
        return None;
    } else {
        // SAFETY: Copy exactly the validated packet length as bytes. WASAPI need
        // not provide Rust-aligned pointers and all f32 bit patterns are valid.
        unsafe { ptr::copy_nonoverlapping(data, frames.as_mut_ptr().cast(), size_of_val(frames)) };
    }
    Some((frames, flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0))
}

fn capture(input: &IAudioCaptureClient, scratch: &mut [Frame], processor: &mut Processor) -> Result<usize, String> {
    let (mut data, mut count, mut flags) = (ptr::null_mut(), 0, 0);
    // SAFETY: Valid out parameters. The optional timing outputs are unused.
    unsafe { input.GetBuffer(&mut data, &mut count, &mut flags, None, None) }.map_err(failed("read the playback mix"))?;
    if count == 0 {
        return Ok(0); // AUDCLNT_S_BUFFER_EMPTY grants no packet.
    }
    // SAFETY: The capture client owns count FORMAT frames until ReleaseBuffer.
    // Return the whole packet, or zero on invalid input, before doing any processing.
    let packet = unsafe {
        let packet = copy_packet(scratch, data, count, flags);
        input.ReleaseBuffer(if packet.is_some() { count } else { 0 }).map_err(failed("release the playback mix"))?;
        packet
    };
    let (frames, discontinuity) = packet.ok_or("Windows returned an invalid audio packet. Choose another source.")?;
    processor.push(frames, discontinuity);
    Ok(frames.len())
}

fn render(output: &IAudioRenderClient, frames: &[Frame]) -> Result<(), String> {
    if frames.is_empty() {
        return Ok(());
    }
    let count = u32::try_from(frames.len()).map_err(|_| "Too many audio frames for Windows.")?;
    // SAFETY: GetBuffer grants count writable FORMAT frames disjoint from our
    // scratch space. Write bytes without reading or assuming alignment, then
    // release exactly once on this thread, even on a malformed null result.
    unsafe {
        let data = output.GetBuffer(count).map_err(failed("get space on the target output"))?;
        if data.is_null() {
            output.ReleaseBuffer(0, 0).map_err(failed("release the target buffer"))?;
            return Err("Windows returned an invalid audio buffer. Choose another target.".into());
        }
        ptr::copy_nonoverlapping(frames.as_ptr().cast(), data, size_of_val(frames));
        output.ReleaseBuffer(count, 0).map_err(failed("play audio on the target"))
    }
}

fn writable(playback: &mut [Frame], padding: u32) -> Result<&mut [Frame], String> {
    // Only the length matters here. Windows owns the queued audio independently.
    playback.get_mut(padding as usize..).ok_or_else(|| "Windows reported invalid audio padding. Choose another target.".into())
}

pub fn run(source: &str, target: &str, processor: &mut Processor, stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let _route = claim_route()?;
    let _apartment = Apartment::enter()?;
    let devices = active_outputs(&enumerator()?)?;
    let (from, to) = select(&devices, source, target)?;
    let (source, mut captured) = open(from, true)?;
    let (target, mut playback) = open(to, false)?;
    // SAFETY: Only the source is initialized for loopback. Both services drop
    // on this thread before their respective audio clients.
    let (input, output) = unsafe {
        let input: IAudioCaptureClient = source.GetService().map_err(failed("access the playback mix"))?;
        let output: IAudioRenderClient = target.GetService().map_err(failed("access the target output"))?;
        (input, output)
    };
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    render(&output, &playback)?; // Prime with silence before Start.
    let _source = Running::start(&source)?;
    let _target = Running::start(&target)?;
    loop {
        // Neither a constantly refilling source nor tiny packets may starve the target.
        let mut remaining = captured.len();
        for _ in 0..32 {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let read = capture(&input, &mut captured, processor)?;
            if read == 0 || read >= remaining {
                break;
            }
            remaining -= read;
        }
        // SAFETY: The target is a running shared render stream on this thread.
        let padding = unsafe { target.GetCurrentPadding() }.map_err(failed("check the target output"))?;
        let available = writable(&mut playback, padding)?;
        if !available.is_empty() {
            processor.pull(available);
            render(&output, available)?;
        }
        thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests;
