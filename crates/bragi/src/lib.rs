// SPDX-License-Identifier: GPL-3.0-or-later
//! Bragi reports, transactions, and sharing one physical device between several jobs.
//! Report sizes include the HID report id. Targets behind a receiver share the same wire.
#![forbid(unsafe_code)]
mod address;
mod file;
mod property;
mod shared;
mod wire;

pub use address::Wrapping;
pub use file::{Actuation, ActuationEdit, File, Handle, Port, RapidEdit, RapidTrigger, WirelessKeys, WriteClass};
pub use property::{Property, SoftwareMode};
pub use shared::{Job, SharedDevice};
pub use wire::{Call, Wire};

#[cfg(test)]
mod tests;
