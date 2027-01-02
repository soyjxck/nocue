// SPDX-License-Identifier: GPL-3.0-or-later
// USBXpress CTS, endpoints, queries and cooling commands from liquidctl/driver/{asetek,asetek_pro}.py
// and OpenLinkHub src/devices/{hydro,platinum,psudongle} (both GPL-3.0-or-later).
//! Windows interfaces already bound to WinUSB or a serial port driver.
//! No USB driver installation, device resets, flash writes or pairing.
use super::{Operation, check, failure, transfer};
use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    limit::Limit,
    usb::{UsbConnection, UsbInfo, UsbSystem},
};
use std::{
    fs::{File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows::{
    Win32::{
        Devices::{Communication::*, DeviceAndDriverInstallation::*, Usb::*},
        Foundation::HANDLE,
        Storage::FileSystem::FILE_FLAG_OVERLAPPED,
        System::{IO::OVERLAPPED, Registry::*},
    },
    core::{GUID, PCWSTR, w},
};

const COM: GUID = GUID::from_u128(0x86e0d1e0_8089_11d0_9ce4_08003e301f73);
const AXI: u16 = 0x1c00;
const AX1500I: u16 = 0x1c02;
const AX1600I: u16 = 0x1c11;

fn product(instance: &str) -> Option<u16> {
    let mut parts = instance.split('\\');
    if !parts.next()?.eq_ignore_ascii_case("USB") {
        return None;
    }
    let hardware = parts.next()?.to_ascii_uppercase();
    let code = hardware.strip_prefix("VID_1B1C&PID_")?;
    if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_hexdigit()) || parts.next()?.is_empty() || parts.next().is_some() {
        return None;
    }
    let product = u16::from_str_radix(code, 16).ok()?;
    (matches!(product, AXI | AX1500I | AX1600I) || asetek(product)).then_some(product)
}

fn asetek(pid: u16) -> bool {
    matches!(pid, 0x0c02 | 0x0c03 | 0x0c07..=0x0c0a | 0x0c12 | 0x0c13 | 0x0c15)
}

fn strings(input: &[u16]) -> Vec<String> {
    input.split(|c| *c == 0).filter(|s| !s.is_empty()).filter_map(|s| String::from_utf16(s).ok()).collect()
}

fn listing(mut size: impl FnMut(&mut u32) -> CONFIGRET, mut fill: impl FnMut(&mut [u16]) -> CONFIGRET) -> DeviceResult<Vec<String>> {
    for _ in 0..3 {
        let mut len = 0;
        if size(&mut len) != CR_SUCCESS || !(1..=1_048_576).contains(&len) {
            break;
        }
        let mut buf = vec![0; len as usize];
        match fill(&mut buf) {
            CR_SUCCESS => return Ok(strings(&buf)),
            CR_BUFFER_SMALL => continue,
            _ => break,
        }
    }
    Err(DeviceError::lost("Windows could not list USB devices."))
}

fn classes(wide: &[u16], pid: u16) -> Vec<GUID> {
    if wide.last() != Some(&0) {
        return vec![];
    }
    let instance = PCWSTR(wide.as_ptr());
    if matches!(pid, AXI | AX1500I) {
        return vec![COM];
    }
    let mut node = 0;
    let mut key = HKEY::default();
    let mut service = [0u16; 64];
    let mut len = size_of_val(&service) as u32;
    // SAFETY: instance is the live, nul-terminated device ID owned by enumerate.
    // All output variables are writable for their supplied byte capacities.
    unsafe {
        if CM_Locate_DevNodeW(&mut node, instance, CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS
            || CM_Get_DevNode_Registry_PropertyW(node, CM_DRP_SERVICE, None, Some(service.as_mut_ptr().cast()), &mut len, 0) != CR_SUCCESS
            || !strings(&service).first().is_some_and(|s| s.eq_ignore_ascii_case("winusb"))
            || CM_Open_DevNode_Key(node, KEY_READ.0, 0, RegDisposition_OpenExisting, &mut key, CM_REGISTRY_HARDWARE) != CR_SUCCESS
        {
            return vec![];
        }
    }
    let mut result = Vec::new();
    for name in [w!("DeviceInterfaceGUIDs"), w!("DeviceInterfaceGUID")] {
        let mut data = [0u16; 1024];
        let mut bytes = size_of_val(&data) as u32;
        // SAFETY: read-only key remains open. The fixed UTF-16 buffer is at least bytes long.
        let status = unsafe {
            RegGetValueW(key, None, name, RRF_RT_REG_MULTI_SZ | RRF_RT_REG_SZ, None, Some(data.as_mut_ptr().cast()), Some(&mut bytes))
        };
        if status.is_ok() {
            result.extend(strings(&data).iter().filter_map(|s| GUID::try_from(s.trim_matches(['{', '}'])).ok()));
        }
    }
    // SAFETY: successful CM_Open_DevNode_Key transfers this handle, closed once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

pub struct WindowsUsb;

impl UsbSystem for WindowsUsb {
    fn enumerate(&self) -> DeviceResult<Vec<UsbInfo>> {
        let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
        // SAFETY: filter is static. listing supplies writable sizes and bounded output slices.
        let instances =
            unsafe { listing(|n| CM_Get_Device_ID_List_SizeW(n, w!("USB"), flags), |buf| CM_Get_Device_ID_ListW(w!("USB"), buf, flags))? };
        let mut result = Vec::new();
        for instance in instances {
            let Some(product_id) = product(&instance) else { continue };
            let wide: Vec<u16> = instance.encode_utf16().chain([0]).collect();
            let id = PCWSTR(wide.as_ptr());
            let mut paths = Vec::new();
            for class in classes(&wide, product_id) {
                // SAFETY: class, id and its backing storage outlive both calls. Windows
                // only returns present interfaces owned by this specific instance.
                let list = unsafe {
                    listing(
                        |n| CM_Get_Device_Interface_List_SizeW(n, &class, id, CM_GET_DEVICE_INTERFACE_LIST_PRESENT),
                        |buf| CM_Get_Device_Interface_ListW(&class, id, buf, CM_GET_DEVICE_INTERFACE_LIST_PRESENT),
                    )
                };
                paths.extend(list.unwrap_or_default());
            }
            paths.sort();
            paths.dedup();
            if let [path] = paths.as_slice() {
                let hash = instance
                    .bytes()
                    .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(0x0100_0000_01b3));
                result.push(UsbInfo { path: path.clone(), product_id, place: format!("{product_id:04X}@{hash:016x}") });
            }
        }
        result.sort_by(|a, b| a.place.cmp(&b.place));
        Ok(result)
    }

    fn open(&self, device: &UsbInfo, limit: &Limit) -> DeviceResult<Box<dyn UsbConnection>> {
        limit.check()?;
        if !self.enumerate()?.contains(device) {
            return Err(DeviceError::lost("The USB device changed."));
        }
        limit.check()?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            .open(&device.path)
            .map_err(|_| DeviceError::lost("Cannot open the USB device. Check whether another app is using it."))?;
        limit.check()?;
        let handle = HANDLE(file.as_raw_handle());
        let closed = AtomicBool::new(false);
        let interface = if matches!(device.product_id, AXI | AX1500I) {
            configure_serial(handle)?;
            None
        } else {
            let usb = Interface::open(handle, device.product_id)?;
            // AX1600i opens, flushes and reopens the USBXpress bridge on attachment.
            let sequence: &[u16] = if device.product_id == AX1600I { &[2, 1, 2] } else { &[2] };
            for &value in sequence {
                let count = transfer(&file, Operation::Usb(&usb, Command::Bridge(value)), limit, &closed)?;
                if count != 0 {
                    return Err(DeviceError::bad_reply("Unexpected USB control response."));
                }
            }
            Some(usb)
        };
        Ok(Box::new(Port { interface, file, closed, turn: Mutex::default() }))
    }
}

fn configure_serial(handle: HANDLE) -> DeviceResult<()> {
    let mut dcb = DCB { DCBlength: size_of::<DCB>() as u32, ..Default::default() };
    let timeouts =
        COMMTIMEOUTS { ReadIntervalTimeout: 40, ReadTotalTimeoutConstant: 250, WriteTotalTimeoutConstant: 250, ..Default::default() };
    // SAFETY: the serial file is open exclusively. DCB and timeouts are SDK structs
    // borrowed only for each call. These settings apply to the open port.
    unsafe {
        GetCommState(handle, &mut dcb).map_err(failure)?;
        BuildCommDCBW(w!("baud=115200 parity=n data=8 stop=1 xon=off octs=off odsr=off dtr=off rts=off"), &mut dcb).map_err(failure)?;
        SetCommState(handle, &dcb).map_err(failure)?;
        SetCommTimeouts(handle, &timeouts).map_err(failure)
    }
}

pub(crate) struct Interface {
    handle: WINUSB_INTERFACE_HANDLE,
    out: u8,
    pid: u16,
}
// SAFETY: WinUSB interface handles have no thread affinity. The port's turn lock
// serializes all transfers and Drop runs only after the last borrow ends.
unsafe impl Send for Interface {}
// SAFETY: shared access cannot free the handle, and close only cancels file I/O.
unsafe impl Sync for Interface {}

pub(crate) enum Command<'a> {
    Bridge(u16),
    Write(&'a [u8]),
    Read(&'a mut [u8]),
}

impl Interface {
    fn open(file: HANDLE, pid: u16) -> DeviceResult<Self> {
        let mut handle = WINUSB_INTERFACE_HANDLE::default();
        // SAFETY: live overlapped file, writable SDK handle slot. The owner below
        // frees a successful initialization even when descriptor validation fails.
        unsafe { WinUsb_Initialize(file, &mut handle) }.map_err(failure)?;
        let interface = Self { handle, out: if pid < 0x0c12 || pid == AX1600I { 2 } else { 1 }, pid };
        let mut descriptor = [0u8; 18];
        let mut count = 0;
        let mut settings = USB_INTERFACE_DESCRIPTOR::default();
        // SAFETY: the initialized interface and all destination buffers live for both calls.
        unsafe {
            WinUsb_GetDescriptor(handle, 1, 0, 0, Some(&mut descriptor), &mut count).map_err(failure)?;
            WinUsb_QueryInterfaceSettings(handle, 0, &mut settings).map_err(failure)?;
        }
        if count != 18
            || descriptor[..2] != [18, 1]
            || descriptor[8..10] != [0x1c, 0x1b]
            || descriptor[10..12] != pid.to_le_bytes()
            || settings.bInterfaceNumber != 0
            || settings.bAlternateSetting != 0
        {
            return Err(DeviceError::bad_reply("Unexpected USB device descriptor."));
        }
        let mut ports = Vec::new();
        for i in 0..settings.bNumEndpoints {
            let mut pipe = WINUSB_PIPE_INFORMATION::default();
            // SAFETY: i is in the reported endpoint range, output is one SDK struct.
            unsafe { WinUsb_QueryPipe(handle, 0, i, &mut pipe) }.map_err(failure)?;
            if pipe.PipeType == UsbdPipeTypeBulk {
                ports.push(pipe.PipeId);
            }
        }
        if !ports.contains(&interface.out) || !ports.contains(&(interface.out | 0x80)) {
            return Err(DeviceError::bad_reply("The expected USB endpoints are missing."));
        }
        Ok(interface)
    }

    /// # Safety
    /// The native transfer guard owns the buffers, file, event and stationary
    /// OVERLAPPED until the operation completes or cancellation has drained it.
    pub(super) unsafe fn submit(&self, command: &mut Command<'_>, ov: *const OVERLAPPED) -> windows::core::Result<()> {
        // SAFETY: caller upholds the transfer guard contract above. CTS has no payload.
        unsafe {
            match command {
                Command::Bridge(value) => WinUsb_ControlTransfer(
                    self.handle,
                    WINUSB_SETUP_PACKET { RequestType: 0x40, Request: 2, Value: *value, Index: 0, Length: 0 },
                    None,
                    None,
                    Some(ov),
                ),
                Command::Write(buf) => WinUsb_WritePipe(self.handle, self.out, buf, None, Some(ov)),
                Command::Read(buf) => WinUsb_ReadPipe(self.handle, self.out | 0x80, Some(buf), None, Some(ov)),
            }
        }
    }
}
impl Drop for Interface {
    fn drop(&mut self) {
        // SAFETY: sole owner, no pending borrows. The underlying file is dropped later.
        unsafe {
            let _ = WinUsb_Free(self.handle);
        }
    }
}

// Drop order matters. WinUSB must be released before closing the file.
struct Port {
    interface: Option<Interface>,
    file: File,
    closed: AtomicBool,
    turn: Mutex<Session>,
}

// OpenLinkHub psudongle.setupDevice. This fixed bridge command has no PMBus register or data.
const AXI_SETUP: [u8; 16] = [0x54, 0x56, 0x56, 0x59, 0x55, 0x65, 0x69, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0];

#[derive(Default)]
struct Session {
    serial_started: bool,
}

impl Session {
    // Consume the one setup attempt under the transfer lock, even if the I/O fails.
    fn begin_serial(&mut self, request: &[u8]) -> bool {
        if self.serial_started {
            return permitted_serial(request);
        }
        self.serial_started = request == AXI_SETUP;
        self.serial_started
    }
}

fn permitted(pid: u16, request: &[u8]) -> bool {
    match pid {
        // charlescao460/psu-usb-to-pmbus, doc/psu/Corsair_AX1600i.md (MIT).
        AX1600I => {
            request == AXI_SETUP
                || permitted_serial(request)
                || matches!(
                    request,
                    [0x54, 0x59, 0x56, 0]
                        | [0x54, 0x5a, 0x56, 0x5a, 0x55, 0x69, 0x55, 0x56, 0x55, 0x6a, 0x55, 0x59, 0x55, 0x96, 0x95, 0]
                        | [0x54, 0x5a, 0x56, 0x5a, 0x55, 0x69, 0x55, 0x56, 0x55, 0x6a, 0x55, 0x59, 0x55, 0x6a, 0x96, 0]
                )
        }
        0x0c02 | 0x0c03 | 0x0c07..=0x0c0a => match request {
            [0x20, padding @ ..] if pid < 0x0c08 => padding == [0; 31],
            [0x20] | [0x13, 0x32..=0x42] => true,
            [0x11, 0, data @ ..] => permitted_curve(data, 6),
            _ => false,
        },
        0x0c12 | 0x0c13 | 0x0c15 => {
            let fans = if pid == 0x0c12 { 3 } else { 2 };
            match request {
                [0xaa | 0xa9 | 0x31 | 0x33] | [0x32, 0..=2] => true,
                [0x41, fan] => *fan < fans,
                [0x40, fan, data @ ..] => *fan < fans && permitted_curve(data, 7),
                _ => false,
            }
        }
        _ => false,
    }
}

// These coolers run the curve on their own. Require full speed by 60 °C even if the host disappears.
// The two tables have equal length. Only the full-speed padding may repeat a temperature.
fn permitted_curve(data: &[u8], count: usize) -> bool {
    let Some((temperatures, duties)) = data.split_at_checked(count) else { return false };
    duties.len() == count
        && duties.last() == Some(&100)
        && duties.is_sorted()
        && temperatures.last().is_some_and(|&last| last <= 60)
        && temperatures.array_windows().zip(duties).all(|([left, right], &duty)| left < right || (*left, *right, duty) == (60, 60, 100))
}

// Encoded LINK bridge queries from OpenLinkHub src/devices/psudongle/psudongle.go (GPL-3.0-or-later).
// Restrict both the requested register and its length before anything reaches a COM port.
fn permitted_serial(request: &[u8]) -> bool {
    match request {
        [0x54, 0x95, 0x55, 0x6a, 0x55, 0x59 | 0x6a, 0x55, 0] => true,
        [0x54, 0x5a, 0x56, 0x5a, 0x55, 0x69, 0x55, 0x56, 0x55, 0x6a, 0x55, len, 0x55, lo, hi, 0] => {
            matches!((*len, *lo, *hi), (0x6a, 0x99, 0x96) | (0x59, 0x95 | 0xa6 | 0xa9, 0x95) | (0x59, 0x55, 0x96) | (0x59, 0xa9, 0xa9))
        }
        _ => false,
    }
}

impl Port {
    fn take_turn(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Session>> {
        loop {
            check(&self.closed, limit)?;
            match self.turn.try_lock() {
                Ok(lock) => return Ok(lock),
                Err(TryLockError::WouldBlock) => std::thread::sleep(limit.remaining().min(Duration::from_millis(1))),
                Err(TryLockError::Poisoned(_)) => return Err(DeviceError::lost("The USB connection was interrupted.")),
            }
        }
    }
}

fn drain(limit: &Limit, mut read: impl FnMut(&Limit) -> DeviceResult<usize>) -> DeviceResult<()> {
    for _ in 0..16 {
        limit.check()?;
        match read(&limit.at_most(Duration::from_millis(5))) {
            Ok(_) => {}
            // Only the short read timing out means quiet. The caller's deadline and stop still apply.
            Err(error) if error.fault == Fault::Timeout => return limit.check(),
            Err(error) => return Err(error),
        }
    }
    Err(DeviceError::timeout("USB input queue stayed busy."))
}

impl UsbConnection for Port {
    fn discard_input(&self, limit: &Limit) -> DeviceResult<()> {
        let _turn = self.take_turn(limit)?;
        let Some(usb) = self.interface.as_ref().filter(|usb| asetek(usb.pid)) else {
            return Err(DeviceError::not_allowed("Only Asetek cooler replies can be discarded."));
        };
        let mut reply = [0; 64];
        drain(limit, |short| transfer(&self.file, Operation::Usb(usb, Command::Read(&mut reply)), short, &self.closed))
    }

    fn exchange(&self, request: &[u8], reply: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        let mut session = self.take_turn(limit)?;
        if request.is_empty() || request.len() > 32 || reply.is_empty() || reply.len() > 256 {
            return Err(DeviceError::not_allowed("Invalid USB request size."));
        }
        let (write, read) = if let Some(usb) = &self.interface {
            if !permitted(usb.pid, request) {
                return Err(DeviceError::not_allowed("This USB command is not allowed for this device."));
            }
            (Operation::Usb(usb, Command::Write(request)), Operation::Usb(usb, Command::Read(reply)))
        } else {
            if !session.begin_serial(request) {
                return Err(DeviceError::not_allowed("Only AXi bridge setup followed by status queries is allowed."));
            }
            (Operation::Write(request), Operation::Read(reply))
        };
        if transfer(&self.file, write, limit, &self.closed)? != request.len() {
            return Err(DeviceError::lost("Incomplete USB request."));
        }
        transfer(&self.file, read, limit, &self.closed)
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            super::cancel_all(&self.file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_asetek_queues_are_drained_and_only_until_quiet() {
        assert!(asetek(0x0c02) && asetek(0x0c0a) && asetek(0x0c12));
        assert!(!asetek(AXI) && !asetek(AX1500I) && !asetek(AX1600I) && !asetek(0x0c14));
        let limit = Limit::time_only(Duration::from_secs(2));
        let mut replies = [Ok(32), Ok(7), Err(DeviceError::timeout("quiet"))].into_iter();
        drain(&limit, |short| {
            assert!(short.remaining() <= Duration::from_millis(5));
            replies.next().unwrap()
        })
        .unwrap();
        assert!(replies.next().is_none());
        assert!(drain(&limit, |_| Err(DeviceError::lost("removed"))).unwrap_err().is_lost());
        let mut reads = 0;
        assert_eq!(
            drain(&limit, |_| {
                reads += 1;
                Ok(32)
            })
            .unwrap_err()
            .fault,
            Fault::Timeout
        );
        assert_eq!(reads, 16);
        let stop = nocue_core::limit::Stop::new();
        let stopped = Limit::new(Duration::from_secs(1), &stop);
        let error = drain(&stopped, |_| {
            stop.request();
            Err(DeviceError::timeout("quiet"))
        })
        .unwrap_err();
        assert_eq!(error.fault, Fault::Stopped);
        assert_eq!(drain(&Limit::time_only(Duration::ZERO), |_| panic!("expired")).unwrap_err().fault, Fault::Timeout);
    }
    #[test]
    fn serial_setup_is_exact_and_only_allowed_before_the_first_query() {
        let setup = [0x54, 0x56, 0x56, 0x59, 0x55, 0x65, 0x69, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0];
        let product = [0x54, 0x5a, 0x56, 0x5a, 0x55, 0x69, 0x55, 0x56, 0x55, 0x6a, 0x55, 0x6a, 0x55, 0x99, 0x96, 0];
        let mut session = Session::default();
        assert!(!session.begin_serial(&product));
        for i in 0..setup.len() {
            assert!(!session.begin_serial(&setup[..i]));
            for byte in 0..=u8::MAX {
                if byte != setup[i] {
                    let mut changed = setup;
                    changed[i] = byte;
                    assert!(!session.begin_serial(&changed));
                }
            }
        }
        let mut extra = setup.to_vec();
        extra.push(0);
        assert!(!session.begin_serial(&extra));
        assert!(session.begin_serial(&setup));
        assert!(!session.begin_serial(&setup));
        assert!(session.begin_serial(&product));
        assert!(!session.begin_serial(&setup));
        assert!(!session.begin_serial(&[0x54, 0x59, 0x56, 0]));
        assert!(permitted(AX1600I, &setup));
        for pid in [0x0c02, 0x0c03, 0x0c07, 0x0c08, 0x0c09, 0x0c0a, 0x0c12, 0x0c13, 0x0c15] {
            assert!(!permitted(pid, &setup));
        }
    }
    #[test]
    fn serial_bridge_limits_reads_by_register_and_length() {
        let trigger = [0x54, 0x59, 0x56, 0];
        assert!(permitted(AX1600I, &trigger));
        assert!(!permitted_serial(&trigger));
        assert!(!permitted(0x0c02, &trigger));
        let mut query = [0x54, 0x5a, 0x56, 0x5a, 0x55, 0x69, 0x55, 0x56, 0x55, 0x6a, 0x55, 0x6a, 0x55, 0x99, 0x96, 0];
        assert!(permitted_serial(&query));
        assert!(permitted_serial(&[0x54, 0x95, 0x55, 0x6a, 0x55, 0x6a, 0x55, 0]));
        query[11] = 0x59;
        assert!(!permitted_serial(&query));
        query[13..15].copy_from_slice(&[0xa9, 0xa9]);
        assert!(permitted_serial(&query));
        query[1] = 0x56;
        assert!(!permitted_serial(&query));
        assert!(!permitted_serial(&query[..15]));
    }
    #[test]
    fn no_other_device_or_composite_interface_qualifies() {
        assert_eq!(product(r"USB\VID_1B1C&PID_0C12\xyz"), Some(0x0c12));
        assert_eq!(product(r"usb\vid_1b1c&pid_1c00\xyz"), Some(AXI));
        assert_eq!(product(r"USB\VID_1B1C&PID_1C02\xyz"), Some(AX1500I));
        for id in [
            r"USB\VID_0000&PID_1C00\xyz",
            r"USB\VID_0000&PID_1C02\xyz",
            r"USB\VID_1B1C&PID_1C02&MI_00\xyz",
            r"USB\VID_1B1C&PID_1C01\xyz",
            r"USB\VID_1B1C&PID_0C12&MI_00\xyz",
            r"USB\VID_1B1C&PID_0C12F\x",
            r"USB\VID_1B1C&PID_+C08\x",
            r"USB\VID_1B1C&PID_0C14\x",
            r"HID\VID_1B1C&PID_0C12\x",
            r"USB\VID_0000&PID_0C12\x",
        ] {
            assert_eq!(product(id), None);
        }
    }
    #[test]
    fn only_exact_queries_and_bounded_pump_settings_pass_the_short_command_filter() {
        let mut padded = [0; 32];
        padded[0] = 0x20;
        for pid in [0x0c02, 0x0c03, 0x0c07, 0x0c08, 0x0c09, 0x0c0a, 0x0c12, 0x0c13, 0x0c15] {
            let pro = pid >= 0x0c12;
            assert_eq!(permitted(pid, &padded), pid < 0x0c08);
            assert!(!permitted(pid, &padded[..31]));
            for command in 0..=255 {
                let read = if pro { matches!(command, 0xaa | 0xa9 | 0x31 | 0x33) } else { pid >= 0x0c08 && command == 0x20 };
                assert_eq!(permitted(pid, &[command]), read);
                for value in 0..=255 {
                    let allowed = if pro {
                        command == 0x32 && value <= 2 || command == 0x41 && (value <= 1 || pid == 0x0c12 && value == 2)
                    } else {
                        command == 0x13 && (0x32..=0x42).contains(&value)
                    };
                    assert_eq!(permitted(pid, &[command, value]), allowed, "{pid:04X} {command:02X} {value:02X}");
                }
            }
            for packet in [[0x42, 0, 50], [0x12, 0, 80], [0x13, 0x42, 0], [0x32, 2, 0], [0x21, 0, 0]] {
                assert!(!permitted(pid, &packet));
            }
        }
        padded[31] = 1;
        assert!(!permitted(0x0c02, &padded));
    }

    #[test]
    fn self_driving_profiles_are_model_and_channel_specific() {
        let mut legacy = [0x11, 0, 20, 30, 40, 50, 60, 60, 40, 40, 70, 100, 100, 100];
        let mut pro = [0x40, 0, 10, 20, 30, 35, 40, 45, 50, 25, 30, 40, 60, 70, 90, 100];
        for pid in [0x0c02, 0x0c03, 0x0c07, 0x0c08, 0x0c09, 0x0c0a] {
            assert!(permitted(pid, &legacy));
            assert!(!permitted(pid, &pro));
        }
        legacy[1] = 1;
        assert!(!permitted(0x0c08, &legacy));
        legacy[1] = 0;
        for pid in [0x0c12, 0x0c13, 0x0c15] {
            assert!(!permitted(pid, &legacy));
            for fan in 0..=255 {
                pro[1] = fan;
                assert_eq!(permitted(pid, &pro), fan <= 1 || pid == 0x0c12 && fan == 2);
            }
        }
        pro[1] = 0;
        for pid in [0x0c04, 0x0c14, 0x0c2d, AXI, AX1500I, AX1600I] {
            for request in [&legacy[..], &pro[..], &[0x13, 0x42], &[0x32, 2]] {
                assert!(!permitted(pid, request));
                assert!(!permitted_serial(request));
            }
        }
    }

    #[test]
    fn malformed_or_unsafe_curves_are_blocked_before_transfer() {
        for (pid, command, points) in [(0x0c09, 0x11, 6), (0x0c12, 0x40, 7)] {
            let mut curve = vec![command, 0];
            curve.extend_from_slice(&[20, 30, 40, 50, 60, 60, 60][..points]);
            curve.extend_from_slice(&[30, 40, 60, 90, 100, 100, 100][..points]);
            assert!(permitted(pid, &curve));
            for n in 0..curve.len() {
                assert!(!permitted(pid, &curve[..n]));
            }
            for (index, bad) in [
                (3, 19),
                (3, 20),
                (5, 60),
                (6, 61),
                (points + 1, 61),
                (points + 3, 25),
                (points + 6, 99),
                (points + 6, 101),
                (curve.len() - 1, 99),
                (curve.len() - 1, 101),
            ] {
                let mut changed = curve.clone();
                changed[index] = bad;
                assert!(!permitted(pid, &changed), "{changed:?}");
            }
            let mut slow = curve.clone();
            for (i, degree) in slow[2..points + 2].iter_mut().enumerate() {
                *degree = 25 + i as u8;
            }
            slow[points + 2..].fill(99);
            assert!(!permitted(pid, &slow));
            curve.push(0);
            assert!(!permitted(pid, &curve));
        }
    }
}
