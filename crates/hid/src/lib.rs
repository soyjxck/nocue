// SPDX-License-Identifier: GPL-3.0-or-later
//! HID devices as Windows sees them, and the mutex that programs share which talk to Corsair's.
#![deny(unsafe_code)]

mod hid;
#[allow(unsafe_code)]
mod native;

pub use hid::WindowsHid;
pub use native::usb::WindowsUsb;
pub use native::{Guard, SharedMutex};

/// Every program that talks to a Corsair cooler holds this for as long as one question and its answer take. iCUE does as well.
pub const CORSAIR_MUTEX: &str = r"Global\CorsairLinkReadWriteGuardMutex";
