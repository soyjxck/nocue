// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;

use crate::{
    config::{CoolingConfig, CoolingProfile, CurvePoint},
    device::{Abilities, CoolingChannel, Duties},
    sensor::SensorSnapshot,
    state::CoolingStatus,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoolingDecision {
    /// A duty for every channel given, always inside the safety limits.
    pub duties: Duties,
    /// The id of the sensor that each channel followed. Nothing for a fixed speed, and nothing at full speed for safety. It is the one that was
    /// really used, whatever the rule says.
    pub follows: BTreeMap<u8, String>,
    pub status: CoolingStatus,
    /// For the user when the status is not Normal, or when a rule had to use another sensor. The same text from pass to pass.
    pub reason: String,
}

/// What one channel of a cooler does by itself from now on, whether a program runs or not.
#[derive(Clone, Debug, PartialEq)]
pub enum OwnRule {
    Fixed(u8),
    /// Duties by the temperature of its own coolant, both rising. Straight lines between the points, flat outside them.
    Curve(Vec<CurvePoint>),
}

/// The active profile for a cooler that follows rules by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnRules {
    /// One for every channel.
    pub rules: BTreeMap<u8, OwnRule>,
    /// What had to be different from what the user has chosen, in words for the user. For example that a curve that goes by the CPU goes by the
    /// coolant here. Empty if nothing had to be.
    pub reason: String,
}

/// The controller that somebody has to decide for.
#[derive(Clone, Copy, Debug)]
pub struct Controlled<'a> {
    pub device_id: &'a str,
    pub channels: &'a [CoolingChannel],
    /// See `CoolingDevice::has_coolant`. Without, `ids::COOLANT` is that of another cooler in this PC, if there is one.
    pub has_coolant: bool,
    /// The device can run its own curve even when noCUE is offline.
    pub self_driving: bool,
}

/// Turns temperatures into duties. No I/O and no clock: time comes from the snapshot. Remembers smoothing and missing readings.
pub trait CoolingController: Send {
    /// For one controller, which always asks the same one of these. Any problem becomes a decision at full speed.
    fn decide(&mut self, config: &CoolingConfig, controlled: Controlled<'_>, sensors: &SensorSnapshot) -> CoolingDecision;

    /// The active profile for a cooler that follows rules by itself, as far as it is able to. They have to be safe for ever, also when noCUE is
    /// gone: never slower than the profile, a pump never below `MIN_PUMP_PERCENT`, and everything at full speed from the critical temperature on.
    /// Only a channel with steps gets one that is enough for the coolant as it is now, and another one when that changes. Asked in every pass,
    /// and the cooler is told whenever the answer is another one, so it must not go to and fro.
    fn rules(
        &mut self,
        _config: &CoolingConfig,
        controlled: Controlled<'_>,
        _sensors: &SensorSnapshot,
        _abilities: &Abilities,
    ) -> OwnRules {
        OwnRules { rules: controlled.channels.iter().map(|channel| (channel.index, OwnRule::Fixed(100))).collect(), reason: String::new() }
    }

    /// Forget history, after a reconnect or waking from sleep.
    fn reset(&mut self);
}

pub trait ProfileCatalog: Send + Sync {
    /// quiet, balanced, performance and max, in that order.
    fn built_in(&self) -> &[CoolingProfile];

    /// The active profile, looking at user profiles first. "balanced" when the id is unknown.
    fn resolve(&self, config: &CoolingConfig) -> CoolingProfile;

    /// Linear between points, flat outside them. The same maths the controller uses, for drawing curves.
    fn evaluate(&self, points: &[CurvePoint], temperature: f64) -> u8;
}
