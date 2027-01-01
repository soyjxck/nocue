// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{device::DeviceResult, limit::Limit};

/// Report lengths include the leading report id byte, as Windows counts them. All lengths are 0 for a device that could not be examined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidInfo {
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    /// The number after "&mi_" in the path.
    pub interface: Option<u8>,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: usize,
    pub output_len: usize,
    pub feature_len: usize,
    pub serial: Option<String>,
}

impl HidInfo {
    /// For the id of a device that says no serial number: its model and where it is plugged in, without telling anybody where that is. The same
    /// after every start, and for every version of noCUE.
    pub fn place(&self) -> String {
        // FNV-1a. Windows does not care about upper and lower case in a path.
        let step = |hash: u64, byte: u8| (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(0x0100_0000_01b3);
        format!("{:04X}@{:016x}", self.product_id, self.path.bytes().fold(0xcbf2_9ce4_8422_2325, step))
    }
}

/// An open HID device. Every call ends within its limit. After `close`, calls fail with `ConnectionLost`.
pub trait HidConnection: Send + Sync {
    /// USB bcdDevice if the HID device descriptor supplies one.
    fn usb_version(&self) -> Option<u16> {
        None
    }

    fn info(&self) -> &HidInfo;
    /// Active button usages on the Consumer page (0x0C) of this complete input report.
    /// An empty list is a release. None means the descriptor or report cannot be used.
    fn consumer_usages(&self, _report: &[u8]) -> Option<Vec<u16>> {
        None
    }

    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()>;

    /// The number of bytes read, including the report id.
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize>;
    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()>;
    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()>;

    /// Throws away input that arrived before now.
    fn discard_input(&self) -> DeviceResult<()>;
    fn close(&self);
}

pub trait HidSystem: Send + Sync {
    fn enumerate(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>>;
    /// Refresh descriptors when a firmware transition may have reused a Windows path.
    fn enumerate_fresh(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
        self.enumerate(vendor_id)
    }
    fn open(&self, device: &HidInfo) -> DeviceResult<Box<dyn HidConnection>>;
    /// Match the descriptor of the handle that will actually receive the request.
    fn open_verified(&self, device: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        let connection = self.open(device)?;
        if device.serial.is_none() || connection.info() != device {
            connection.close();
            return Err(crate::device::DeviceError::lost("The USB device changed. Check the connection and try again."));
        }
        Ok(connection)
    }
}
