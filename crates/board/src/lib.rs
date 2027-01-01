// SPDX-License-Identifier: GPL-3.0-or-later
//! Memory lighting and the sensors of the PC.
#![deny(unsafe_code)]

mod inventory;
mod memory;
mod models;
mod pawn;
pub mod pwm;
mod sensors;

pub use memory::MemoryConnector;
pub use pawn::memory_driver_installed;
pub use sensors::sensor_sources;
