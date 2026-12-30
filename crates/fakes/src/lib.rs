// SPDX-License-Identifier: GPL-3.0-or-later
//! Simulated HID devices for driver tests. No real operating system or device access.
#![forbid(unsafe_code)]
mod bragi;
mod legacy;
mod world;
pub use bragi::{Bragi, Format, RgbLength, Target};
pub use legacy::{LightingNode, Platinum};
pub use world::{Fault, Firmware, Plug, World, info};
#[cfg(test)]
mod tests;
