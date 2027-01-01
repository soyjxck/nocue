// SPDX-License-Identifier: GPL-3.0-or-later
//! The only place that borrows memory or handles across the Windows ABI.
use std::{
    cell::UnsafeCell,
    fs::File,
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nocue_core::{
    device::{DeviceError, DeviceResult},
    limit::Limit,
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW, CR_BUFFER_SMALL,
                CR_SUCCESS,
            },
            HumanInterfaceDevice::{
                HID_USAGE_PAGE_CONSUMER, HIDD_ATTRIBUTES, HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData,
                HidD_GetAttributes, HidD_GetHidGuid, HidD_GetPreparsedData, HidD_GetSerialNumberString, HidP_GetButtonCaps, HidP_GetCaps,
                HidP_GetUsages, HidP_Input, HidP_MaxUsageListLength, PHIDP_PREPARSED_DATA,
            },
        },
        Foundation::{ERROR_IO_PENDING, HANDLE, HLOCAL, LocalFree, NTSTATUS, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Security::{
            Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{ReadFile, WriteFile},
        System::{
            IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
            Threading::{
                CreateEventW, CreateMutexW, MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
            },
        },
    },
    core::{Error, HRESULT, PCWSTR, w},
};

use crate::hid::io_error;
pub(crate) mod usb;

fn failure(error: Error) -> DeviceError {
    io_error(error.code().0 & 0xffff)
}

/// The paths of all HID devices that are there now.
pub(super) fn paths() -> DeviceResult<Vec<String>> {
    // SAFETY: needs no input.
    let class = unsafe { HidD_GetHidGuid() };
    let mut list = Vec::new();
    let result = loop {
        let mut len = 0;
        // SAFETY: both outputs are writable, the list for exactly the length that is passed along with it.
        let result = unsafe {
            match CM_Get_Device_Interface_List_SizeW(&mut len, &class, None, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) {
                CR_SUCCESS => {
                    list.resize(len as usize, 0);
                    CM_Get_Device_Interface_ListW(&class, None, &mut list, CM_GET_DEVICE_INTERFACE_LIST_PRESENT)
                }
                failed => failed,
            }
        };
        // Another device can be plugged in between the two calls.
        if result != CR_BUFFER_SMALL {
            break result;
        }
    };
    if result != CR_SUCCESS {
        return Err(DeviceError::bad_reply(format!("Windows cannot list the HID devices (error {}).", result.0)));
    }
    Ok(list.split(|&c| c == 0).filter(|path| !path.is_empty()).map(String::from_utf16_lossy).collect())
}

pub(super) fn attributes(file: &File) -> Option<(u16, u16, u16)> {
    let mut attr = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
    // SAFETY: the borrowed file remains open and the SDK's sized output is writable.
    (unsafe { HidD_GetAttributes(HANDLE(file.as_raw_handle()), &mut attr) } != 0).then_some((
        attr.VendorID,
        attr.ProductID,
        attr.VersionNumber,
    ))
}

pub(super) struct Descriptor {
    data: PHIDP_PREPARSED_DATA,
    pub(super) caps: HIDP_CAPS,
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: only a successful HidD_GetPreparsedData constructs this owner.
        unsafe { HidD_FreePreparsedData(self.data) };
    }
}

pub(super) fn details(file: &File) -> (Option<Descriptor>, Option<String>) {
    let h = HANDLE(file.as_raw_handle());
    let mut data = PHIDP_PREPARSED_DATA::default();
    // SAFETY: h stays open. The descriptor owns the returned data even if reading its caps fails.
    let descriptor = unsafe {
        if HidD_GetPreparsedData(h, &mut data) != 0 && data.0 != 0 {
            let mut desc = Descriptor { data, caps: HIDP_CAPS::default() };
            (HidP_GetCaps(data, &mut desc.caps) == HIDP_STATUS_SUCCESS).then_some(desc)
        } else {
            None
        }
    };
    let mut serial = [0u16; 128];
    // SAFETY: h stays open and the UTF-16 output is writable for the supplied byte length.
    let serial_ok = unsafe { HidD_GetSerialNumberString(h, serial.as_mut_ptr().cast(), size_of_val(&serial) as u32) != 0 };
    let number = serial_ok.then(|| String::from_utf16_lossy(&serial).trim_end_matches('\0').trim().to_owned());
    (descriptor, number.filter(|s| !s.is_empty()))
}

pub(super) struct Consumer {
    descriptor: Descriptor,
    report_ids: Vec<u8>,
    capacity: u32,
}

impl Descriptor {
    pub(super) fn consumer(self) -> Option<Consumer> {
        let report_ids = consumer_report_ids(self.caps.NumberInputButtonCaps, |buttons, count| {
            // SAFETY: self owns the descriptor. count starts at the number of writable entries.
            unsafe { HidP_GetButtonCaps(HidP_Input, buttons.as_mut_ptr(), count, self.data) }
        })?;
        // SAFETY: self owns the descriptor for the duration of this query.
        let capacity = unsafe { HidP_MaxUsageListLength(HidP_Input, Some(HID_USAGE_PAGE_CONSUMER), self.data) };
        Some(Consumer { descriptor: self, report_ids, capacity })
    }
}

impl Consumer {
    pub(super) fn usages(&self, report: &[u8]) -> Option<Vec<u16>> {
        decode_consumer(report, self.descriptor.caps.InputReportByteLength, &self.report_ids, self.capacity, |input, usages, count| {
            // SAFETY: the descriptor is live, count is the writable capacity, and the private
            // report copy has exactly the descriptor's input length, including its report ID.
            unsafe { HidP_GetUsages(HidP_Input, HID_USAGE_PAGE_CONSUMER, None, usages.as_mut_ptr(), count, self.descriptor.data, input) }
        })
    }
}

// A collection can multiplex buttons and unrelated reports. Only a report that actually
// describes Consumer buttons can signal their release.
fn consumer_report_ids(count: u16, get: impl FnOnce(&mut [HIDP_BUTTON_CAPS], &mut u16) -> NTSTATUS) -> Option<Vec<u8>> {
    if !(1..=1024).contains(&count) {
        return None;
    }
    let mut buttons = vec![HIDP_BUTTON_CAPS::default(); usize::from(count)];
    let mut used = count;
    if get(&mut buttons, &mut used) != HIDP_STATUS_SUCCESS || used != count {
        return None;
    }
    let ids: Vec<_> = buttons.iter().filter(|b| b.UsagePage == HID_USAGE_PAGE_CONSUMER).map(|b| b.ReportID).collect();
    (!ids.is_empty()).then_some(ids)
}

fn decode_consumer(
    report: &[u8],
    input_len: u16,
    report_ids: &[u8],
    capacity: u32,
    get: impl FnOnce(&mut [u8], &mut [u16], &mut u32) -> NTSTATUS,
) -> Option<Vec<u16>> {
    if !(2..=1024).contains(&input_len) || report.len() != usize::from(input_len) || !report_ids.contains(report.first()?) {
        return None;
    }
    if !(1..=1024).contains(&capacity) {
        return None;
    }
    let mut usages = vec![0; capacity as usize];
    let mut count = capacity;
    if get(&mut report.to_vec(), &mut usages, &mut count) != HIDP_STATUS_SUCCESS || count > capacity {
        return None;
    }
    usages.truncate(count as usize);
    Some(usages)
}

#[cfg(test)]
mod consumer_tests;

fn wait_ms(remaining: Duration) -> u32 {
    if remaining.is_zero() { 0 } else { remaining.as_millis().clamp(1, 10) as u32 }
}

/// Shared by all programs that open one with this name. If Windows does not give it out, everybody goes on without.
pub struct SharedMutex(Option<OwnedHandle>);

/// Held until it is dropped, on the thread that got it.
pub struct Guard<'a> {
    handle: &'a OwnedHandle,
    // Windows requires ReleaseMutex on the acquiring thread.
    _thread: PhantomData<Rc<()>>,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        // SAFETY: successful acquisition is the only way to construct this !Send guard.
        unsafe {
            let _ = ReleaseMutex(HANDLE(self.handle.as_raw_handle()));
        }
    }
}

// Debug integration tests share a process-private name. The first choice is permanent, so
// starting isolation late fails instead of quietly mixing real and simulated traffic.
#[cfg(debug_assertions)]
static GUARD_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

impl SharedMutex {
    /// Call before constructing any device families, in a dedicated test executable only.
    /// A test must refuse to run if a driver already selected the system-wide name.
    #[cfg(debug_assertions)]
    pub fn isolate_for_tests() -> bool {
        let private = format!(r"Local\noCUE-test-{}", std::process::id());
        GUARD_NAME.get_or_init(|| private.clone()) == &private
    }

    pub fn new(name: &str) -> Self {
        #[cfg(debug_assertions)]
        let name = if name == crate::CORSAIR_MUTEX { GUARD_NAME.get_or_init(|| name.to_owned()).as_str() } else { name };
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let name = PCWSTR(name.as_ptr());
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: both strings are NUL terminated. The SECURITY_ATTRIBUTES points to a live SDDL
        // allocation until CreateMutexW returns. Only the new owned handle escapes this block.
        unsafe {
            let result = ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:(A;;GA;;;WD)"), SDDL_REVISION_1, &mut descriptor, None);
            let created = result.and_then(|()| {
                let attrs = SECURITY_ATTRIBUTES {
                    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor.0,
                    ..Default::default()
                };
                let mutex = CreateMutexW(Some(&attrs), false, name);
                let _ = LocalFree(Some(HLOCAL(descriptor.0)));
                mutex
            });
            // An existing mutex may allow synchronisation but deny full control.
            let handle = created.or_else(|_| OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE, false, name));
            Self(handle.ok().map(|h| OwnedHandle::from_raw_handle(h.0)))
        }
    }

    /// `None` when somebody else keeps it for longer than `wait`. Then it is better to go on without it than not to look after a cooler.
    pub fn acquire(&self, wait: Duration, limit: &Limit, closed: &AtomicBool) -> DeviceResult<Option<Guard<'_>>> {
        let Some(handle) = &self.0 else { return Ok(None) };
        let start = Instant::now();
        loop {
            check(closed, limit)?;
            let ms = wait_ms(wait.saturating_sub(start.elapsed()).min(limit.remaining()));
            // SAFETY: handle belongs to self and remains live for any returned guard.
            match unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), ms) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Some(Guard { handle, _thread: PhantomData })),
                WAIT_TIMEOUT if start.elapsed() < wait => {}
                _ => return Ok(None),
            }
        }
    }
}

pub(super) enum Operation<'a> {
    Usb(&'a usb::Interface, usb::Command<'a>),
    Read(&'a mut [u8]),
    Write(&'a [u8]),
    GetFeature(&'a mut [u8]),
    SetFeature(&'a [u8]),
    Flush,
}

pub(super) fn cancel_all(file: &File) {
    // SAFETY: the file is still borrowed. Each issuing thread drains its own request before returning.
    unsafe {
        let _ = CancelIoEx(HANDLE(file.as_raw_handle()), None);
    }
}

fn check(closed: &AtomicBool, limit: &Limit) -> DeviceResult<()> {
    if closed.load(Ordering::Acquire) { Err(DeviceError::lost("The HID connection is closed.")) } else { limit.check() }
}

struct Pending<'a> {
    file: &'a File,
    request: &'a UnsafeCell<OVERLAPPED>,
    event: OwnedHandle,
    operation: Operation<'a>,
    armed: bool,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.armed {
            let file = HANDLE(self.file.as_raw_handle());
            // SAFETY: the guard still owns the buffer borrow and event, and borrows the stationary OVERLAPPED.
            // Even if cancellation loses the race, wait out the original request before releasing any of them.
            unsafe {
                let _ = CancelIoEx(file, Some(self.request.get()));
                let _ = GetOverlappedResult(file, self.request.get(), &mut 0, true);
            }
        }
    }
}

// HIDClass upper-edge control codes from hidclass.h. Use overlapped requests for controls too.
const SET_FEATURE: u32 = (0x0b << 16) | (100 << 2) | 1;
const GET_FEATURE: u32 = (0x0b << 16) | (100 << 2) | 2;
const FLUSH_QUEUE: u32 = (0x0b << 16) | (101 << 2) | 3;

pub(super) fn transfer(file: &File, operation: Operation<'_>, limit: &Limit, closed: &AtomicBool) -> DeviceResult<usize> {
    check(closed, limit)?;
    // SAFETY: an unnamed, manual-reset event, returned new and owned on success.
    let event = unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, true, false, PCWSTR::null()).map_err(failure)?.0) };
    let request = UnsafeCell::new(OVERLAPPED { hEvent: HANDLE(event.as_raw_handle()), ..Default::default() });
    let mut pending = Pending { file, request: &request, event, operation, armed: true };
    let h = HANDLE(file.as_raw_handle());
    let ov = request.get();
    // SAFETY: all lengths fit a DWORD (checked in hid.rs). The request stays at a fixed address in
    // UnsafeCell. Pending retains the exclusive output or shared input borrow until completion,
    // including on unwind, and never exposes a pending operation to safe code.
    let submitted = unsafe {
        match &mut pending.operation {
            Operation::Usb(interface, command) => interface.submit(command, ov),
            Operation::Read(buf) => ReadFile(h, Some(buf), None, Some(ov)),
            Operation::Write(buf) => WriteFile(h, Some(buf), None, Some(ov)),
            Operation::SetFeature(buf) => {
                DeviceIoControl(h, SET_FEATURE, Some(buf.as_ptr().cast()), buf.len() as u32, None, 0, None, Some(ov))
            }
            Operation::GetFeature(buf) => {
                DeviceIoControl(h, GET_FEATURE, None, 0, Some(buf.as_mut_ptr().cast()), buf.len() as u32, None, Some(ov))
            }
            Operation::Flush => DeviceIoControl(h, FLUSH_QUEUE, None, 0, None, 0, None, Some(ov)),
        }
    };
    if let Err(e) = submitted {
        if e.code() != HRESULT::from(ERROR_IO_PENDING) {
            pending.armed = false;
            return Err(failure(e));
        }
        #[cfg(test)]
        PANIC_ON_PENDING.with(|flag| assert!(!flag.replace(false), "simulated panic during a pending transfer"));
        loop {
            check(closed, limit)?;
            // SAFETY: this event is private to the live request. Short waits also cover a close racing submission.
            match unsafe { WaitForSingleObject(HANDLE(pending.event.as_raw_handle()), wait_ms(limit.remaining())) } {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT => continue,
                _ => return Err(DeviceError::lost("The HID wait failed.")),
            }
        }
    }
    let mut transferred = 0;
    // SAFETY: the event signalled or submission completed synchronously. All borrows are still held.
    unsafe { GetOverlappedResult(h, ov, &mut transferred, true) }.map_err(failure)?;
    pending.armed = false;
    check(closed, limit)?;
    Ok(transferred as usize)
}

#[cfg(test)]
thread_local! {
    pub(super) static PANIC_ON_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn pipe_server(name: &str) -> std::io::Result<File> {
    use windows::Win32::{
        Storage::FileSystem::PIPE_ACCESS_DUPLEX,
        System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS},
    };
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the test name is terminated, parameters specify one local byte pipe, and only a valid new handle enters File.
    unsafe {
        let h = CreateNamedPipeW(PCWSTR(name.as_ptr()), PIPE_ACCESS_DUPLEX, PIPE_REJECT_REMOTE_CLIENTS, 1, 4096, 4096, 0, None);
        if h.is_invalid() { Err(std::io::Error::last_os_error()) } else { Ok(File::from_raw_handle(h.0)) }
    }
}
