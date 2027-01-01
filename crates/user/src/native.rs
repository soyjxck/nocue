// SPDX-License-Identifier: GPL-3.0-or-later
//! The only Windows boundary of this crate. It looks at windows and processes from outside: nothing is loaded into another program, and nobody's
//! keyboard is listened to.
mod programs;
#[cfg(test)]
mod tests;
mod watch;

use std::{
    collections::BTreeSet,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use nocue_core::{scene::Moment, screen::WallClock};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL, LOCALE_SLIST},
        System::{
            Com::CoTaskMemFree,
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            ProcessStatus::K32EnumProcesses,
            SystemInformation::GetLocalTime,
            Threading::{
                OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::{
            Shell::{FOLDERID_Documents, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
            WindowsAndMessaging::{FindWindowExW, GetClassNameW, GetWindowThreadProcessId},
        },
    },
    core::{PCWSTR, PWSTR, w},
};

pub(crate) use programs::windows as program_windows;
pub(crate) use watch::watch;

/// Around the window of a store app, which belongs to another process.
const FRAME: &str = "ApplicationFrameWindow";

pub(crate) fn clock() -> WallClock {
    // SAFETY: takes nothing and cannot fail.
    let time = unsafe { GetLocalTime() };
    let small = |number: u16| u8::try_from(number).unwrap_or_default();
    WallClock {
        year: time.wYear,
        month: small(time.wMonth),
        day: small(time.wDay),
        weekday: small(time.wDayOfWeek),
        hour: small(time.wHour),
        minute: small(time.wMinute),
        second: small(time.wSecond),
        millisecond: time.wMilliseconds,
    }
}

pub(crate) fn moment() -> Moment {
    let WallClock { hour, minute, second, weekday, .. } = clock();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| u64::try_from(time.as_millis()).unwrap_or(u64::MAX));
    Moment { now, second: (u32::from(hour) * 60 + u32::from(minute)) * 60 + u32::from(second), weekday }
}

/// Up to the first zero.
fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(wide.split(|unit| *unit == 0).next().unwrap_or_default())
}

/// The decimal sign, and what stands between the entries of a list, as this user has them in Windows.
pub(crate) fn signs() -> (String, String) {
    let ask = |what| {
        let mut wide = [0; 8];
        // SAFETY: writes at most as much as the buffer takes. No name stands for this user's settings.
        unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut wide)) };
        text(&wide)
    };
    (ask(LOCALE_SDECIMAL), ask(LOCALE_SLIST))
}

pub(crate) fn documents() -> Option<PathBuf> {
    // SAFETY: the path is Windows' own copy for us. It is read up to its end and given back exactly once.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok()?;
        let folder = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        folder.ok().map(PathBuf::from)
    }
}

/// Of the window. 0 if it is gone.
fn process_of(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: any handle will do, also an old one. `id` is only written during the call.
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    id
}

fn class_of(window: HWND) -> String {
    let mut name = [0; 64];
    // SAFETY: writes at most as much as the buffer takes.
    unsafe { GetClassNameW(window, &mut name) };
    text(&name)
}

/// The process of the store app in this frame. `None` while there is none.
fn process_in_frame(frame: HWND) -> Option<u32> {
    // SAFETY: only looks for a child of the window, which may be gone.
    let inner = unsafe { FindWindowExW(Some(frame), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()) }.ok()?;
    Some(process_of(inner)).filter(|id| *id != 0 && *id != process_of(frame))
}

fn open(process: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<OwnedHandle> {
    // SAFETY: the handle is new and belongs to nobody else.
    unsafe { OpenProcess(access, false, process).ok().map(|handle| OwnedHandle::from_raw_handle(handle.0)) }
}

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

/// Where the program is. That is allowed for almost every process, also for one that runs as administrator.
fn path_of(process: u32) -> Option<String> {
    let process = open(process, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut path = vec![0; 1024];
    loop {
        let mut length = u32::try_from(path.len()).ok()?;
        // SAFETY: `length` says how much the buffer takes, and then how much has been written.
        let done = unsafe { QueryFullProcessImageNameW(handle(&process), PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length) };
        if done.is_ok() {
            return Some(text(path.get(..length as usize)?)).filter(|path| !path.is_empty());
        }
        // As long as a path can be.
        if path.len() > 32_768 {
            return None;
        }
        path.resize(path.len() * 8, 0);
    }
}

/// The numbers of all processes. That is all they say, but it costs next to nothing.
fn processes() -> Option<BTreeSet<u32>> {
    let mut ids = vec![0; 2048];
    loop {
        let (room, mut used) = (u32::try_from(size_of_val(&ids[..])).ok()?, 0);
        // SAFETY: `room` says in bytes how much the buffer takes, and then `used` how much of it has been written.
        let done = unsafe { K32EnumProcesses(ids.as_mut_ptr(), room, &mut used) };
        if !done.as_bool() || used > room {
            return None;
        }
        // If it is full, there may be more.
        if used < room {
            return Some(ids.into_iter().take(used as usize / size_of::<u32>()).collect());
        }
        ids.resize(ids.len() * 2, 0);
    }
}

/// Every process with its number and the name of its file. `None` if there is no list at the moment. Windows takes some milliseconds for that.
fn each_process(mut see: impl FnMut(u32, &str)) -> Option<()> {
    // SAFETY: the snapshot is new and belongs to nobody else.
    let list = unsafe { OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?.0) };
    let mut entry = PROCESSENTRY32W { dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).ok()?, ..Default::default() };
    // SAFETY: the entry says how large it is, and is only written during the call.
    let mut found = unsafe { Process32FirstW(handle(&list), &mut entry) };
    while found.is_ok() {
        see(entry.th32ProcessID, &text(&entry.szExeFile));
        // SAFETY: as above.
        found = unsafe { Process32NextW(handle(&list), &mut entry) };
    }
    Some(())
}
