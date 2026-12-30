// SPDX-License-Identifier: GPL-3.0-or-later
//! Lighting Nodes fall back to their stored effect after about 20 seconds of silence.
//! Commander Pro fans keep their last duty indefinitely. There is no hardware control mode to restore.
//! A rescue sends 100% to all six ports, then verifies the duty on fans that can report it.
//! A normal stop honours the owner's fan setting (default 100%).
//! Replies have no command echo. Two handles can mistake each other's answers for their own.
//! We share the Windows mutex, discard old input, reject duplicate fan replies, and revoke the
//! old writer before emergency handback. A delayed answer of the same shape is indistinguishable.
//! A probe alone tells us neither its location nor a fan's RPM range. liquidctl documents
//! unspecified behaviour on probe loss. Curve storage and flash wear are also unknown.
//! We never program a curve.
//! All writes are passing commands. We set fixed duties (23) or send direct lighting (38, 32, 33 FF).
//! We never change the stored fan types or effects.
//!
//! Register LightingNodes for standalone lights and commander_pros for cooling. A Commander's lights
//! and settings share its single controlled connection through CoolingDevice::lights.
#![forbid(unsafe_code)]

mod commander;
mod cooling;
mod layout;
mod lights;
mod models;
mod protocol;
mod settings;

pub use commander::{CommanderPro, CommanderPros, commander_pros};
pub use models::LightingNodes;

#[cfg(test)]
mod tests;
