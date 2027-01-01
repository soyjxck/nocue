// SPDX-License-Identifier: GPL-3.0-or-later
//! Memory lighting and the sensors of the PC.
#![deny(unsafe_code)]

#[cfg(windows)]
mod inventory;
#[cfg(windows)]
mod memory;
#[cfg(windows)]
mod models;
#[cfg(windows)]
mod pawn;
pub mod pwm;
#[cfg(windows)]
mod sensors;

#[cfg(windows)]
pub use memory::MemoryConnector;
#[cfg(windows)]
pub use pawn::memory_driver_installed;
#[cfg(windows)]
pub use sensors::sensor_sources;
