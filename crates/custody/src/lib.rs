// SPDX-License-Identifier: GPL-3.0-or-later
//! Sees to it that somebody looks after every cooler: noCUE, another program, or the cooler itself.
//!
//! What is special about a family of coolers is its `Model`. Everything else is the same for all of them and lives here: telling them apart,
//! listening whether another program controls one, taking one over, and above all handing it back, whatever has happened.
#![forbid(unsafe_code)]

mod coolers;
mod ledger;
mod voice;

pub use coolers::{Coolers, Model, Safety, Situation};
pub use ledger::Seat;
pub use voice::Voice;

#[cfg(test)]
mod tests;
