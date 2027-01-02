// SPDX-License-Identifier: GPL-3.0-or-later
//! No live backend is constructed for replay. Only explicitly named views
//! can consume the reconstructed snapshot.
use crate::monitor::Snapshot;
use nocue_engine::public::community;
use serde_json::{Value, json};
use std::{fs::File, io::Read};

pub fn replay(args: &[String]) -> Result<Value, String> {
    let (path, view) = match args {
        [path] => (path, "status"),
        [path, view] if matches!(view.as_str(), "status" | "channels" | "sensors" | "devices" | "zones") => (path, view.as_str()),
        _ => return Err("Use replay FILE [status|channels|sensors|devices|zones].".into()),
    };
    let path = std::path::Path::new(path);
    #[cfg(windows)]
    if !community::file_path(path) {
        return Err("Choose a local report file.".into());
    }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Choose a regular report file.".into());
    }
    let file = File::open(path).map_err(|_| "Cannot open the report.")?;
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= community::MAX_REPORT as u64) {
        return Err("Choose a report file up to 64 KiB.".into());
    }
    let mut bytes = vec![];
    file.take(community::MAX_REPORT as u64 + 1).read_to_end(&mut bytes).map_err(|_| "Cannot read the report.")?;
    project(&bytes, view)
}

fn project(bytes: &[u8], view: &str) -> Result<Value, String> {
    let (state, context) = community::replay(bytes)?;
    // The live zones view filters out devices reporting faults and adds
    // editable IDs and inherited effects. Replay shows the recorded layout.
    if view == "zones" {
        let zones: Vec<_> =
            state.devices.iter().flat_map(|d| &d.zones).map(|z| json!({"name":z.name, "leds":z.count, "shape":z.shape})).collect();
        return Ok(json!({"replay":context, "view":{"zones":zones}}));
    }
    let snapshot = Snapshot { read_only: true, connection: 0, state: state.into(), config: Default::default(), history: json!({}) };
    let mut result = crate::commands::read(view, snapshot)?;
    // A synthetic profile, target threshold or firmware-offer list would
    // suggest that we know the owner's settings or can control their device.
    if let Some(fields) = result.as_object_mut() {
        for key in ["profile", "criticalCoolantC", "firmwareCheck", "readOnly"] {
            fields.remove(key);
        }
    }
    Ok(json!({"replay":context, "view":result}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::{Backend, Demo};

    fn submission() -> Value {
        let mut s = (*Demo::default().snapshot().unwrap().state).clone();
        let d = &mut s.devices[0];
        d.name = "Private PC".into();
        d.id = "Private serial".into();
        d.firmware = Some("Private text".into());
        d.problem = Some("Private diagnostics".into());
        d.zones[0].name = "Private lights".into();
        d.zones[0].id = "Private zone".into();
        s.values.insert("Private serial/coolant".into(), 33.25);
        for ch in &mut s.channels {
            ch.device_id = d.id.clone();
            ch.key = "Private port".into();
            ch.name = "Private fan".into();
            ch.follows = Some("Private sensor".into());
        }
        let text = community::capture(&s, true).unwrap();
        assert!(!text.contains("Private") && !text.contains("simulated") && !text.contains("radio"));
        let raw: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(raw["devices"].as_array().unwrap().len(), 2);
        assert!(raw["devices"][0]["firmware"].is_null());
        json!({"format":"noCUE report 1","source":raw["source"],"appVersion":raw["appVersion"],
            "pid":"0C32","connection":"internal","device":raw["devices"][0],
            "checks":[{"test":"detection","result":"pass"}]})
    }

    #[test]
    fn replay_preserves_measurements_without_recovering_private_data_or_control() {
        let report = submission().to_string();
        let view = |name| project(report.as_bytes(), name).unwrap();
        let v = view("status");
        assert_eq!(v["replay"]["source"], "simulation");
        assert_eq!(v["replay"]["verified"], false);
        assert!(v["view"].get("profile").is_none());
        assert_eq!(v["view"]["channels"].as_array().unwrap().len(), 7);
        assert_eq!(v["view"]["coolantC"], 33.25);
        assert_eq!(view("channels")["view"]["channels"][0]["rpm"], 2350);
        assert_eq!(view("sensors")["view"]["sensors"][0]["value"], 33.25);
        assert_eq!(view("devices")["view"]["devices"][0]["name"], "Replay 0C32");
        assert_eq!(view("zones")["view"]["zones"][0]["leds"], 12);
        assert!(replay(&["report.json".into(), "set".into()]).is_err());
    }

    #[test]
    fn malformed_or_overclaiming_submissions_fail_closed() {
        let r = submission();
        let bad = |r: Value| assert!(community::replay(r.to_string().as_bytes()).is_err());
        for (field, value) in [
            ("pid", json!("0c32")),
            ("source", json!("verified")),
            ("connection", json!("PRIVATE")),
            ("checks", json!([])),
            ("verified", json!(true)),
            ("appVersion", json!("0.4.0/personal")),
        ] {
            let mut changed = r.clone();
            changed[field] = value;
            bad(changed);
        }
        for (field, value) in [
            ("coolantC", json!(500)),
            ("observedPid", json!("1B11")),
            ("serial", json!("PRIVATE")),
            ("zones", json!([{"shape":"ring","count":70000}])),
            ("channels", json!([r["device"]["channels"][0], r["device"]["channels"][0]])),
        ] {
            let mut changed = r.clone();
            changed["device"][field] = value;
            bad(changed);
        }
        assert!(community::replay(&vec![0; community::MAX_REPORT + 1]).is_err());
        assert!(community::capture(&Default::default(), false).is_err());
    }
}
