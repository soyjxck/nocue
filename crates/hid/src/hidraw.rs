// SPDX-License-Identifier: GPL-3.0-or-later
//! Passive hidraw for Commander Core diagnostics. No feature requests or
//! writable descriptors. Linux omits the leading zero for unnumbered input.
use nocue_core::{
    device::{DeviceError, DeviceResult},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};
use nocue_known::CORSAIR;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub struct LinuxHid;
fn lost() -> DeviceError {
    DeviceError::lost("Corsair HID endpoint disconnected or changed.")
}
fn denied() -> DeviceError {
    DeviceError::not_allowed("Linux HID diagnostics allow passive input only.")
}

// Accept only a single vendor application with unnumbered byte reports.
// Reject unfamiliar global stacks, long items, report IDs and ambiguous descriptors.
fn lengths(mut bytes: &[u8]) -> Option<[usize; 3]> {
    let (mut size, mut count, mut page, mut usage, mut depth, mut application) = (0, 0, 0, 0, 0u32, false);
    let mut sizes = [0usize; 3];
    while let Some((&tag, tail)) = bytes.split_first() {
        let len = [0, 1, 2, 4][usize::from(tag & 3)];
        let (data, rest) = tail.split_at_checked(len)?;
        bytes = rest;
        let mut word = [0; 4];
        word[..len].copy_from_slice(data);
        let v = u32::from_le_bytes(word);
        match tag & 0xfc {
            0x04 => page = v,
            0x08 => usage = v,
            0x74 => size = v,
            0x94 => count = v,
            0xa0 => {
                if depth == 0 {
                    if application || (page, usage, v) != (0xff42, 1, 1) {
                        return None;
                    }
                    application = true;
                }
                depth += 1
            }
            0xc0 => depth = depth.checked_sub(1)?,
            0x80 | 0x90 | 0xb0 if depth > 0 && size == 8 && count > 0 && count <= 512 => {
                let slot = match tag & 0xfc {
                    0x80 => 0,
                    0x90 => 1,
                    _ => 2,
                };
                sizes[slot] += count as usize;
            }
            0x14 | 0x24 | 0x34 | 0x44 | 0x54 | 0x64 | 0x18 | 0x28 => {}
            _ => return None,
        }
    }
    (application && depth == 0).then_some(sizes.map(|n| if n == 0 { 0 } else { n + 1 }))
}
fn inventory(root: &Path) -> DeviceResult<Vec<HidInfo>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root).map_err(|_| lost())?.flatten() {
        let Some(pid) = super::hwmon::usb_product(&entry.file_name().to_string_lossy()) else { continue };
        let expected = match pid {
            0x0c32 => 65,
            0x0c1c => 97,
            0x0c2a => 385,
            0x0c3f => 513,
            _ => continue,
        };
        let Ok(hid) = entry.path().canonicalize() else { continue };
        let Some(usb) = hid.parent() else { continue };
        if !fs::read_to_string(usb.join("bInterfaceNumber")).is_ok_and(|v| v.trim() == "00") {
            continue;
        }
        let Ok(descriptor) = fs::read(hid.join("report_descriptor")) else { continue };
        let Some([input_len, output_len, feature_len]) = lengths(&descriptor) else { continue };
        if (input_len, output_len) != (expected, expected) {
            continue;
        }
        let Ok(nodes) = fs::read_dir(hid.join("hidraw")) else { continue };
        for node in nodes.flatten() {
            let name = node.file_name();
            let Some(n) = name.to_str().and_then(|s| s.strip_prefix("hidraw")).and_then(|n| n.parse::<u32>().ok()) else { continue };
            found.push(HidInfo {
                path: format!("/dev/hidraw{n}"),
                vendor_id: CORSAIR,
                product_id: pid,
                interface: Some(0),
                usage_page: 0xff42,
                usage: 1,
                input_len,
                output_len,
                feature_len,
                serial: None,
            });
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}
impl HidSystem for LinuxHid {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        if vendor != CORSAIR {
            return Ok(vec![]);
        }
        inventory(Path::new("/sys/bus/hid/devices"))
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        let present = || self.enumerate(CORSAIR)?.contains(info).then_some(()).ok_or_else(lost);
        present()?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
            .open(&info.path)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::PermissionDenied {
                    DeviceError::not_allowed("No read permission for this Corsair hidraw interface.")
                } else {
                    lost()
                }
            })?;
        let meta = file.metadata().map_err(|_| lost())?;
        let node = Path::new(&info.path).file_name().ok_or_else(lost)?;
        let dev = fs::read_to_string(Path::new("/sys/class/hidraw").join(node).join("dev")).map_err(|_| lost())?;
        if !meta.file_type().is_char_device()
            || dev.trim() != format!("{}:{}", rustix::fs::major(meta.rdev()), rustix::fs::minor(meta.rdev()))
        {
            return Err(lost());
        }
        present()?;
        Ok(Box::new(Input { file, info: info.clone(), closed: AtomicBool::new(false) }))
    }
}
struct Input {
    file: File,
    info: HidInfo,
    closed: AtomicBool,
}
impl Input {
    fn check(&self) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) { Err(lost()) } else { Ok(()) }
    }
    fn next(&self, out: &mut [u8]) -> DeviceResult<Option<usize>> {
        self.check()?;
        let n = self.info.input_len;
        if out.len() < n {
            return Err(DeviceError::bad_reply("Short HID input buffer."));
        }
        let mut buf = [0; 513];
        match (&self.file).read(&mut buf) {
            Ok(0) => Err(lost()),
            Ok(len) if len + 1 == n => {
                self.check()?;
                out[0] = 0;
                out[1..n].copy_from_slice(&buf[..len]);
                Ok(Some(n))
            }
            Ok(_) => Err(DeviceError::bad_reply("Unexpected HID input size.")),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Ok(None),
            Err(_) => Err(lost()),
        }
    }
}
impl HidConnection for Input {
    fn info(&self) -> &HidInfo {
        &self.info
    }
    fn close(&self) {
        self.closed.store(true, Ordering::Release)
    }
    fn read(&self, out: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        loop {
            self.check()?;
            limit.check()?;
            if let Some(n) = self.next(out)? {
                return Ok(n);
            }
            std::thread::sleep(Duration::from_millis(3).min(limit.remaining()))
        }
    }
    fn discard_input(&self) -> DeviceResult<()> {
        for _ in 0..128 {
            if self.next(&mut [0; 513])?.is_none() {
                return Ok(());
            }
        }
        Err(DeviceError::timeout("HID input queue stayed busy."))
    }
    fn write(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        self.check()?;
        Err(denied())
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        self.check()?;
        Err(denied())
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        self.check()?;
        Err(denied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::device::Fault;
    use std::os::{fd::OwnedFd, unix::net::UnixDatagram};
    #[test]
    fn passive_reports_are_bounded_and_never_write() {
        let dir = std::env::temp_dir().join(format!("nocue-raw-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let hid = dir.join("0003:1B1C:0C32.0004");
        fs::create_dir_all(hid.join("hidraw/hidraw4")).unwrap();
        let data = [0x06, 0x42, 0xff, 0x09, 1, 0xa1, 1, 0x75, 8, 0x95, 64, 0x81, 2, 0x91, 2, 0xc0];
        assert!(lengths(&data[..15]).is_none());
        assert!(lengths(&[0x85, 1]).is_none());
        fs::write(hid.join("report_descriptor"), data).unwrap();
        fs::write(dir.join("bInterfaceNumber"), "01").unwrap();
        assert!(inventory(&dir).unwrap().is_empty());
        fs::write(dir.join("bInterfaceNumber"), "00").unwrap();
        let info = inventory(&dir).unwrap().remove(0);
        fs::remove_dir_all(dir).unwrap();
        let (s, peer) = UnixDatagram::pair().unwrap();
        s.set_nonblocking(true).unwrap();
        let input = Input { file: File::from(OwnedFd::from(s)), info, closed: AtomicBool::new(false) };
        let mut out = [0; 65];
        let limit = || Limit::time_only(Duration::from_millis(25));
        peer.send(&[8; 64]).unwrap();
        assert_eq!(input.read(&mut out, &limit()).unwrap(), 65);
        assert_eq!(&out[..3], &[0, 8, 8]);
        peer.send(&[1; 20]).unwrap();
        assert_eq!(input.read(&mut out, &limit()).unwrap_err().fault, Fault::BadReply);
        assert_eq!(input.read(&mut out, &limit()).unwrap_err().fault, Fault::Timeout);
        assert_eq!(input.write(&out, &limit()).unwrap_err().fault, Fault::NotAllowed);
        input.close();
        assert_eq!(input.read(&mut out, &limit()).unwrap_err().fault, Fault::ConnectionLost);
    }
}
