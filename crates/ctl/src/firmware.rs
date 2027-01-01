// SPDX-License-Identifier: GPL-3.0-or-later
//! Report handoff state and historical data. No USB, networking, firmware requests or raw identifiers.
use nocue_core::{
    firmware::{FirmwareTarget, model, record, version},
    state::{CoolingStatus, SystemState},
};
use serde_json::{Value, json};
use std::cmp::Ordering;

fn describe(pid: u16, observed: Option<&str>) -> Value {
    let historical = record(pid).map(|(listed, date)| {
        let comparison = observed.and_then(version).zip(version(listed)).map(|(actual, old)| match actual.cmp(&old) {
            Ordering::Less => "older",
            Ordering::Equal => "equal",
            Ordering::Greater => "newer",
        });
        json!({"version":listed, "releaseDate":date, "observedComparedToRecord":comparison})
    });
    json!({
        "pid":format!("{pid:04X}"), "handoffModel":model(pid), "observedVersion":observed,
        "historicalLvfsRecord":historical, "updateAvailable":null
    })
}

pub fn offline(args: &Value) -> Result<Value, String> {
    const USAGE: &str = "Use firmware PID [version], for example firmware 1BAC 1.6.26.";
    let fields = args.as_object().ok_or(USAGE)?;
    let text = fields.get("pid").and_then(Value::as_str).ok_or(USAGE)?;
    let observed = fields.get("version").map(|v| v.as_str().filter(|s| version(s).is_some()).ok_or(USAGE)).transpose()?;
    if fields.len() != 1 + usize::from(observed.is_some()) || text.len() != 4 || !text.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(USAGE.into());
    }
    let pid = u16::from_str_radix(text, 16).map_err(|_| USAGE)?;
    let mut info = describe(pid, observed);
    // These keyboards need a login. Never add them to the automatic handoff
    // list based on a vendor guide alone. Resume must work without a login.
    if let Some(model) = match pid {
        0x2B0C => Some("GALLEON 100 SD"),
        0x2B31 => Some("CLIPPER PRO MINI 60"),
        _ => None,
    } {
        info["guidance"] = json!({
            "model": model,
            "instructions": "Use Corsair Web Hub on a PC without noCUE or other device tools. Automatic handoff is unavailable.",
            "url": "https://www.corsair.com/web-hub/index.html"
        });
    }
    info["source"] = json!("Offline lookup. The desktop app checks the attached device. Only Corsair confirms available updates.");
    Ok(info)
}

fn summary(target: &FirmwareTarget) -> Value {
    describe(target.pid, Some(&target.version))
}

pub fn status(state: &SystemState) -> Value {
    let fw = &state.firmware;
    let paused = fw.paused.as_ref();
    let blocked = state.cooling == CoolingStatus::Blocked;
    let mut candidates = Vec::new();
    if paused.is_none() && fw.problem.is_none() && !blocked {
        for target in &fw.targets {
            // A stale or ambiguous record must not identify a different device.
            if target.valid()
                && fw.targets.iter().filter(|t| t.pid == target.pid || t.id == target.id).count() == 1
                && state.devices.iter().any(|d| {
                    d.id == target.id
                        && d.connected
                        && d.parent.is_none()
                        && d.problem.is_none()
                        && d.cooling.is_none()
                        && d.firmware.as_ref() == Some(&target.version)
                        && Some(d.name.as_str()) == model(target.pid)
                        && Some(d.kind) == nocue_core::firmware::kind(target.pid)
                })
            {
                candidates.push(summary(target));
            }
        }
    }
    // The service's problem text may include private data. Direct the user to
    // Devices for details. A paused record is always the *pre-check* version.
    json!({
        "candidates":candidates, "paused":paused.is_some(),
        "beforePause":paused.filter(|p| p.valid()).map(summary),
        "blocked":blocked, "needsAttention":fw.problem.is_some() || paused.is_some(),
        "canReviewRemoval":fw.can_clear && paused.is_some_and(FirmwareTarget::valid) && !blocked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::{Backend, Demo};
    use nocue_core::state::DeviceKind;

    #[test]
    fn comparison_is_numeric_and_never_claims_a_current_version() {
        for (v, relation) in [("1.6.9", "older"), ("1.6.26", "equal"), ("1.6.256", "newer")] {
            let out = offline(&json!({"pid":"1bac","version":v})).unwrap();
            assert_eq!(out["historicalLvfsRecord"]["observedComparedToRecord"], relation);
            assert_eq!(out["updateAvailable"], Value::Null);
        }
        assert_eq!(offline(&json!({"pid":"2B0D"})).unwrap()["handoffModel"], "VANGUARD 96");
        assert_eq!(offline(&json!({"pid":"0C32"})).unwrap()["handoffModel"], Value::Null);
        for pid in ["2B0C", "2B31"] {
            let out = offline(&json!({"pid":pid})).unwrap();
            assert!(out["handoffModel"].is_null());
            assert_eq!(out["guidance"]["url"], "https://www.corsair.com/web-hub/index.html");
        }
        for invalid in ["", "+123", "0x01", "2B0G", "1BAC/PRIVATE"] {
            assert!(offline(&json!({"pid":invalid})).is_err());
        }
        assert!(offline(&json!({"pid":"1BAC","version":"1.6.0026"})).is_err());
    }

    #[test]
    fn only_matched_devices_and_no_identity_or_service_strings_are_exposed() {
        let mut state = (*Demo::default().snapshot().unwrap().state).clone();
        let t = FirmwareTarget { id: "keyboard:PRIVATE".into(), pid: 0x2B0E, version: "2.0.1".into() };
        let device = &mut state.devices[0];
        device.id.clone_from(&t.id);
        device.kind = DeviceKind::Keyboard;
        device.name = model(t.pid).unwrap().into();
        device.cooling = None;
        device.firmware = Some(t.version.clone());
        state.firmware.targets.push(t.clone());
        assert_eq!(status(&state)["candidates"][0]["pid"], "2B0E");
        assert!(!status(&state).to_string().contains("PRIVATE"));
        state.firmware.targets.push(t.clone());
        assert_eq!(status(&state)["candidates"], json!([]));
        state.firmware.targets.pop();
        state.devices[0].parent = Some("receiver:PRIVATE".into());
        assert_eq!(status(&state)["candidates"], json!([]));
        state.devices[0].parent = None;
        state.firmware.paused = Some(t);
        state.firmware.problem = Some("PRIVATE".into());
        state.firmware.can_clear = true;
        let paused = status(&state);
        assert!(paused["paused"] == true && paused["canReviewRemoval"] == true);
        assert_eq!(paused["candidates"], json!([]));
        assert_eq!(paused["beforePause"]["observedVersion"], "2.0.1");
        assert!(!paused.to_string().contains("PRIVATE"));
        state.cooling = CoolingStatus::Blocked;
        assert_eq!(status(&state)["canReviewRemoval"], false);
    }
}
