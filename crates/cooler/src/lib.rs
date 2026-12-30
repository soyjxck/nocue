// SPDX-License-Identifier: GPL-3.0-or-later
//! Treat a silent host as leaving speeds frozen. Always hand back to onboard curves explicitly.
//! A second handle can ask for and set the mode independently, without disturbing file handles.
#![forbid(unsafe_code)]

#[cfg(test)]
mod controllers;
mod data;
mod device;
mod model;
mod ports;

pub use model::{CommanderCore, CommanderCores, commander_cores};

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "fake"))]
#[allow(clippy::new_without_default, reason = "only for tests")]
#[path = "tests/fake.rs"]
pub mod fake;
