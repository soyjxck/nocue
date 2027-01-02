// SPDX-License-Identifier: GPL-3.0-or-later
//! CLI and MCP both use this allowlist. Nothing accepts a raw service request.
use crate::monitor::{Backend, Snapshot};
use nocue_core::{
    config::{EffectKind, ScreenFace, channel_key},
    cooling::ProfileCatalog,
    ipc::{Adjustment, Request},
    sensor::ids,
    state::CoolingStatus,
};
use nocue_engine::public::{
    self,
    controls::{ZoneAction, profiles},
    sensor_key,
};
use serde_json::{Value, json};

const READS: &[(&str, &str)] = &[
    ("status", "Current cooling status, active profile, coolant in Celsius, motor speeds, duty, targets and alerts."),
    ("devices", "Device names, roles, firmware versions, browser handoff status and lighting zone counts."),
    (
        "firmware",
        "Read live firmware handoff status. Supply a USB product ID for an offline lookup instead. Cannot start or pause updates.",
    ),
    (
        "groups",
        "Inspect radiator and case fan groups in mounting order. Distinguishes missing fans, unavailable readings, zero RPM and spinning fans.",
    ),
    ("pairing", "Read receiver links and slots. Supply peripheral cable PIDs for offline pairing steps only. No device changes."),
    ("channels", "Pump and fan RPM, target and current duty percentages, controlling sensor keys and fan groups."),
    ("sensors", "Live sensor values. Temperatures are in Celsius. A null value means unavailable."),
    ("alerts", "Active alert messages and severity."),
    ("scenes", "Available scene IDs, names and currently active scenes."),
    ("controls", "Base profile, brightness, effect, lights, and the available profile and effect IDs."),
    ("profiles", "Built-in and custom cooling profiles. Inspect default pump and fan rules, curve points in Celsius and override counts."),
    ("settings", "Saved temperature unit, critical coolant limit in Celsius, base lighting colours, speed and direction support."),
    ("lcd", "Default LCD face, brightness, rotation, clock format, public sensor keys and number of individual overrides."),
    ("zones", "Connected lighting zones, opaque IDs, LED counts, shapes, effect overrides and inherited effects."),
    ("history", "Temperature ranges and means recorded in this process for up to five minutes. No files are read."),
    ("diagnose", "Explain the current cooling mode using measured speeds, temperatures and active alerts."),
];

const WRITES: &[(&str, &str)] = &[
    ("set_profile", "Select an existing base cooling profile by ID. Scenes can override it."),
    ("set_effect", "Select an existing lighting effect by ID with its default colours and speed."),
    ("set_brightness", "Save a base lighting brightness percentage, 0 to 100."),
    ("set_lights", "Switch base lighting on or off."),
    ("set_color", "Select the static lighting effect and save one base colour as #RRGGBB."),
    ("set_speed", "Save the base effect speed if settings reports hasSpeed."),
    ("set_reverse", "Reverse the base effect if settings reports hasDirection."),
    ("set_fahrenheit", "Use Fahrenheit in the Windows app and displays. API temperatures stay in Celsius."),
    ("set_lcd", "Enable or disable the default LCD."),
    ("set_lcd_brightness", "Set the default LCD brightness from 0 to 100."),
    ("set_lcd_rotation", "Rotate the default LCD clockwise in degrees."),
    ("set_lcd_face", "Select the default LCD gauge, dual reading or clock face."),
    ("set_lcd_clock24", "Use the 24-hour clock on the default LCD."),
    ("identify", "Briefly flash one connected lighting zone white. Use its ID from zones."),
    ("set_zone", "Save a lighting effect override for one connected zone. Use IDs from zones and controls."),
    ("clear_zone", "Remove one connected zone's effect override and inherit the device or global effect."),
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
                "firmware" => (
                    json!({
                        "pid":{"type":"string","pattern":"^[0-9A-Fa-f]{4}$","description":"Four hex digits for a Corsair USB product."},
                        "version":{"type":"string","pattern":"^[0-9]{1,3}[.][0-9]{1,3}[.][0-9]{1,5}$","description":"Observed version, such as 1.6.26. Historical comparison only."}
                    }),
                    json!([]),
                ),
                "pairing" => (
                    json!({
                        "mode":{"type":"string","enum":["receiver","bluetooth"],"description":"Default receiver. Bluetooth takes one PID."},
                        "pids":{"type":"array","minItems":1,"maxItems":3,"items":{"type":"string","pattern":"^[0-9A-Fa-f]{4}$"},
                                "description":"Corsair cable IDs. Two or three check SLIPSTREAM Multipoint. Omit both fields for live status."}
                    }),
                    json!([]),
                ),
                "set_brightness" | "set_speed" | "set_lcd_brightness" => {
                    (json!({"percent":{"type":"integer","minimum":0,"maximum":100}}), json!(["percent"]))
                }
                "set_lights" | "set_reverse" | "set_fahrenheit" | "set_lcd" | "set_lcd_clock24" => {
                    (json!({"enabled":{"type":"boolean"}}), json!(["enabled"]))
                }
                "set_lcd_rotation" => (json!({"degrees":{"type":"integer","enum":[0,90,180,270]}}), json!(["degrees"])),
                "set_lcd_face" => (json!({"face":{"type":"string","enum":["gauge","dual","clock"]}}), json!(["face"])),
                "set_color" => (json!({"hex":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"}}), json!(["hex"])),
                "identify" | "clear_zone" => (json!({"id":{"type":"string","pattern":"^z[0-9a-f]{16}$"}}), json!(["id"])),
                "set_zone" => (
                    json!({"id":{"type":"string","pattern":"^z[0-9a-f]{16}$"},"effect":{"type":"string","enum":EffectKind::ALL}}),
                    json!(["id", "effect"]),
                ),
                "set_profile" | "set_scene" | "set_effect" => {
                    (json!({"id":{"type":"string","minLength":1,"maxLength":200}}), json!(["id"]))
                }
                _ => (json!({}), json!([])),
            };
            let mut schema = json!({"type":"object","properties":props,"required":required,"additionalProperties":false});
            if key == "pairing" {
                schema["dependentRequired"] = json!({"mode":["pids"]});
            } else if key == "firmware" {
                schema["dependentRequired"] = json!({"version":["pid"]});
            }
            json!({"name":format!("nocue_{key}"),"description":label,"inputSchema":schema,
            "annotations":{"readOnlyHint":!write,"openWorldHint":false,"destructiveHint":write}})
        })
        .collect()
}

pub fn is_write(key: &str) -> bool {
    WRITES.iter().any(|&(name, _)| key == name)
}
pub fn known(key: &str, allow: bool) -> bool {
    READS.iter().any(|&(name, _)| key == name) || (allow && is_write(key))
}

pub(crate) fn read(key: &str, live: Snapshot) -> Result<Value, String> {
    let Snapshot { state: s, config, history, read_only, .. } = live;
    let channels = || {
        Value::Array(
            s.channels
                .iter()
                .map(|ch| {
                    let mut value = public::channel(ch);
                    let id = channel_key(&ch.device_id, &ch.key);
                    value["group"] = json!(config.groups.iter().find(|g| g.fans.contains(&id)).map(|g| &g.name));
                    value["follows"] = json!(ch.follows.as_deref().map(sensor_key));
                    value
                })
                .collect(),
        )
    };
    let mut result = json!({});
    match key {
        "status" | "diagnose" => {
            result["readOnly"] = json!(read_only);
            result["cooling"] = json!(s.cooling);
            result["profile"] = json!(s.active_profile_id);
            result["channels"] = channels();
            result["alerts"] = public::alerts(&s);
            result["coolantC"] = json!(s.values.get(ids::COOLANT));
            result["criticalCoolantC"] = json!(config.cooling.critical_coolant);
            if key == "diagnose" {
                result["explanation"] = json!(if read_only {
                    "The service monitors readings only. Saved preferences do not change physical devices."
                } else {
                    match s.cooling {
                        CoolingStatus::Normal => {
                            "Following the effective profile. Compare channel targets and controlling sensors. Zero fan RPM may be intentional."
                        }
                        CoolingStatus::Failsafe => {
                            "The service requested full cooling after losing reliable data or settings. Check the alerts."
                        }
                        CoolingStatus::Critical => {
                            "The service requested full cooling due to a critical condition. Check the pump, coolant and alerts."
                        }
                        CoolingStatus::Blocked => "Another program owns the cooler. noCUE has yielded control.",
                        CoolingStatus::Disconnected => "No active cooler connection. Check USB connectivity and device consent.",
                    }
                });
                result["history"] = history;
                result["scenes"] = public::scenes(&s, Some(&config));
            }
        }
        "history" => result["history"] = history,
        "groups" => return Ok(crate::groups::report(&s, &config)),
        "firmware" => return Ok(crate::firmware::status(&s)),
        "profiles" => result["profiles"] = profiles(&config),
        "channels" => result[key] = channels(),
        _ => {
            result[key] = public::resource(key, &s, Some(&config)).ok_or("Unknown command.")?;
            if key == "devices" {
                result["firmwareCheck"] = crate::firmware::status(&s);
            }
        }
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
    let enabled = || args.get("enabled").and_then(Value::as_bool).ok_or(INVALID);
    let percent = || args.get("percent").and_then(Value::as_u64).filter(|n| *n <= 100).map(|n| n as u8).ok_or(INVALID);
    let adjust = |a: Adjustment, message: String| {
        if !a.valid(config) {
            return Err("Unsupported setting. Check the current effect or LCD choices.".to_owned());
        }
        Ok((Request::Adjust(a), message))
    };
    match key {
        "set_profile" => {
            let chosen = id(args)?;
            let a = Adjustment::Profile(chosen.into());
            if !a.valid(config) {
                return Err("Use an existing profile ID from controls.".into());
            }
            let catalog = nocue_engine::Catalog;
            let profile = catalog
                .built_in()
                .iter()
                .chain(&config.cooling.profiles)
                .find(|profile| profile.id == chosen)
                .ok_or("Use an existing profile ID from controls.")?;
            Ok((Request::Adjust(a), format!("Set the base cooling profile to {} ({chosen})", profile.name)))
        }
        "set_brightness" | "set_speed" | "set_lcd_brightness" => {
            let n = percent()?;
            let (a, label) = match key {
                "set_speed" => (Adjustment::Speed(n), "lighting effect speed"),
                "set_lcd_brightness" => (Adjustment::LcdBrightness(n), "default LCD brightness"),
                _ => (Adjustment::Brightness(n), "lighting brightness"),
            };
            adjust(a, format!("Save {label} at {n}%"))
        }
        "set_lights" | "set_reverse" | "set_fahrenheit" | "set_lcd" | "set_lcd_clock24" => {
            let on = enabled()?;
            let (a, label) = match key {
                "set_reverse" => (Adjustment::Reverse(on), "reverse lighting direction"),
                "set_fahrenheit" => (Adjustment::Fahrenheit(on), "Fahrenheit display"),
                "set_lcd" => (Adjustment::Lcd(on), "the default LCD"),
                "set_lcd_clock24" => (Adjustment::LcdClock24(on), "the default LCD's 24-hour clock"),
                _ => (Adjustment::Lights(on), "lighting"),
            };
            adjust(a, format!("Turn {label} {}", if on { "on" } else { "off" }))
        }
        "set_color" => {
            let color = args.get("hex").and_then(Value::as_str).ok_or(INVALID)?.parse().map_err(|_| INVALID)?;
            adjust(Adjustment::Color(color), format!("Replace the base lighting effect with static colour {color}"))
        }
        "set_lcd_rotation" => {
            let n = args.get("degrees").and_then(Value::as_u64).and_then(|v| u16::try_from(v).ok()).ok_or(INVALID)?;
            adjust(Adjustment::LcdRotation(n), format!("Set default LCD rotation to {n}° clockwise"))
        }
        "set_lcd_face" => {
            let name = args.get("face").and_then(Value::as_str).ok_or(INVALID)?;
            let face: ScreenFace = serde_json::from_value(json!(name)).map_err(|_| INVALID)?;
            adjust(Adjustment::LcdFace(face), format!("Set the default LCD face to {name}"))
        }
        "identify" | "set_zone" | "clear_zone" => {
            let id = id(args)?.to_owned();
            let action = match key {
                "identify" => ZoneAction::Identify { id },
                "clear_zone" => ZoneAction::Inherit { id },
                _ => {
                    let effect = args.get("effect").and_then(Value::as_str).ok_or(INVALID)?;
                    ZoneAction::Set { id, effect: serde_json::from_value(json!(effect)).map_err(|_| INVALID)? }
                }
            };
            action.resolve(&live.state, config).ok_or_else(|| "Use a current zone ID and a supported effect.".to_owned())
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

#[derive(Clone, Copy)]
pub enum Access {
    Read,
    Console,
    Confirm(fn(&str, &crate::mcp::Cancellation) -> bool),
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
    if key == "firmware" && !args.as_object().is_some_and(|args| args.is_empty()) {
        return crate::firmware::offline(args);
    }
    if key == "pairing" {
        let result = if args.as_object().is_some_and(|a| a.is_empty()) {
            crate::pairing::status(&backend.snapshot()?.state)
        } else {
            crate::pairing::offline(args)?
        };
        return Ok(json!({"pairing":result}));
    }
    if !is_write(key) {
        if !args.as_object().is_some_and(|a| a.is_empty()) {
            return Err(INVALID.into());
        }
        return read(key, backend.snapshot()?);
    }
    let prepared = prepare(backend, key, args)?;
    if let Access::Confirm(confirm) = access {
        let approved = confirm(&prepared.message, &crate::mcp::Cancellation::default());
        return prepared.complete(backend, approved);
    }
    prepared.apply(backend)
}

pub struct Change {
    key: String,
    args: Value,
    live: Snapshot,
    request: Request,
    pub message: String,
}

pub fn prepare(backend: &mut dyn Backend, key: &str, args: &Value) -> Result<Change, String> {
    let argc = if key == "set_zone" { 2 } else { usize::from(key != "clear_scene") };
    if args.as_object().is_none_or(|a| a.len() != argc) {
        return Err(INVALID.into());
    }
    let live = backend.snapshot()?;
    if live.read_only && key == "identify" {
        return Err("The service is read-only and cannot flash a device.".into());
    }
    let (request, message) = change(key, args, &live)?;
    Ok(Change { key: key.to_owned(), args: args.clone(), live, request, message })
}

impl Change {
    pub fn complete(self, backend: &mut dyn Backend, approved: bool) -> Result<Value, String> {
        if !approved {
            return Err("No permission was given. Nothing was changed.".into());
        }
        // A saved scene or curve might change while the user is considering the prompt.
        let now = backend.snapshot()?;
        if self.live.connection != now.connection || self.live.read_only != now.read_only {
            return Err("The service reconnected during confirmation. Review the current devices and try again.".into());
        }
        if self.live.config != now.config || change(&self.key, &self.args, &now)? != (self.request.clone(), self.message.clone()) {
            return Err("Settings changed while awaiting confirmation. Review them before retrying.".into());
        }
        self.apply(backend)
    }

    fn apply(self, backend: &mut dyn Backend) -> Result<Value, String> {
        backend.apply(self.request, self.live.connection)?;
        let mut reply = json!({"accepted":true,"action":self.key,"arguments":self.args,"readOnly":self.live.read_only});
        if self.live.read_only {
            reply["saved"] = json!(true);
            reply["hardwareApplied"] = json!(false);
            reply["message"] = json!("Preference saved. The service monitors devices only.");
        }
        Ok(reply)
    }
}

pub fn parse(words: &[String]) -> Result<(String, Value), String> {
    let (key, args) = match words {
        [] => ("status", json!({})),
        [key] if known(key, false) => (key.as_str(), json!({})),
        [key, pid] if key == "firmware" => ("firmware", json!({"pid":pid})),
        [key, pid, version] if key == "firmware" => ("firmware", json!({"pid":pid,"version":version})),
        [key, mode, rest @ ..] if key == "pairing" && matches!(mode.as_str(), "receiver" | "bluetooth") => {
            ("pairing", json!({"mode":mode, "pids":rest}))
        }
        [key, pids @ ..] if key == "pairing" => ("pairing", json!({"pids":pids})),
        [verb] if verb == "clear-scene" => ("clear_scene", json!({})),
        [verb, id] if verb == "identify" => ("identify", json!({"id":id})),
        [verb, id] if verb == "clear-zone" => ("clear_zone", json!({"id":id})),
        [verb, name, id, effect] if verb == "set" && name == "zone" => ("set_zone", json!({"id":id,"effect":effect})),
        [verb, name, value] if verb == "set" => match name.as_str() {
            "brightness" | "speed" | "lcd-brightness" => {
                let n = value.parse::<u8>().ok().filter(|v| *v <= 100).ok_or("Use 0 to 100.")?;
                return Ok((format!("set_{}", name.replace('-', "_")), json!({"percent":n})));
            }
            "lights" | "reverse" | "fahrenheit" | "lcd" | "lcd-clock24" if matches!(value.as_str(), "on" | "off") => {
                return Ok((format!("set_{}", name.replace('-', "_")), json!({"enabled":value=="on"})));
            }
            "color" => ("set_color", json!({"hex":value})),
            "lcd-face" => ("set_lcd_face", json!({"face":value})),
            "lcd-rotation" => ("set_lcd_rotation", json!({"degrees":value.parse::<u16>().map_err(|_|INVALID)?})),
            "profile" => ("set_profile", json!({"id":value})),
            "scene" => ("set_scene", json!({"id":value})),
            "effect" => ("set_effect", json!({"id":value})),
            _ => return Err("Invalid setting. Run nocuectl --help.".into()),
        },
        _ => return Err("Unknown command. Run nocuectl --help.".into()),
    };
    Ok((key.to_owned(), args))
}
