// SPDX-License-Identifier: GPL-3.0-or-later
//! CLI and MCP both use this allowlist. Nothing accepts a raw service request.
use crate::monitor::{Backend, Snapshot};
use nocue_core::{
    config::{EffectKind, channel_key},
    ipc::{Adjustment, Request},
    sensor::ids,
    state::CoolingStatus,
};
use nocue_engine::public::{public_state, sensor_key};
use serde_json::{Value, json};

const READS: [(&str, &str); 9] = [
    ("status", "Current cooling status, active profile, coolant in Celsius, motor speeds, duty, targets and alerts."),
    ("devices", "Device names, roles, firmware versions, browser handoff status and lighting zone counts."),
    ("channels", "Pump and fan RPM, target and current duty percentages, controlling sensor keys and fan groups."),
    ("sensors", "Live sensor values. Temperatures are in Celsius. A null value means unavailable."),
    ("alerts", "Active alert messages and severity."),
    ("scenes", "Available scene IDs, names and currently active scenes."),
    ("controls", "Base profile, brightness, effect, lights, and the available profile and effect IDs."),
    ("history", "Temperature ranges and means recorded in this process for up to five minutes. No files are read."),
    ("diagnose", "Explain the current cooling mode using measured speeds, temperatures and active alerts."),
];

const WRITES: [(&str, &str); 6] = [
    ("set_profile", "Select an existing base cooling profile by ID. Scenes can override it."),
    ("set_effect", "Select an existing lighting effect by ID with its default colours and speed."),
    ("set_brightness", "Save a base lighting brightness percentage, 0 to 100."),
    ("set_lights", "Switch base lighting on or off."),
    ("set_scene", "Activate a saved scene by ID. Its cooling, lighting and button assignments can change."),
    ("clear_scene", "Return control to automatic scene selection."),
];

pub fn tools(allow: bool) -> Vec<Value> {
    READS
        .iter()
        .chain(WRITES.iter().filter(|_| allow))
        .map(|&(key, label)| {
            let write = is_write(key);
            let (props, required) = match key {
                "set_brightness" => (json!({"percent":{"type":"integer","minimum":0,"maximum":100}}), json!(["percent"])),
                "set_lights" => (json!({"enabled":{"type":"boolean"}}), json!(["enabled"])),
                "set_profile" | "set_scene" | "set_effect" => {
                    (json!({"id":{"type":"string","minLength":1,"maxLength":200}}), json!(["id"]))
                }
                _ => (json!({}), json!([])),
            };
            json!({"name":format!("nocue_{key}"),"description":label,
            "inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":!write,"openWorldHint":false,"destructiveHint":write}})
        })
        .collect()
}

fn is_write(key: &str) -> bool {
    WRITES.iter().any(|&(name, _)| key == name)
}
pub fn known(key: &str, allow: bool) -> bool {
    READS.iter().any(|&(name, _)| key == name) || (allow && is_write(key))
}

fn read(key: &str, live: Snapshot) -> Result<Value, String> {
    let Snapshot { state: s, config, history } = live;
    let mut view = public_state(&s, Some(&config));
    let channels = view.get_mut("channels").and_then(Value::as_array_mut).ok_or("Missing channels.")?;
    for (value, ch) in channels.iter_mut().zip(&s.channels) {
        let id = channel_key(&ch.device_id, &ch.key);
        value["group"] = json!(config.groups.iter().find(|g| g.fans.contains(&id)).map(|g| &g.name));
        value["follows"] = json!(ch.follows.as_deref().map(sensor_key));
    }
    let mut result = json!({});
    match key {
        "status" | "diagnose" => {
            for k in ["cooling", "profile", "channels", "alerts"] {
                result[k] = view[k].take();
            }
            result["coolantC"] = json!(s.values.get(ids::COOLANT));
            result["criticalCoolantC"] = json!(config.cooling.critical_coolant);
            if key == "diagnose" {
                result["explanation"] = json!(match s.cooling {
                    CoolingStatus::Normal =>
                        "Following the effective profile. Compare channel targets and controlling sensors. Zero fan RPM may be intentional.",
                    CoolingStatus::Failsafe =>
                        "The service requested full cooling after losing reliable data or settings. Check the alerts.",
                    CoolingStatus::Critical =>
                        "The service requested full cooling due to a critical condition. Check the pump, coolant and alerts.",
                    CoolingStatus::Blocked => "Another program owns the cooler. noCUE has yielded control.",
                    CoolingStatus::Disconnected => "No active cooler connection. Check USB connectivity and device consent.",
                });
                result["history"] = history;
                result["scenes"] = view["scenes"].take();
            }
        }
        "history" => result["history"] = history,
        "devices" => {
            result["devices"] = view["devices"].take();
            result["firmwareCheck"] = crate::firmware::status(&s);
        }
        _ => result[key] = view.get_mut(key).ok_or("Unknown command.")?.take(),
    }
    Ok(result)
}

const INVALID: &str = "Use the exact arguments and types listed for this tool.";
fn id(args: &Value) -> Result<&str, String> {
    args.get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.chars().count() <= 200 && !id.chars().any(char::is_control))
        .ok_or_else(|| INVALID.into())
}

fn change(key: &str, args: &Value, live: &Snapshot) -> Result<(Request, String), String> {
    let config = &live.config;
    match key {
        "set_profile" => {
            let chosen = id(args)?;
            let a = Adjustment::Profile(chosen.into());
            if !a.valid(config) {
                return Err("Use an existing profile ID from controls.".into());
            }
            Ok((Request::Adjust(a), format!("Set the base cooling profile to {chosen}")))
        }
        "set_brightness" => {
            let n = args.get("percent").and_then(Value::as_u64).filter(|n| *n <= 100).ok_or(INVALID)?;
            Ok((Request::Adjust(Adjustment::Brightness(n as u8)), format!("Save lighting brightness at {n}%")))
        }
        "set_lights" => {
            let on = args.get("enabled").and_then(Value::as_bool).ok_or(INVALID)?;
            Ok((Request::Adjust(Adjustment::Lights(on)), format!("Turn lighting {}", if on { "on" } else { "off" })))
        }
        "set_effect" => {
            let kind: EffectKind = serde_json::from_value(json!(id(args)?)).map_err(|_| "Use an effect ID from controls.")?;
            Ok((Request::Adjust(Adjustment::Effect(kind)), format!("Select the {} lighting effect", kind.name())))
        }
        "set_scene" => {
            let chosen = id(args)?;
            let scene = config.scenes.iter().find(|v| v.id == chosen).ok_or("Use an existing scene ID from scenes.")?;
            Ok((
                Request::ChooseScene(Some(scene.id.clone())),
                format!("Activate scene {} ({chosen}). This may change cooling, lighting and button assignments", scene.name),
            ))
        }
        "clear_scene" => Ok((Request::ChooseScene(None), "Clear the manually selected scene".to_owned())),
        _ => Err("Unknown operation.".into()),
    }
}

pub enum Access {
    Read,
    Console,
    Confirm(fn(&str) -> bool),
}
impl Access {
    pub fn writable(&self) -> bool {
        !matches!(self, Self::Read)
    }
}

pub fn run(backend: &mut dyn Backend, access: &Access, key: &str, args: &Value) -> Result<Value, String> {
    if !known(key, access.writable()) {
        return Err("Unknown or disabled tool.".into());
    }
    let argc = usize::from(is_write(key) && key != "clear_scene");
    if args.as_object().is_none_or(|a| a.len() != argc) {
        return Err(INVALID.into());
    }
    let live = backend.snapshot()?;
    if !is_write(key) {
        return read(key, live);
    }
    let (request, message) = change(key, args, &live)?;
    if let Access::Confirm(confirm) = access {
        if !confirm(&message) {
            return Err("No permission was given. Nothing was changed.".into());
        }
        // A saved scene or curve might change while the user is considering the prompt.
        if live.config != backend.snapshot()?.config {
            return Err("Settings changed while awaiting confirmation. Review them before retrying.".into());
        }
    }
    backend.apply(request)?;
    Ok(json!({"accepted":true,"action":key,"arguments":args}))
}

pub fn parse(words: &[String]) -> Result<(String, Value), String> {
    let (key, args) = match words {
        [] => ("status", json!({})),
        [key] if known(key, false) => (key.as_str(), json!({})),
        [verb] if verb == "clear-scene" => ("clear_scene", json!({})),
        [verb, name, value] if verb == "set" => match name.as_str() {
            "brightness" => ("set_brightness", json!({"percent":value.parse::<u8>().ok().filter(|v|*v<=100).ok_or("Use 0 to 100.")?})),
            "lights" if matches!(value.as_str(), "on" | "off") => ("set_lights", json!({"enabled":value=="on"})),
            "profile" => ("set_profile", json!({"id":value})),
            "scene" => ("set_scene", json!({"id":value})),
            "effect" => ("set_effect", json!({"id":value})),
            _ => return Err("Invalid setting. Run nocuectl --help.".into()),
        },
        _ => return Err("Unknown command. Run nocuectl --help.".into()),
    };
    Ok((key.to_owned(), args))
}
