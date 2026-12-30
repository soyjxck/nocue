// SPDX-License-Identifier: GPL-3.0-or-later
//! Service Control Manager interop. All returned handles stay local to their owner.
use crate::{Factory, attempt, monitor, ms, platform, runtime, supervisor::Reason};
use std::{
    ffi::{OsStr, c_void},
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicI32, AtomicPtr, Ordering::SeqCst},
    },
    thread,
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_CALL_NOT_IMPLEMENTED, ERROR_MORE_DATA, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NEVER_STARTED,
            ERROR_SERVICE_NOT_ACTIVE, ERROR_SERVICE_SPECIFIC_ERROR,
        },
        System::Services::*,
    },
    core::{PCWSTR, PWSTR, Result as WinResult, w},
};

const NAME: PCWSTR = w!("noCUE");
const DELETE: u32 = 0x10000;
const CONFIGURE: u32 = SERVICE_CHANGE_CONFIG | SERVICE_QUERY_STATUS | SERVICE_START;
static FACTORY: OnceLock<Factory> = OnceLock::new();
static STATUS: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static REPORTING: Mutex<()> = Mutex::new(());
static RESULT: AtomicI32 = AtomicI32::new(1);

fn report(state: SERVICE_STATUS_CURRENT_STATE, code: i32) -> Result<(), String> {
    let _reporting = crate::lock(&REPORTING);
    // STOPPED closes the RPC context. A racing shutdown must never reuse it.
    let ptr = if state == SERVICE_STOPPED { STATUS.swap(std::ptr::null_mut(), SeqCst) } else { STATUS.load(SeqCst) };
    if ptr.is_null() {
        return Ok(());
    }
    let handle = SERVICE_STATUS_HANDLE(ptr);
    let pending = matches!(state, SERVICE_START_PENDING | SERVICE_STOP_PENDING);
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWin32ExitCode: if code == 0 { 0 } else { ERROR_SERVICE_SPECIFIC_ERROR.0 },
        dwServiceSpecificExitCode: code.unsigned_abs(),
        dwCheckPoint: u32::from(pending),
        dwWaitHint: if pending { 10000 } else { 0 },
    };
    // SAFETY: only the registered service and its handler report, before the one final STOPPED status.
    unsafe { SetServiceStatus(handle, &status) }.map_err(|e| e.to_string())
}

extern "system" fn control(code: u32, _event: u32, _data: *mut c_void, _context: *mut c_void) -> u32 {
    let reason = match code {
        SERVICE_CONTROL_INTERROGATE => return 0,
        SERVICE_CONTROL_STOP => Reason::Stop,
        SERVICE_CONTROL_SHUTDOWN => Reason::Shutdown,
        _ => return ERROR_CALL_NOT_IMPLEMENTED.0,
    };
    platform::callback(|host| {
        let _ = report(SERVICE_STOP_PENDING, 0);
        host.halt(reason);
    });
    0
}

extern "system" fn main_service(_argc: u32, _argv: *mut PWSTR) {
    let outcome = attempt(|| {
        // SAFETY: NAME and the unwind-safe handler are static. No context is passed.
        let handle = unsafe { RegisterServiceCtrlHandlerExW(NAME, Some(control), None) }.map_err(|e| e.to_string())?;
        STATUS.store(handle.0, SeqCst);
        report(SERVICE_START_PENDING, 0)?;
        let factory = FACTORY.get().ok_or("Missing service setup.")?;
        runtime::start(*factory, None, false, || report(SERVICE_RUNNING, 0))
    });
    let code = match outcome {
        Some(Ok(code)) => code,
        Some(Err(e)) => {
            if let Some(f) = FACTORY.get() {
                let _ = attempt(|| (f.log_error)(&e));
            }
            1
        }
        None => {
            platform::callback(|h| h.guard.alarm());
            1
        }
    };
    RESULT.store(code, SeqCst);
    if !STATUS.load(SeqCst).is_null() {
        let _ = attempt(|| report(SERVICE_STOPPED, code));
    }
}

pub fn dispatch(factory: Factory) -> Result<i32, String> {
    FACTORY.set(factory).map_err(|_| "The service has already started.")?;
    let mut name = wide("noCUE");
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(main_service) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: the table is terminated, and name and table live until the dispatcher returns.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.map_err(|e| e.to_string())?;
    Ok(RESULT.load(SeqCst))
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

struct Service(SC_HANDLE);
impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: each success from Open/Create transfers one service handle.
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}
impl Service {
    fn manager(access: u32) -> WinResult<Self> {
        // SAFETY: null strings select the local active database.
        unsafe { OpenSCManagerW(None, None, SC_MANAGER_CONNECT | access) }.map(Self)
    }
    fn open(&self, access: u32) -> WinResult<Self> {
        // SAFETY: self owns the SCM handle and NAME is a terminated literal.
        unsafe { OpenServiceW(self.0, NAME, access) }.map(Self)
    }
    fn status(&self) -> WinResult<SERVICE_STATUS_PROCESS> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        // SAFETY: the all-DWORD structure has no padding and is writable for its exact size.
        unsafe {
            let bytes = std::slice::from_raw_parts_mut(std::ptr::from_mut(&mut status).cast::<u8>(), size_of::<SERVICE_STATUS_PROCESS>());
            QueryServiceStatusEx(self.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed)?;
        }
        Ok(status)
    }
    fn wait_for(&self, target: SERVICE_STATUS_CURRENT_STATE, until: Instant) -> Result<(), String> {
        loop {
            if self.status().map_err(|e| e.to_string())?.dwCurrentState == target {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("Timed out waiting for the service to change state.".into());
            }
            thread::sleep(ms(100));
        }
    }

    /// Windows starts it again after a failure, twice. After the third one in a day it runs `rescue` instead.
    fn recovery(&self, binary: &str) -> WinResult<()> {
        let mut actions = [
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 1000 },
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 30_000 },
            SC_ACTION { Type: SC_ACTION_RUN_COMMAND, Delay: 60_000 },
        ];
        let mut command = wide(format!("{binary} rescue"));
        let recovery = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86400,
            lpCommand: PWSTR(command.as_mut_ptr()),
            cActions: 3,
            lpsaActions: actions.as_mut_ptr(),
            ..Default::default()
        };
        let flag = SERVICE_FAILURE_ACTIONS_FLAG { fFailureActionsOnNonCrashFailures: true.into() };
        // SAFETY: the two levels match their structures, and all pointed-to data outlives these calls.
        unsafe {
            ChangeServiceConfig2W(self.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some(std::ptr::from_ref(&recovery).cast()))?;
            ChangeServiceConfig2W(self.0, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, Some(std::ptr::from_ref(&flag).cast()))
        }
    }

    fn set_start(&self, kind: SERVICE_START_TYPE) -> WinResult<()> {
        // SAFETY: only start type is supplied. Null strings leave every other field alone.
        unsafe {
            ChangeServiceConfigW(
                self.0,
                ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                kind,
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
        }
    }

    fn stop(&self, deadline: Instant) -> Result<(), String> {
        let state = self.status().map_err(|e| e.to_string())?.dwCurrentState;
        if state != SERVICE_STOPPED && state != SERVICE_STOP_PENDING {
            // SAFETY: self owns an open service, and the status output is writable.
            if let Err(e) = unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) }
                && e.code() != ERROR_SERVICE_NOT_ACTIVE.to_hresult()
            {
                return Err(e.to_string());
            }
        }
        self.wait_for(SERVICE_STOPPED, deadline)
    }

    fn delete(&self) -> WinResult<()> {
        // SAFETY: only called on a live handle opened for deletion.
        unsafe { DeleteService(self.0) }
    }
}

fn binary_path() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Windows runs it as SYSTEM. In a folder where anybody can write, that could be anybody's program.
    if !monitor::in_program_files(&exe) {
        return Err("Install noCUE with its installer, which puts it in Program Files.".into());
    }
    Ok(format!("\"{}\"", exe.to_str().ok_or("Invalid service path.")?))
}

pub fn install() -> Result<(), String> {
    let path = binary_path()?;
    let binary = wide(&path);
    let scm = Service::manager(SC_MANAGER_CREATE_SERVICE).map_err(|e| e.to_string())?;
    let access = CONFIGURE | DELETE;
    let (service, created) = match scm.open(access) {
        Ok(s) => {
            // SAFETY: the path is quoted and terminated, the other strings are static.
            unsafe {
                ChangeServiceConfigW(
                    s.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(binary.as_ptr()),
                    None,
                    None,
                    None,
                    w!("LocalSystem"),
                    None,
                    NAME,
                )
            }
            .map_err(|e| e.to_string())?;
            (s, false)
        }
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {
            // SAFETY: the path and names remain valid through creation. Null account selects LocalSystem.
            let handle = unsafe {
                CreateServiceW(
                    scm.0,
                    NAME,
                    NAME,
                    access,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(binary.as_ptr()),
                    None,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .map_err(|e| e.to_string())?;
            (Service(handle), true)
        }
        Err(e) => return Err(e.to_string()),
    };
    // The second one is for `platform::stay_in_memory`.
    let mut privileges = wide("SeChangeNotifyPrivilege\0SeIncreaseWorkingSetPrivilege\0");
    let required = SERVICE_REQUIRED_PRIVILEGES_INFOW { pmszRequiredPrivileges: PWSTR(privileges.as_mut_ptr()) };
    // SAFETY: privilege info points to a live, double-terminated MULTI_SZ.
    let result =
        unsafe { ChangeServiceConfig2W(service.0, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, Some(std::ptr::from_ref(&required).cast())) }
            .and_then(|()| service.recovery(&path));
    if created && result.is_err() {
        let _ = service.delete();
    }
    result.map_err(|e| e.to_string())
}

pub fn start() -> Result<(), String> {
    let service = Service::manager(0).and_then(|scm| scm.open(CONFIGURE)).map_err(|e| e.to_string())?;
    if service.status().map_err(|e| e.to_string())?.dwCurrentState == SERVICE_STOPPED {
        service.recovery(&binary_path()?).and_then(|()| service.set_start(SERVICE_AUTO_START)).map_err(|e| e.to_string())?;
        // SAFETY: no command line arguments are passed, the handle has SERVICE_START.
        unsafe { StartServiceW(service.0, None) }.map_err(|e| e.to_string())?;
    }
    service.wait_for(SERVICE_RUNNING, Instant::now() + ms(20000))
}

/// Stops the service and keeps Windows from starting it again. False if a cooler is not safe after that. Then somebody has to go on trying,
/// so the service is back, unless the user wants it gone `anyway`. `is_safe` asks the coolers. It is told whether one has to be there.
pub fn stop(anyway: bool, is_safe: impl Fn(bool) -> bool) -> Result<bool, String> {
    let access = CONFIGURE | SERVICE_STOP;
    match Service::manager(0).and_then(|scm| scm.open(access)) {
        Ok(service) => stop_with(&service, anyway, is_safe),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(is_safe(false) || anyway),
        Err(e) => Err(e.to_string()),
    }
}

/// What `stop` needs from a service, so that it can be tested without one.
pub(crate) trait Stoppable {
    /// Whether it says that every cooler was safe when it ended. False if it failed or crashed, however long ago.
    fn halt(&self) -> Result<bool, String>;
    /// Whether Windows may start it.
    fn enable(&self, on: bool) -> Result<(), String>;
    fn run(&self) -> Result<(), String>;
}

impl Stoppable for Service {
    fn halt(&self) -> Result<bool, String> {
        self.stop(Instant::now() + ms(20_000))?;
        let code = self.status().map_err(|e| e.to_string())?.dwWin32ExitCode;
        Ok(code == 0 || code == ERROR_SERVICE_NEVER_STARTED.0)
    }
    fn enable(&self, on: bool) -> Result<(), String> {
        self.set_start(if on { SERVICE_AUTO_START } else { SERVICE_DISABLED }).map_err(|e| e.to_string())
    }
    fn run(&self) -> Result<(), String> {
        // SAFETY: no command line arguments are passed, the handle has SERVICE_START.
        unsafe { StartServiceW(self.0, None) }.map_err(|e| e.to_string())
    }
}

pub(crate) fn stop_with(service: &impl Stoppable, anyway: bool, is_safe: impl Fn(bool) -> bool) -> Result<bool, String> {
    // Nothing is changed before the cooler has said itself that it is safe. Should all of this be cut short, there is nothing to put back, and
    // a service that has failed is started again by Windows and goes on looking after the cooler.
    let went_well = service.halt()?;
    let is_confirmed = went_well && is_safe(false);
    service.enable(false)?;
    // Windows, or somebody else, may have started it again just before that.
    let stopped = service.halt();
    // One that failed has lost a cooler that this process knows nothing about. So it is not enough that there is none to be seen.
    let is_fine = match stopped {
        Ok(went_well) => is_confirmed && went_well || is_safe(true),
        Err(_) => false,
    };
    if stopped.is_ok() && (is_fine || anyway) {
        return Ok(true);
    }
    let back = service.enable(true).and_then(|()| service.run());
    match (stopped, back) {
        (Err(problem), _) => Err(problem),
        (Ok(_), Err(problem)) => {
            Err(format!("The cooler did not confirm its own mode, and noCUE could not be started again: {problem} Check the cooler now."))
        }
        (Ok(_), Ok(())) => Ok(false),
    }
}

/// Removes the service. False if a cooler was not safe after stopping it.
pub fn uninstall(anyway: bool, is_safe: impl Fn(bool) -> bool) -> Result<bool, String> {
    let access = CONFIGURE | SERVICE_STOP | DELETE;
    let service = match Service::manager(0).and_then(|scm| scm.open(access)) {
        Ok(service) => service,
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => return Ok(true),
        Err(e) => return Err(e.to_string()),
    };
    // Also if it is stopped already. Whoever did that may have been cut short.
    if !stop_with(&service, anyway, is_safe)? {
        return Ok(false);
    }
    service.delete().map_err(|e| e.to_string())?;
    Ok(true)
}

/// Whether the service runs, or is about to.
pub fn is_running() -> Result<bool, String> {
    match Service::manager(0).and_then(|scm| scm.open(SERVICE_QUERY_STATUS)).and_then(|service| service.status()) {
        Ok(status) => Ok(status.dwCurrentState != SERVICE_STOPPED),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(false),
        Err(e) => Err(format!("Cannot tell whether the noCUE service is running: {e}")),
    }
}

pub fn is_installed() -> Result<bool, String> {
    match Service::manager(0).and_then(|scm| scm.open(SERVICE_QUERY_STATUS)) {
        Ok(_) => Ok(true),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(false),
        Err(e) => Err(format!("Cannot tell whether the noCUE service is installed: {e}")),
    }
}

pub fn stop_corsair(trusted: fn(&Path) -> bool) -> Result<(), String> {
    let scm = Service::manager(SC_MANAGER_ENUMERATE_SERVICE).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + ms(6000);
    let mut resume = 0;
    let mut failure = None;
    let mut buffer = vec![0usize; 262144 / size_of::<usize>()];
    loop {
        let (mut needed, mut count) = (0, 0);
        // SAFETY: the initialized allocation is pointer-aligned and exclusively writable for its byte size.
        let result = unsafe {
            let bytes = std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), std::mem::size_of_val(buffer.as_slice()));
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                None,
            )
        };
        if let Err(e) = &result
            && (e.code() != ERROR_MORE_DATA.to_hresult() || count == 0)
        {
            return Err(e.to_string());
        }
        if count as usize > std::mem::size_of_val(buffer.as_slice()) / size_of::<ENUM_SERVICE_STATUS_PROCESSW>() {
            return Err("Invalid service list.".into());
        }
        // SAFETY: SCM filled count entries at the beginning of this aligned, size-checked buffer.
        let entries = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) };
        for entry in entries {
            let pid = entry.ServiceStatusProcess.dwProcessId;
            let Some(process) = platform::Process::open(pid, false) else {
                continue;
            };
            if !process.image().is_some_and(|p| trusted(&p)) {
                continue;
            }
            // SAFETY: each name points to a terminated string in the still live enumeration buffer.
            let service = unsafe { OpenServiceW(scm.0, PCWSTR(entry.lpServiceName.0), SERVICE_STOP | SERVICE_QUERY_STATUS) }.map(Service);
            let Ok(service) = service else {
                failure = Some("Cannot open a Corsair service.".into());
                continue;
            };
            // Keep the process object alive and verify its current service mapping before sending STOP.
            if !service.status().is_ok_and(|s| s.dwProcessId == pid) {
                continue;
            }
            if Instant::now() >= deadline {
                return Err("Timed out closing Corsair services.".into());
            }
            if let Err(e) = service.stop(deadline) {
                failure = Some(e);
            }
        }
        if result.is_ok() {
            break;
        }
    }
    failure.map_or(Ok(()), Err)
}
