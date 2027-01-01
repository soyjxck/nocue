// SPDX-License-Identifier: GPL-3.0-or-later
//! The Windows boundary. No keyboard hooks or raw input. Ordinary key
//! remaps use only their explicitly registered Windows shortcuts.
use std::{mem::size_of, process::Command, ptr::null};

use nocue_core::key::Press;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_FAILED},
        Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{
            Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
            RemoteDesktop::{
                WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSActive, WTSFreeMemory,
                WTSGetActiveConsoleSessionId, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
            },
            Threading::{
                GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
                KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MOUSEEVENTF_MOVE, MOUSEINPUT, RegisterHotKey, SendInput,
                UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            Shell::{AssocIsDangerous, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::{
                GetForegroundWindow, GetWindowThreadProcessId, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
                PeekMessageW, QS_HOTKEY, SW_SHOWNORMAL, WM_HOTKEY,
            },
        },
    },
    core::{PCWSTR, PWSTR, w},
};

use crate::{
    job::{Target, target_kind},
    output::{Desktop, Session, Stroke},
    scan::Code,
};

pub(crate) struct Windows;

pub(crate) fn movement(x: i16, y: i16) -> MOUSEINPUT {
    MOUSEINPUT { dx: x.into(), dy: y.into(), dwFlags: MOUSEEVENTF_MOVE, ..Default::default() }
}

pub(crate) fn keyboard(stroke: Stroke) -> KEYBDINPUT {
    let mut key = KEYBDINPUT::default();
    match stroke.key {
        Code::Scan { code, extended } => {
            key.wScan = u16::from(code);
            key.dwFlags = KEYEVENTF_SCANCODE;
            if extended {
                key.dwFlags |= KEYEVENTF_EXTENDEDKEY;
            }
        }
        Code::Virtual(vk) => key.wVk = VIRTUAL_KEY(vk),
        Code::Unicode(unit) => {
            key.wScan = unit;
            key.dwFlags = KEYEVENTF_UNICODE;
        }
    }
    if !stroke.down {
        key.dwFlags |= KEYEVENTF_KEYUP;
    }
    key
}

fn session() -> Option<Session> {
    let mut bytes = 0;
    let mut data = PWSTR::null();
    // SAFETY: the local WTS server returns its own buffer. Check the structure
    // length and union tag before reading level 1. Free the buffer exactly once.
    unsafe {
        WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut data, &mut bytes).ok()?;
        if data.is_null() {
            return None;
        }
        let result = if bytes as usize >= size_of::<WTSINFOEXW>() {
            let info = data.0.cast::<WTSINFOEXW>().read_unaligned();
            if info.Level == 1 {
                let details = info.Data.WTSInfoExLevel1;
                let id = details.SessionId;
                if details.SessionState == WTSActive && id == WTSGetActiveConsoleSessionId() {
                    match details.SessionFlags as u32 {
                        WTS_SESSIONSTATE_LOCK => Some(Session::Locked(id)),
                        WTS_SESSIONSTATE_UNLOCK => Some(Session::Active(id)),
                        _ => None,
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        WTSFreeMemory(data.0.cast());
        result
    }
}

fn elevated(process: HANDLE) -> Option<bool> {
    let mut token = HANDLE::default();
    let mut flags = TOKEN_ELEVATION::default();
    let size = size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: borrow a live process, query only its elevation into the matching
    // fixed-size structure, and close the token handle on both result paths.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let ok = GetTokenInformation(token, TokenElevation, Some((&raw mut flags).cast()), size, &mut 0);
        let _ = CloseHandle(token);
        ok.ok()?;
    }
    Some(flags.TokenIsElevated != 0)
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: each local guard follows one successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() }
    }
}

fn volume(press: Press) -> windows::core::Result<()> {
    // SAFETY: initialize COM on the input thread, use the system enumerator and
    // the current render endpoint only here, release both before the apartment.
    // A null event context is explicitly allowed by IAudioEndpointVolume.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        match press {
            Press::VolumeUp => endpoint.VolumeStepUp(null()),
            Press::VolumeDown => endpoint.VolumeStepDown(null()),
            Press::Mute => endpoint.SetMute(!endpoint.GetMute()?.as_bool(), null()),
            _ => Ok(()),
        }
    }
}

impl crate::remap::Hotkeys for Windows {
    fn in_front(&self, program: &str) -> bool {
        // SAFETY: Query just the foreground process. The path buffer reports its
        // capacity in UTF-16 units. Close the process even if either query fails.
        unsafe {
            let window = GetForegroundWindow();
            let mut pid = 0;
            if window.is_invalid() || GetWindowThreadProcessId(window, Some(&mut pid)) == 0 || pid == GetCurrentProcessId() {
                return false;
            }
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
            let mut path = [0u16; 1024];
            let mut n = path.len() as u32;
            let ok = elevated(process) == Some(false)
                && QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n).is_ok();
            let _ = CloseHandle(process);
            ok && window == GetForegroundWindow()
                && path
                    .get(..n as usize)
                    .and_then(|units| units.rsplit(|&c| c == u16::from(b'\\')).next())
                    .and_then(|file| String::from_utf16(file).ok())
                    .is_some_and(|file| file.eq_ignore_ascii_case(program))
        }
    }

    fn register(&self, key: u16) -> bool {
        // SAFETY: thread-local id in the application range. No window or callback.
        unsafe { RegisterHotKey(None, i32::from(key), HOT_KEY_MODIFIERS(0), u32::from(key)).is_ok() }
    }

    fn unregister(&self, key: u16) -> bool {
        // SAFETY: called by the same thread for each successful registration.
        unsafe { UnregisterHotKey(None, i32::from(key)).is_ok() }
    }

    fn next_hotkey(&self) -> Result<Option<u16>, ()> {
        let mut message = MSG::default();
        // SAFETY: private thread queue. Wait only for hotkeys or the deadline
        // for checking the session and foreground. MSG is writable for the call.
        unsafe {
            if MsgWaitForMultipleObjectsEx(None, 50, QS_HOTKEY, MWMO_INPUTAVAILABLE) == WAIT_FAILED {
                return Err(());
            }
            if !PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool() {
                return Ok(None);
            }
        }
        let key = u16::try_from(message.wParam.0).map_err(|_| ())?;
        // High word is the virtual key, low word must have no modifiers.
        Ok((message.message == WM_HOTKEY && message.lParam.0 == ((key as isize) << 16)).then_some(key))
    }

    fn modified(&self) -> bool {
        // SAFETY: only guard a pending registered tap from racing a modifier.
        // Read the current high bit only, never query typing keys.
        [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(|vk| unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 })
    }
}

impl Desktop for Windows {
    fn session(&self) -> Session {
        session().unwrap_or(Session::Away)
    }

    fn elevated_foreground(&self) -> bool {
        // SAFETY: only query the foreground pid. The window can disappear at
        // any time. Any failure leaves the direct volume fallback available.
        unsafe {
            let mut pid = 0;
            let window = GetForegroundWindow();
            if window.is_invalid() || GetWindowThreadProcessId(window, Some(&mut pid)) == 0 {
                return false;
            }
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
            let result = elevated(process);
            let _ = CloseHandle(process);
            result.unwrap_or(true)
        }
    }

    fn input(&self, strokes: &[Stroke]) -> usize {
        let keys: Vec<_> =
            strokes.iter().map(|&stroke| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: keyboard(stroke) } }).collect();
        // SAFETY: SendInput reads this bounded, initialized slice synchronously.
        unsafe { SendInput(&keys, size_of::<INPUT>() as i32) as usize }
    }

    fn move_mouse(&self, x: i16, y: i16) {
        let input = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: movement(x, y) } };
        // SAFETY: one initialized, relative movement, borrowed for this call only.
        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    }

    fn volume(&self, press: Press) {
        let _ = volume(press);
    }

    fn open(&self, target: &str) {
        // SAFETY: the current process pseudo-handle is borrowed, never closed.
        if elevated(unsafe { GetCurrentProcess() }) != Some(false) {
            return;
        }
        let Some(kind) = target_kind(target) else { return };
        if kind == Target::Program {
            // CreateProcess fails for a program requiring elevation. ShellExecute
            // could start UAC instead. No command interpreter or arguments.
            let _ = Command::new(target).spawn();
            return;
        }
        let name: Vec<_> = target.encode_utf16().chain([0]).collect();
        // SAFETY: the launch worker owns this STA and the NUL-terminated name
        // throughout ShellExecuteEx. Use only the open verb, no parameters or
        // handle requests. Leave Windows' zone and association checks enabled.
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return;
            }
            let _apartment = Apartment;
            let file = PCWSTR(name.as_ptr());
            if let Target::File(extension) = kind {
                let ext: Vec<_> = extension.encode_utf16().chain([0]).collect();
                if AssocIsDangerous(PCWSTR(ext.as_ptr())).as_bool() {
                    return;
                }
            }
            let mut request = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                lpVerb: w!("open"),
                lpFile: file,
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            let _ = ShellExecuteExW(&mut request);
        }
    }
}
pub(crate) use Windows as Platform;
