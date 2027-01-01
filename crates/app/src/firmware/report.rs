// SPDX-License-Identifier: GPL-3.0-or-later
//! Project only reviewed fields. The pause record, service errors and device names may contain private identifiers.
use nocue_core::{
    firmware::{FirmwareTarget, model},
    state::{CoolingStatus, SystemState},
};
use serde_json::{Value, json};

use super::readiness::{Recheck, Verification, candidates};

fn summary(device: &FirmwareTarget) -> Value {
    json!({
        "pid": format!("{:04X}", device.pid),
        "handoffModel": model(device.pid),
        "observedVersion": device.version,
        "updateAvailable": null,
    })
}

/// Same base fields as nocuectl firmware. A selection narrows the list, never the active reservation.
pub(super) fn project(state: &SystemState, id: Option<&str>, last: Option<&Verification>, launch_failed: bool) -> Value {
    let paused = state.firmware.paused.as_ref();
    let blocked = state.cooling == CoolingStatus::Blocked;
    let problem = state.firmware.problem.is_some();
    let checked = last.filter(|last| paused.is_none() && id.is_none_or(|id| last.before.id == id));
    let verification = checked.map(|last| {
        let (recheck, observed) = match last.recheck(Some(state)) {
            Recheck::Waiting => ("waiting", None),
            Recheck::DifferentDevice => ("different-device", None),
            Recheck::DifferentVersion(version) => ("different-version", Some(version)),
            Recheck::Matched => ("matched", Some(last.readback.as_str())),
        };
        json!({
            "before": summary(&last.before),
            "readbackVersion": last.readback,
            "enteredVersion": last.expected,
            "recheck": recheck,
            "recheckVersion": observed,
        })
    });
    let attention =
        problem || paused.is_some() || checked.is_some_and(|last| last.unexpected() || last.recheck(Some(state)) != Recheck::Matched);
    let mut available = Vec::new();
    if !attention && !blocked {
        available.extend(candidates(state, last).filter(|t| id.is_none_or(|id| id == t.id)).map(summary));
    }
    json!({
        "candidates": available,
        "paused": paused.is_some(),
        "beforePause": paused.filter(|t| t.valid()).map(summary),
        "blocked": blocked,
        "needsAttention": attention,
        "canReviewRemoval": !blocked && state.firmware.can_clear && paused.is_some_and(FirmwareTarget::valid),
        "serviceProblem": problem,
        "browserLaunchFailed": paused.is_some() && launch_failed,
        "verification": verification,
    })
}
