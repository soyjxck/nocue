// SPDX-License-Identifier: GPL-3.0-or-later
//! Curves, cooling safety, lighting effects, settings rules and the iCUE importer.
//!
//! Only logic: apart from the importer, which reads files, nothing here touches the outside world.
#![forbid(unsafe_code)]
// This runs in the service that keeps the processor cool, on data from devices, files and other programs. None of that may be able to end
// the program, so outside the tests everything that can panic is refused.
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

mod blend;
mod catalog;
mod controller;
mod curves;
mod effects;
mod importer;
mod lenient;
mod own;
pub mod public;
mod rules;
#[cfg(test)]
mod tests;

pub use catalog::Catalog;
pub use controller::Controller;
pub use effects::Effects;
pub use importer::Importer;
pub use rules::Rules;
