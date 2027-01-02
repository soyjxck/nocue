// SPDX-License-Identifier: GPL-3.0-or-later
//! The planner takes cable IDs only. A live report never feeds a radio ID into a pairing plan.
pub mod watch;

use nocue_core::{
    pairing::{Mode, model, plan},
    sensor::{SensorInfo, SensorKind},
    state::{CoolingStatus, DeviceKind, DeviceState, SystemState},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn usb_id(text: &str) -> Option<u16> {
    if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(text, 16).ok()
}

pub fn offline(args: &Value) -> Result<Value, String> {
    const USAGE: &str = "Supply one to three four-digit hexadecimal cable PIDs and optionally a mode of receiver or bluetooth.";
    let fields = args.as_object().ok_or(USAGE)?;
    if fields.keys().any(|key| !matches!(key.as_str(), "pids" | "mode")) {
        return Err(USAGE.into());
    }
    let mode = match fields.get("mode") {
        None => Mode::Receiver,
        Some(v) if v == "receiver" => Mode::Receiver,
        Some(v) if v == "bluetooth" => Mode::Bluetooth,
        _ => return Err(USAGE.into()),
    };
    let ids = fields.get("pids").and_then(Value::as_array).filter(|v| (1..=3).contains(&v.len())).ok_or(USAGE)?;
    let pids = ids.iter().map(|v| usb_id(v.as_str()?)).collect::<Option<Vec<_>>>().ok_or(USAGE)?;
    let guide = plan(mode, &pids);
    let devices = pids
        .iter()
        .map(|&pid| {
            let m = model(pid);
            json!({
                "pid":format!("{pid:04X}"), "model":m.map(|m| m.name), "kind":m.map(|m| m.kind),
                "multipoint":m.map(|m| m.multipoint), "bluetooth":m.map(|m| m.bluetooth)
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "source":"offline", "mode":if mode == Mode::Receiver { "receiver" } else { "bluetooth" },
        "devices":devices, "action":guide.action, "steps":guide.steps
    }))
}

fn slot_key(key: &str) -> Option<(u8, &str)> {
    let (number, peer) = key.split_once('.')?;
    let [n @ b'1'..=b'7'] = number.as_bytes() else { return None };
    Some((n - b'0', peer))
}

/// The switch on a known slot means connected. On an unsupported slot it only means paired.
/// Never copy a sensor name, receiver serial, identity text or service error into this view.
fn slot(number: u8, peer: &str, on: bool, evidence: Option<(u16, bool)>) -> Option<Value> {
    Some(if peer == "unknown" && on {
        json!({"slot":number, "type":"unknown", "connected":true, "paired":null, "association":null})
    } else if let Some(ids) = peer.strip_prefix("unsupported.") {
        let (vid, pid) = ids.split_once('.')?;
        if !on {
            return None;
        }
        json!({"slot":number, "type":"unsupported", "connected":null, "paired":true, "association":null,
               "vid":format!("{:04X}",usb_id(vid)?), "pid":format!("{:04X}",usb_id(pid)?)})
    } else {
        let pid = usb_id(peer)?;
        let association =
            evidence.filter(|(product, _)| *product == pid).map(|(_, verified)| if verified { "confirmed" } else { "observed" });
        json!({"slot":number, "type":"known", "connected":on, "paired":true, "association":association, "vid":"1B1C",
               "pid":format!("{pid:04X}"), "model":model(pid).map(|m| m.name)})
    })
}

fn switch(state: &SystemState, sensor: &SensorInfo) -> Option<bool> {
    match (sensor.kind, state.values.get(&sensor.id).copied()) {
        (SensorKind::Switch, Some(0.0)) => Some(false),
        (SensorKind::Switch, Some(1.0)) => Some(true),
        _ => None,
    }
}

fn receiver(state: &SystemState, device: &DeviceState) -> Value {
    let mut paired = None;
    let mut link = None;
    let mut readable = None;
    let mut mismatch = None;
    let mut slots = BTreeMap::new();
    let mut evidence = BTreeMap::new();
    let prefix = format!("{}/", device.id);
    if device.connected && device.problem.is_none() && state.cooling != CoolingStatus::Blocked {
        for sensor in &state.sensors {
            let Some(key) = sensor.id.strip_prefix(&prefix) else { continue };
            let reading = switch(state, sensor);
            // A flag never creates a slot. An invalid or duplicate claim leaves that slot unverified,
            // even when a valid-looking claim comes later in the same snapshot.
            if let Some(flag) = key.strip_prefix("radio.new.") {
                if device.id.starts_with("receiver:")
                    && let Some((n, pid)) = slot_key(flag)
                {
                    evidence.entry(n).and_modify(|claim| *claim = None).or_insert(usb_id(pid).zip(reading));
                }
                continue;
            }
            match key {
                "radio.readable" => readable = Some(readable.is_none() && reading == Some(true)),
                "radio.paired" => {
                    if paired.replace(reading).is_some() {
                        readable = Some(false);
                    }
                }
                "radio.connected" | "linked" => link = reading,
                "radio.mismatch" => mismatch = reading,
                _ => {
                    if let Some((n, peer)) = key.strip_prefix("radio.").and_then(slot_key)
                        && slots.insert(n, (peer, reading)).is_some()
                    {
                        // Two claims on one slot invalidate the roster.
                        readable = Some(false);
                    }
                }
            }
        }
    }
    // Link-only adapters do not report a roster. A missing or stale list is not an empty one.
    let mut paired = paired.flatten();
    if readable == Some(false) || paired.is_none() {
        readable = readable.filter(|ok| !ok);
        paired = None;
        slots.clear();
    } else {
        readable = Some(true);
        if paired == Some(false) {
            slots.retain(|_, (peer, _)| *peer == "unknown");
        }
    }
    let slots = slots.into_iter().filter_map(|(n, (peer, on))| slot(n, peer, on?, evidence.remove(&n).flatten())).collect::<Vec<_>>();
    json!({
        "name":device.name, "receiverConnected":device.connected, "listReadable":readable, "paired":paired,
        "linkConnected":link, "mismatch":mismatch, "slots":slots
    })
}

pub fn status(state: &SystemState) -> Value {
    let receivers = state
        .devices
        .iter()
        .filter(|d| {
            d.kind == DeviceKind::Accessory
                && d.parent.is_none()
                && ["receiver:", "headset-receiver:", "sabre:", "dark-core-se:"].iter().any(|prefix| d.id.starts_with(prefix))
        })
        .map(|d| receiver(state, d))
        .collect::<Vec<_>>();
    json!({
        "source":"snapshot", "receivers":receivers, "blocked":state.cooling == CoolingStatus::Blocked,
        "firmwareNeedsAttention":state.firmware.paused.is_some() || state.firmware.problem.is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::{self, Access},
        monitor::{Backend, Demo, Snapshot},
    };
    use nocue_core::{ipc::Request, pairing::MODELS, sensor::SensorInfo};

    struct Offline;

    impl Backend for Offline {
        fn snapshot(&mut self) -> Result<Snapshot, String> {
            panic!("An offline lookup must never contact the service")
        }

        fn apply(&mut self, _: Request, _: u64) -> Result<(), String> {
            panic!("Pairing must never submit a change")
        }
    }

    #[test]
    fn cli_plans_never_open_the_service_or_ask_to_write() {
        for (args, action, detail) in [
            ("2b02", "pair-keyboard-guide", "two seconds"),
            ("2B0F", "pair-keyboard-guide", "Fn + Delete"),
            ("2B21", "pair-keyboard-guide", "two seconds"),
            ("2B11", "pair-keyboard-guide", "three seconds"),
            ("0A54", "pair-headset-guide", "pinhole"),
            ("2B25", "pair-web-hub-guide", "Device Setting"),
            ("2B2E", "pair-web-hub-guide", "receiver card"),
            ("2B43", "pair-utility-guide", "PureVector ULTRALIGHT"),
            ("1B6E", "pair-icue-guide", "Fn + F5"),
            ("receiver 1B98", "pair-icue-guide", "2.4 GHz"),
            ("0A69", "pair-icue-guide", "wired USB mode"),
            ("bluetooth 1B98", "pair-bluetooth-guide", "DPI Cycle"),
            ("bluetooth 2B02", "pair-bluetooth-guide", "BLE1"),
            ("bluetooth 2B0F", "pair-bluetooth-guide", "numpad"),
            ("bluetooth 1BF2", "pair-bluetooth-guide", "scroll wheel"),
            ("bluetooth 1BF1", "pair-bluetooth-guide", "DPI and Power"),
            ("bluetooth 0A62", "pair-bluetooth-guide", "multifunction"),
            ("1b6e 1B98", "pair-multipoint-guide", "keyboard or mouse"),
            ("0A69 1B6E", "pair-multipoint-guide", "headset's own receiver"),
            ("1B98 0A69", "pair-multipoint-guide", "USB mode"),
            ("receiver 1B6E 1B98 0A69", "pair-multipoint-guide", "headset's own receiver"),
        ] {
            let words = format!("pairing {args}").split_whitespace().map(String::from).collect::<Vec<_>>();
            let (key, fields) = commands::parse(&words).unwrap();
            let access = Access::Confirm(|_, _| panic!("Never request desktop control"));
            let result = commands::run(&mut Offline, &access, &key, &fields).unwrap();
            let data = &result["pairing"];
            assert_eq!(data["action"], action, "{args}");
            assert_eq!(data["source"], "offline");
            assert!(data["steps"].to_string().contains(detail), "{args}");
            assert!(result.get("accepted").is_none());
        }
    }

    #[test]
    fn catalogue_and_modes_are_consistent_and_only_reviewed_combinations_share() {
        assert_eq!(MODELS.len(), 36);
        assert_eq!(MODELS.iter().filter(|m| m.bluetooth).count(), 29);
        assert_eq!(MODELS.iter().filter(|m| m.multipoint).count(), 18);
        for m in MODELS {
            assert_eq!(MODELS.iter().filter(|other| m.pid == other.pid).count(), 1);
            assert!(nocue_core::firmware::model(m.pid).is_none());
            let radio = plan(Mode::Receiver, &[m.pid]);
            assert_ne!(radio.action, "hold");
            assert!(radio.steps.iter().any(|s| s.contains("original")));
            let bt = plan(Mode::Bluetooth, &[m.pid]);
            assert_eq!(bt.action == "pair-bluetooth-guide", m.bluetooth);
            for other in MODELS {
                let shared = plan(Mode::Receiver, &[m.pid, other.pid]);
                assert_eq!(shared.action == "pair-multipoint-guide", m.multipoint && other.multipoint && m.kind != other.kind);
            }
        }
        for ids in [
            &[][..],
            &[0x1BA6],
            &[0x1B62],
            &[0x2B1B],
            &[0x2B28],
            &[0x2B42],
            &[0x1BAC],
            &[0x0C32],
            &[0xFFFF],
            &[0x1B98, 0x1B98],
            &[0x1B98, 0x1B5E],
            &[0x1B6E, 0x1BAB],
            &[0x0A69, 0x0A41],
            &[0x1B6E, 0x2B2E],
            &[0x2B02, 0x1B98],
            &[0x1B6E, 0x1B98, 0x2B1B],
            &[0x1B6E, 0x1B98, 0x0A69, 0x1BB6],
        ] {
            for mode in [Mode::Receiver, Mode::Bluetooth] {
                let denied = plan(mode, ids);
                assert_eq!(denied.action, "hold", "{ids:?}");
                assert!(!denied.steps.join(" ").contains("Start Process"));
            }
        }
    }

    #[test]
    fn invalid_parameters_never_fall_back_to_a_live_read() {
        for args in [
            json!({"mode":"bluetooth"}),
            json!({"pids":[]}),
            json!({"pids":["1B98","1B98","1B98","1B98"]}),
            json!({"pids":{"pid":"1B98"}}),
            json!({"pids":[198]}),
            json!({"pids":"1B98"}),
            json!({"pids":null}),
            json!({"pids":["1B98"],"mode":"reset"}),
            json!({"pids":["1B98"],"mode":null}),
            json!({"pids":["1B98"],"apply":true}),
            json!({"pids":["1B98"],"receiver":"PRIVATE"}),
            json!({"deviceId":"PRIVATE"}),
            Value::Null,
        ] {
            assert!(commands::run(&mut Offline, &Access::Read, "pairing", &args).is_err(), "{args}");
        }
        for invalid in ["", "+123", "012", "0x01", "1B9G", "1B98\n", "1B98/PRIVATE", "１２３４"] {
            assert!(offline(&json!({"pids":[invalid]})).is_err());
        }
    }

    pub(super) fn radio(id: &str, samples: &[(&str, f64)]) -> SystemState {
        let demo = Demo::default().snapshot().unwrap();
        let mut device = demo.state.devices.iter().find(|d| d.kind == DeviceKind::Accessory).unwrap().clone();
        device.id = id.into();
        device.name = "Test receiver".into();
        let mut state = SystemState { devices: vec![device], ..Default::default() };
        for &(key, value) in samples {
            let sensor = SensorInfo::new(format!("{id}/{key}"), "PRIVATE", SensorKind::Switch);
            state.values.insert(sensor.id.clone(), value);
            state.sensors.push(sensor);
        }
        state
    }

    #[test]
    fn fresh_switches_distinguish_paired_sleeping_unsupported_and_unidentified_peers() {
        let mut state = radio(
            "receiver:PRIVATE",
            &[
                ("radio.paired", 1.0),
                ("radio.7.unknown", 1.0),
                ("radio.2.1BAB", 0.0),
                ("radio.1.1BF1", 1.0),
                ("radio.3.unsupported.1234.abcd", 1.0),
                ("radio.4.PRIVATE", 1.0),
                ("radio.0.1BF1", 1.0),
                ("radio.8.1BF1", 1.0),
                ("radio.5.1BF1", 2.0),
                ("radio.6.1BF1", 1.0),
            ],
        );
        state.sensors.last_mut().unwrap().kind = SensorKind::Battery;
        state.firmware.problem = Some("PRIVATE".into());
        let data = status(&state);
        assert!(data["firmwareNeedsAttention"] == true);
        assert!(!data.to_string().contains("PRIVATE"));
        let hub = &data["receivers"][0];
        assert!(hub["listReadable"] == true && hub["paired"] == true && hub["linkConnected"].is_null());
        let slots = hub["slots"].as_array().unwrap();
        assert_eq!(slots.len(), 4);
        assert!(slots[0]["connected"] == true && slots[0]["model"] == "M75 WIRELESS");
        assert!(slots[1]["connected"] == false && slots[1]["paired"] == true);
        assert!(slots[2]["paired"] == true && slots[2]["connected"].is_null() && slots[2]["pid"] == "ABCD");
        assert!(slots[3]["slot"] == 7 && slots[3]["paired"].is_null() && slots[3]["connected"] == true);
        state.values.remove("receiver:PRIVATE/radio.paired");
        assert_eq!(status(&state)["receivers"][0]["slots"], json!([]));
    }

    #[test]
    fn a_new_association_is_separate_from_link_state_and_never_creates_a_slot() {
        let mut s = radio(
            "receiver:PRIVATE",
            &[
                ("radio.new.7.1BAB", 0.0),
                ("radio.paired", 1.0),
                ("radio.7.1BAB", 1.0),
                ("radio.1.1BF1", 0.0),
                ("radio.new.1.1BF1", 1.0),
                ("radio.new.2.1BF1", 1.0),
                ("radio.3.1BF1", 1.0),
                ("radio.4.unsupported.1B1C.1BF1", 1.0),
                ("radio.new.4.1BF1", 1.0),
                ("radio.5.unknown", 1.0),
                ("radio.new.5.1BF1", 1.0),
                ("radio.6.1BF1", 0.0),
                ("radio.new.6.1BAB", 1.0),
            ],
        );
        let result = status(&s);
        assert!(!result.to_string().contains("PRIVATE"));
        let slots = result["receivers"][0]["slots"].as_array().unwrap();
        assert_eq!(slots.len(), 6);
        assert!(slots[0]["slot"] == 1 && slots[0]["association"] == "confirmed" && slots[0]["connected"] == false);
        assert!(slots[5]["slot"] == 7 && slots[5]["association"] == "observed" && slots[5]["connected"] == true);
        for slot in &slots[1..5] {
            assert_eq!(slot.get("association"), Some(&Value::Null));
        }
        // The next snapshot may have the same product in the same slot, without verification.
        s.values.remove("receiver:PRIVATE/radio.new.1.1BF1");
        assert!(status(&s)["receivers"][0]["slots"][0]["association"].is_null());
    }

    #[test]
    fn association_requires_one_well_formed_switch_per_receiver_and_slot() {
        const FLAG: &str = "radio.new.1.1BF1";
        let check = |s: &SystemState| {
            let result = status(s);
            assert!(!result.to_string().contains("PRIVATE"));
            assert_eq!(result["receivers"][0]["slots"][0].get("association"), Some(&Value::Null));
        };
        let samples = [("radio.paired", 1.0), ("radio.1.1BF1", 1.0)];
        let with = |flags: &[(&str, f64)]| radio("receiver:PRIVATE", &[&samples[..], flags].concat());
        for key in [
            "radio.new.0.1BF1",
            "radio.new.01.1BF1",
            "radio.new.8.1BF1",
            "radio.new.+1.1BF1",
            "radio.new.1.1BF",
            "radio.new.1.01BF1",
            "radio.new.1.1BG1",
            "radio.new.1.1BF1.PRIVATE",
            "radio.new.1.1BF1\n",
            "radio.new.1",
            "radio.new.1.unsupported.1B1C.1BF1",
            "radio.new.1.unknown",
            "radio.new.1.1BDB",
        ] {
            check(&with(&[(key, 1.0)]));
        }
        for bad in [-1.0, 0.5, 2.0, f64::NAN, f64::INFINITY] {
            check(&with(&[(FLAG, bad)]));
        }
        for other in [FLAG, "radio.new.1.1bf1", "radio.new.1.1BDB", "radio.new.1.PRIVATE"] {
            check(&with(&[(FLAG, 1.0), (other, 1.0)]));
            check(&with(&[(other, 1.0), (FLAG, 1.0)]));
        }
        let mut s = with(&[(FLAG, 1.0)]);
        s.sensors.last_mut().unwrap().kind = SensorKind::Battery;
        check(&s);
        let mut other = radio("receiver:PRIVATE2", &[(FLAG, 1.0)]);
        let mut s = with(&[]);
        s.sensors.append(&mut other.sensors);
        s.values.append(&mut other.values);
        check(&s);
        check(&radio("headset-receiver:PRIVATE", &[("radio.paired", 1.0), ("radio.1.1BF1", 1.0), (FLAG, 1.0)]));
    }

    #[test]
    fn stale_or_unreadable_rosters_never_produce_association_evidence() {
        let samples = [("radio.paired", 1.0), ("radio.1.1BF1", 0.0), ("radio.new.1.1BF1", 1.0)];
        let check = |s: &SystemState| assert_eq!(status(s)["receivers"][0]["slots"], json!([]));
        for extra in [("radio.readable", 0.0), ("radio.paired", 1.0), ("radio.paired", 0.0), ("radio.1.1BF1", 0.0)] {
            check(&radio("receiver:A", &[&samples[..], &[extra]].concat()));
        }
        let base = radio("receiver:A", &samples);
        check(&radio("receiver:A", &[&samples[..], &[("radio.readable", 1.0), ("radio.readable", 1.0)]].concat()));
        for key in ["radio.paired", "radio.1.1BF1"] {
            let mut duplicate = radio("receiver:A", &[&samples[..], &[(key, 1.0)]].concat());
            duplicate.sensors.last_mut().unwrap().kind = SensorKind::Battery;
            check(&duplicate);
            let mut stale = base.clone();
            stale.values.remove(&format!("receiver:A/{key}"));
            check(&stale);
        }
        let mut unavailable = base.clone();
        unavailable.devices[0].problem = Some("PRIVATE".into());
        check(&unavailable);
        let mut gone = base.clone();
        gone.devices[0].connected = false;
        check(&gone);
        let mut blocked = base;
        blocked.cooling = CoolingStatus::Blocked;
        check(&blocked);
    }

    #[test]
    fn empty_unreadable_link_only_and_unavailable_are_distinct() {
        let read = |state: &SystemState| status(state)["receivers"][0].take();
        let empty = read(&radio("receiver:A", &[("radio.paired", 0.0)]));
        assert!(empty["listReadable"] == true && empty["paired"] == false);
        let unreadable = read(&radio("receiver:A", &[("radio.readable", 0.0)]));
        assert!(unreadable["listReadable"] == false && unreadable["paired"].is_null());
        let invalid = read(&radio("receiver:A", &[("radio.paired", 1.0), ("radio.1.1B6E", 1.0), ("radio.1.1B98", 1.0)]));
        assert!(invalid["listReadable"] == false && invalid["slots"] == json!([]));
        let headset = read(&radio("headset-receiver:B", &[("radio.connected", 0.0), ("radio.mismatch", 1.0)]));
        assert!(headset["linkConnected"] == false && headset["mismatch"] == true && headset["paired"].is_null());
        for (id, key) in [("receiver:K57", "radio.connected"), ("dark-core-se:1B51:A", "linked"), ("sabre:2B35-B", "linked")] {
            let mut s = radio(id, &[(key, 1.0)]);
            let view = read(&s);
            assert!(view["linkConnected"] == true && view["listReadable"].is_null());
            s.devices[0].connected = false;
            assert!(read(&s)["linkConnected"].is_null());
            s.devices[0].connected = true;
            s.cooling = CoolingStatus::Blocked;
            assert!(read(&s)["linkConnected"].is_null());
            s.devices[0].parent = Some("receiver:other".into());
            assert_eq!(status(&s)["receivers"], json!([]));
        }
    }
}
