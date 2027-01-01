// SPDX-License-Identifier: GPL-3.0-or-later
//! HID devices as Windows sees them, and the mutex that programs share which talk to Corsair's.
#![deny(unsafe_code)]

#[cfg(windows)]
mod hid;
#[allow(unsafe_code)]
#[cfg(windows)]
mod native;

#[cfg(windows)]
pub use hid::WindowsHid;
#[cfg(windows)]
pub use native::usb::WindowsUsb;
#[cfg(windows)]
pub use native::{Guard, SharedMutex};

/// Every program that talks to a Corsair cooler holds this for as long as one question and its answer take. iCUE does as well.
pub const CORSAIR_MUTEX: &str = r"Global\CorsairLinkReadWriteGuardMutex";

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Guard, SharedMutex};
#[cfg(target_os = "linux")]
mod hwmon;
#[cfg(target_os = "linux")]
pub use hwmon::LinuxDevices;
#[cfg(target_os = "linux")]
mod hidraw;
#[cfg(target_os = "linux")]
pub use hidraw::LinuxHid;
