// SPDX-License-Identifier: GPL-3.0-or-later
//! Win32 callbacks, clock, process queries and waitable timers.
use std::{
    ffi::{OsString, c_void},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
        System::{
            Console::SetConsoleCtrlHandler, Memory::*, Power::*, ProcessStatus::K32EnumProcesses, Registry::*,
            RemoteDesktop::WTSGetActiveConsoleSessionId, SystemInformation::GetLocalTime, Threading::*,
        },
        UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND},
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};

use crate::{
    attempt,
    supervisor::{Reason, Supervisor},
};
use nocue_core::{limit::Stop, screen::WallClock};

static HOST: OnceLock<Arc<Supervisor>> = OnceLock::new();

/// For the few threads that a cooler depends on. They sleep nearly all the time, and nothing that a user can start may keep them from
/// their turn.
pub fn priority() {
    // SAFETY: the pseudohandle denotes the calling thread and is not closed.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
}

/// About twice what the service uses.
const RESIDENT: usize = 32 << 20;

/// Keeps what noCUE needs in memory. When a PC runs out of it, Windows takes the memory of those who sleep nearly all the time, and getting it
/// back from a busy disk can take seconds.
pub fn stay_in_memory() -> bool {
    let flags = QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE;
    // SAFETY: the pseudohandle denotes this process and is not closed.
    unsafe { SetProcessWorkingSetSizeEx(GetCurrentProcess(), RESIDENT, RESIDENT * 4, flags) }.is_ok()
}

/// The session of whoever sits in front of the PC. No session has the number that this returns while Windows changes from one to another.
pub fn active_session() -> u32 {
    // SAFETY: takes nothing and returns a number.
    unsafe { WTSGetActiveConsoleSessionId() }
}

pub fn terminate() {
    // SAFETY: the emergency path ends this process only, without running exit hooks.
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 1);
    }
    std::process::abort();
}

pub fn wall_clock() -> WallClock {
    // SAFETY: GetLocalTime returns a SYSTEMTIME by value through the projection.
    let t = unsafe { GetLocalTime() };
    WallClock {
        year: t.wYear,
        month: t.wMonth as u8,
        day: t.wDay as u8,
        weekday: t.wDayOfWeek as u8,
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
        millisecond: t.wMilliseconds,
    }
}

pub fn callback(f: impl FnOnce(&Arc<Supervisor>)) {
    if let Some(host) = HOST.get()
        && attempt(|| f(host)).is_none()
    {
        host.guard.alarm();
    }
}
extern "system" fn console(_: u32) -> BOOL {
    callback(|h| {
        h.halt(Reason::ConsoleClose);
    });
    true.into()
}
extern "system" fn power(_: *const c_void, kind: u32, _: *const c_void) -> u32 {
    callback(|h| match kind {
        PBT_APMSUSPEND => {
            h.halt(Reason::Suspend);
        }
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => h.resume(),
        _ => {}
    });
    0
}

pub struct Events {
    _subscription: Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>,
    token: HPOWERNOTIFY,
    console: bool,
}

/// Whom Windows talks to when the service is to stop, the PC goes to sleep or a console closes.
pub fn introduce(host: Arc<Supervisor>) -> Result<(), String> {
    HOST.set(host).map_err(|_| "The service has already started.".into())
}

impl Events {
    pub fn register(is_console: bool) -> Result<Self, String> {
        let mut params = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(power), Context: std::ptr::null_mut() });
        let address = std::ptr::from_mut(&mut *params).cast();
        let mut token = std::ptr::null_mut();
        // SAFETY: address is a live subscription with the callback ABI required by DEVICE_NOTIFY_CALLBACK.
        unsafe { PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, HANDLE(address), &mut token) }
            .ok()
            .map_err(|e| e.to_string())?;
        let mut events = Self { _subscription: params, token: HPOWERNOTIFY(token as isize), console: false };
        if is_console {
            // SAFETY: the console callback uses static data and catches unwinds.
            unsafe { SetConsoleCtrlHandler(Some(console), true) }.map_err(|e| e.to_string())?;
            events.console = true;
        }
        Ok(events)
    }
}
impl Drop for Events {
    fn drop(&mut self) {
        // SAFETY: both registrations are owned here, and their callback data is static.
        unsafe {
            if self.console {
                let _ = SetConsoleCtrlHandler(Some(console), false);
            }
            let _ = PowerUnregisterSuspendResumeNotification(self.token);
        }
    }
}

pub struct Event(OwnedHandle);
impl Event {
    pub fn new(manual_reset: bool) -> Option<Self> {
        // SAFETY: creates an unnamed, non-inheritable event and transfers ownership only on success.
        unsafe { CreateEventW(None, manual_reset, false, None).ok().map(|h| Self(OwnedHandle::from_raw_handle(h.0))) }
    }
    pub fn set(&self) {
        // SAFETY: the owned handle remains open for the duration of SetEvent.
        unsafe {
            let _ = SetEvent(HANDLE(self.0.as_raw_handle()));
        }
    }
}

pub struct Timer(Option<OwnedHandle>);
impl Timer {
    pub fn new() -> Self {
        // SAFETY: each success transfers a newly created timer handle to OwnedHandle.
        let timer = [CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0].into_iter().find_map(|flag| unsafe {
            CreateWaitableTimerExW(None, None, flag, TIMER_ALL_ACCESS.0).ok().map(|h| OwnedHandle::from_raw_handle(h.0))
        });
        Self(timer)
    }
    pub fn pause(&self, time: Duration, stop: &Stop, event: Option<&Event>) {
        if time.is_zero() || stop.is_requested() {
            return;
        }
        if let (Some(timer), Some(event)) = (&self.0, event) {
            let handles = [HANDLE(event.0.as_raw_handle()), HANDLE(timer.as_raw_handle())];
            let due = -i64::try_from(time.as_nanos().div_ceil(100)).unwrap_or(i64::MAX);
            // SAFETY: both handles live through this wait and the relative due time is copied synchronously.
            unsafe {
                if SetWaitableTimer(handles[1], &due, 0, None, None, false).is_ok()
                    && WaitForMultipleObjects(&handles, false, INFINITE) != WAIT_FAILED
                {
                    return;
                }
            }
        }
        stop.wait(time);
    }
}

pub fn processes() -> Result<Vec<u32>, String> {
    let mut ids = vec![0; 1024];
    loop {
        let mut used = 0;
        let bytes = u32::try_from(std::mem::size_of_val(ids.as_slice())).map_err(|e| e.to_string())?;
        // SAFETY: ids is writable for exactly bytes bytes, and used points to a live u32.
        unsafe { K32EnumProcesses(ids.as_mut_ptr(), bytes, &mut used) }.ok().map_err(|e| e.to_string())?;
        if used < bytes {
            ids.truncate(used as usize / size_of::<u32>());
            return Ok(ids);
        }
        if ids.len() >= 1_048_576 {
            return Err("Too many processes to check.".into());
        }
        ids.resize(ids.len() * 2, 0);
    }
}

pub struct Process(OwnedHandle);
impl Process {
    pub fn open(pid: u32, terminate: bool) -> Option<Self> {
        let mut access = PROCESS_QUERY_LIMITED_INFORMATION;
        if terminate {
            access |= PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
        }
        // SAFETY: only a successful OpenProcess transfers an owned kernel handle.
        unsafe { OpenProcess(access, false, pid).ok().map(|h| Self(OwnedHandle::from_raw_handle(h.0))) }
    }
    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
    pub fn image(&self) -> Option<PathBuf> {
        let mut buffer = [0u16; 512];
        self.query(&mut buffer).or_else(|| self.query(&mut vec![0; 32768]))
    }
    fn query(&self, buffer: &mut [u16]) -> Option<PathBuf> {
        let mut size = u32::try_from(buffer.len()).ok()?;
        // SAFETY: size is in UTF-16 units, the buffer and process stay live for this query.
        unsafe { QueryFullProcessImageNameW(self.handle(), PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size) }.ok()?;
        Some(OsString::from_wide(buffer.get(..size as usize)?).into())
    }
    pub fn terminate(&self) -> bool {
        // SAFETY: caller verified the executable on this same live process handle.
        unsafe { TerminateProcess(self.handle(), 0) }.is_ok()
    }
    pub fn exited(&self, time: Duration) -> bool {
        // SAFETY: the process handle stays open until the wait returns.
        unsafe { WaitForSingleObject(self.handle(), u32::try_from(time.as_millis()).unwrap_or(400)) == WAIT_OBJECT_0 }
    }
}

/// A name that only one process at a time can have. Windows takes it back when the process ends, however that happens.
pub struct Token(#[expect(dead_code, reason = "held, not used")] OwnedHandle);
impl Token {
    /// `None` if somebody else has it, or if nobody can say.
    pub fn take(name: &str) -> Option<Self> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends in zero and outlives the call. A new handle is owned from here on. The error is read before anything else
        // can change it.
        unsafe {
            let handle = OwnedHandle::from_raw_handle(CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?.0);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(Self(handle))
        }
    }
}

pub fn program_files() -> Vec<PathBuf> {
    [w!("ProgramFilesDir"), w!("ProgramFilesDir (x86)")].into_iter().filter_map(program_folder).collect()
}
fn program_folder(name: PCWSTR) -> Option<PathBuf> {
    let mut data = [0u16; 32768];
    let mut size = u32::try_from(std::mem::size_of_val(&data)).ok()?;
    // SAFETY: names are terminated literals, data has size writable bytes, only REG_SZ is accepted.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion"),
            name,
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let end = data.iter().position(|v| *v == 0)?;
    Some(OsString::from_wide(data.get(..end)?).into())
}
