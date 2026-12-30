// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds the process of the installed service.

use windows::{
    Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_HANDLE, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS_PROCESS, SERVICE_WIN32_OWN_PROCESS,
    },
    core::{HSTRING, PCWSTR},
};

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the only owner of a handle that one of the two calls below opened.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// `None` unless the service is installed and running in a process of its own. Only an administrator can install one, so unlike the
/// name of a pipe or a program, this cannot be faked by the user's programs.
pub fn process_of(service: &str) -> Option<u32> {
    // SAFETY: no texts are passed: the service manager of this PC.
    let manager = Handle(unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }.ok()?);
    // SAFETY: an open manager, and a text that ends in zero and outlives the call.
    let service = Handle(unsafe { OpenServiceW(manager.0, &HSTRING::from(service), SERVICE_QUERY_STATUS) }.ok()?);
    let mut status = SERVICE_STATUS_PROCESS::default();
    // SAFETY: the structure is nothing but numbers, so it may be written byte by byte. Nothing else uses it meanwhile.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut status).cast::<u8>(), size_of::<SERVICE_STATUS_PROCESS>()) };
    // SAFETY: an open service, a buffer that knows its own length, and a number that is written during the call.
    unsafe { QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut 0) }.ok()?;
    let own_process = status.dwServiceType.0 & SERVICE_WIN32_OWN_PROCESS.0 != 0;
    (status.dwCurrentState == SERVICE_RUNNING && own_process && status.dwProcessId != 0).then_some(status.dwProcessId)
}
