// SPDX-License-Identifier: GPL-3.0-or-later
//! Devices already using a Windows bulk USB or serial driver. Enumeration
//! only lists interfaces. A transfer never installs a driver or changes bindings.
use crate::{device::DeviceResult, limit::Limit};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbInfo {
    pub path: String,
    pub product_id: u16,
    /// Stable opaque identifier for the port. Never include the path in diagnostics.
    pub place: String,
}

pub trait UsbSystem: Send + Sync {
    /// Only Corsair interfaces with an existing compatible driver.
    fn enumerate(&self) -> DeviceResult<Vec<UsbInfo>>;
    fn open(&self, device: &UsbInfo, limit: &Limit) -> DeviceResult<Box<dyn UsbConnection>>;
}

pub trait UsbConnection: Send + Sync {
    /// Discard stale replies on transports with a persistent receive queue.
    fn discard_input(&self, limit: &Limit) -> DeviceResult<()> {
        limit.check()
    }

    /// Send one request on the port's verified endpoint and return the exact number of received bytes.
    fn exchange(&self, request: &[u8], reply: &mut [u8], limit: &Limit) -> DeviceResult<usize>;
    fn close(&self);
}
