// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use nocue_core::{
    device::{DeviceError, DeviceResult},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};
use windows::Win32::{
    Devices::HumanInterfaceDevice::{HID_USAGE_PAGE_CONSUMER, HIDP_CAPS},
    Storage::FileSystem::{FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE},
};

use crate::native::{self, Operation};

#[derive(Default)]
pub struct WindowsHid {
    /// The vendor somebody asked for last, and all paths that were there. `None` for devices of others. What is known about a path stays the
    /// same for as long as the device is there, and asking all of them again takes twenty times as long as listing them.
    seen: Mutex<(u16, HashMap<String, Option<HidInfo>>)>,
}

impl WindowsHid {
    pub fn new() -> Self {
        Self::default()
    }
}

impl HidSystem for WindowsHid {
    fn enumerate(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
        let paths = native::paths()?;
        let (vendor, mut old) = std::mem::take(&mut *self.seen.lock().unwrap_or_else(PoisonError::into_inner));
        if vendor != vendor_id {
            old.clear();
        }
        let (mut seen, mut found) = (HashMap::new(), Vec::new());
        for path in paths {
            let info = old.remove(&path).unwrap_or_else(|| inspect(&path, vendor_id));
            // One that could not be examined may answer the next time.
            if info.as_ref().is_none_or(|info| info.input_len != 0) {
                seen.insert(path, info.clone());
            }
            found.extend(info);
        }
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = (vendor_id, seen);
        Ok(found)
    }

    fn enumerate_fresh(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
        // A USB reset need not leave the path absent for an entire polling interval.
        let found = native::paths()?.into_iter().filter_map(|path| inspect(&path, vendor_id)).collect();
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).1.clear();
        Ok(found)
    }

    fn open_verified(&self, device: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        Ok(Box::new(Connection::open(device.clone(), true)?))
    }

    fn open(&self, device: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        Ok(Box::new(Connection::open(device.clone(), false)?))
    }
}

pub(super) fn io_error(code: i32) -> DeviceError {
    // Missing, reset, surprise removal and aborted transfers all require a fresh handle.
    match code {
        2 | 3 | 6 | 20 | 21 | 31 | 55 | 109 | 232 | 233 | 321 | 433 | 483 | 507 | 995 | 1111 | 1117 | 1164 | 1167 | 1200 | 1236 | 1617
        | 4319 => DeviceError::lost(format!("The HID connection was lost (Windows error {code}).")),
        121 | 1460 => DeviceError::timeout("The HID device did not respond in time."),
        5 | 32 => DeviceError::bad_reply("Cannot access the HID device. Close other control software and try again."),
        _ => DeviceError::bad_reply(format!("HID communication failed (Windows error {code}).")),
    }
}

fn hex(path: &str, key: &str, digits: usize) -> Option<u16> {
    let lower = path.to_ascii_lowercase();
    let (_, tail) = lower.split_once(key)?;
    u16::from_str_radix(tail.get(..digits)?, 16).ok()
}

fn options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0);
    opts
}

fn inspect(path: &str, vendor_id: u16) -> Option<HidInfo> {
    let vendor = hex(path, "vid_", 4);
    if vendor.is_some_and(|v| v != vendor_id) {
        return None;
    }
    let interface = hex(path, "&mi_", 2).and_then(|i| u8::try_from(i).ok());
    // Open with no data access. Retain identifiable, inaccessible collections so rescue cannot
    // mistake them for a confirmed release, and continue inspecting the rest of the list.
    let metadata = options().access_mode(0).open(path).ok();
    let attributes = metadata.as_ref().and_then(native::attributes);
    let (vid, product_id) = match attributes {
        Some((vendor, product, _)) => (vendor, product),
        None => (vendor?, hex(path, "&pid_", 4)?),
    };
    if vid != vendor_id {
        return None;
    }
    let (descriptor, serial) = metadata.as_ref().filter(|_| attributes.is_some()).map(native::details).unwrap_or_default();
    let caps = descriptor.map(|d| d.caps).unwrap_or_default();
    Some(HidInfo {
        path: path.into(),
        vendor_id,
        product_id,
        interface,
        usage_page: caps.UsagePage,
        usage: caps.Usage,
        serial,
        input_len: usize::from(caps.InputReportByteLength),
        output_len: usize::from(caps.OutputReportByteLength),
        feature_len: usize::from(caps.FeatureReportByteLength),
    })
}

fn consumer_input(info: &HidInfo) -> bool {
    info.usage_page == HID_USAGE_PAGE_CONSUMER && info.usage == 1 && info.input_len != 0 && info.output_len == 0 && info.feature_len == 0
}

fn same_device(info: &HidInfo, attributes: (u16, u16, u16), caps: &HIDP_CAPS, serial: Option<String>) -> bool {
    attributes.0 == info.vendor_id
        && attributes.1 == info.product_id
        && serial == info.serial
        && caps.UsagePage == info.usage_page
        && caps.Usage == info.usage
        && usize::from(caps.InputReportByteLength) == info.input_len
        && usize::from(caps.OutputReportByteLength) == info.output_len
        && usize::from(caps.FeatureReportByteLength) == info.feature_len
}

struct Connection {
    info: HidInfo,
    file: Mutex<Option<Arc<File>>>,
    consumer: Option<native::Consumer>,
    closed: AtomicBool,
}

impl Connection {
    fn open(info: HidInfo, require_serial: bool) -> DeviceResult<Self> {
        let read_only = consumer_input(&info);
        let file = options()
            .read(true)
            .write(!read_only)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            .open(&info.path)
            .map_err(|e| io_error(e.raw_os_error().unwrap_or_default()))?;
        // Use the descriptor of the open handle. A path can be reused between enumeration and open.
        let mut consumer = None;
        if require_serial || read_only {
            let changed = || DeviceError::lost("The USB device changed. Check the connection and try again.");
            let attributes = native::attributes(&file).ok_or_else(changed)?;
            let (descriptor, serial) = native::details(&file);
            let descriptor = descriptor.ok_or_else(changed)?;
            if (require_serial && serial.is_none()) || !same_device(&info, attributes, &descriptor.caps, serial) {
                return Err(changed());
            }
            if read_only {
                consumer = descriptor.consumer();
            }
        }
        Ok(Self { info, file: Mutex::new(Some(Arc::new(file))), consumer, closed: AtomicBool::new(false) })
    }

    fn check_len(&self, expected: usize, actual: usize) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The HID connection is closed."));
        }
        if actual != expected || expected == 0 || u32::try_from(expected).is_err() {
            return Err(DeviceError::not_allowed("The HID report size is wrong."));
        }
        Ok(())
    }

    fn transfer(&self, op: Operation<'_>, limit: &Limit) -> DeviceResult<usize> {
        // The lock only protects acquisition of a reference. Closing never waits on an IO call.
        let file = self
            .file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| DeviceError::lost("The HID connection is closed."))?;
        native::transfer(&file, op, limit, &self.closed)
    }
}

impl HidConnection for Connection {
    fn usb_version(&self) -> Option<u16> {
        let file = self.file.lock().ok()?.clone()?;
        let (vid, pid, version) = native::attributes(&file)?;
        (vid == self.info.vendor_id && pid == self.info.product_id && version != 0).then_some(version)
    }

    fn info(&self) -> &HidInfo {
        &self.info
    }

    fn consumer_usages(&self, report: &[u8]) -> Option<Vec<u16>> {
        self.check_len(self.info.input_len, report.len()).ok()?;
        self.consumer.as_ref()?.usages(report)
    }

    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.check_len(self.info.output_len, report.len())?;
        if self.transfer(Operation::Write(report), limit)? != report.len() {
            return Err(DeviceError::bad_reply("Windows wrote an incomplete HID report."));
        }
        Ok(())
    }

    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        let len = self.info.input_len;
        self.check_len(len, report.len().min(len))?;
        self.transfer(Operation::Read(&mut report[..len]), limit)
    }

    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.check_len(self.info.feature_len, report.len())?;
        self.transfer(Operation::SetFeature(report), limit).map(|_| ())
    }

    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        self.check_len(self.info.feature_len, report.len())?;
        let count = self.transfer(Operation::GetFeature(report), limit)?;
        // Windows synthesises a leading zero for unnumbered reports.
        if count < report.len().saturating_sub(usize::from(report.first() == Some(&0))) {
            return Err(DeviceError::bad_reply("Windows returned an incomplete HID feature report."));
        }
        Ok(())
    }

    fn discard_input(&self) -> DeviceResult<()> {
        self.transfer(Operation::Flush, &Limit::time_only(Duration::from_millis(15))).map(|_| ())
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let file = self.file.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(file) = file {
            native::cancel_all(&file);
        }
    }
}

#[cfg(test)]
#[path = "pipe.rs"]
mod tests;
