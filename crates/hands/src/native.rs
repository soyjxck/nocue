// SPDX-License-Identifier: GPL-3.0-or-later
//! The only Windows boundary. No hooks and no inspection of keyboard input.
use std::{mem::size_of, process::Command, ptr::null};

use nocue_core::key::Press;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{
            Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
            RemoteDesktop::{
                WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSActive, WTSFreeMemory,
                WTSGetActiveConsoleSessionId, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
            },
            Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
                SendInput, VIRTUAL_KEY,
            },
            Shell::{AssocIsDangerous, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, SW_SHOWNORMAL},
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
