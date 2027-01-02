// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{ipc::Request, scene::Scene};
use serde_json::{Value, json};
use std::io::Cursor;

#[test]
fn a_closed_output_pipe_is_normal_but_other_write_errors_are_reported() {
    struct Fail(io::ErrorKind);
    impl Write for Fail {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    for compact in [true, false] {
        let result = |kind| written(write_json(Fail(kind), &json!({"ok":true}), compact));
        assert!(result(io::ErrorKind::BrokenPipe).is_ok());
        assert!(result(io::ErrorKind::PermissionDenied).is_err());
    }
}

#[test]
fn a_read_only_service_saves_preferences_without_promising_hardware_changes() {
    struct Monitor(Demo);
    impl Backend for Monitor {
        fn snapshot(&mut self) -> Result<monitor::Snapshot, String> {
            let mut snapshot = self.0.snapshot()?;
            snapshot.read_only = true;
            Ok(snapshot)
        }
        fn apply(&mut self, request: Request, connection: u64) -> Result<(), String> {
            assert!(!matches!(request, Request::Identify { .. }));
            self.0.apply(request, connection)
        }
    }
    let mut monitor = Monitor(Demo::default());
    for key in ["status", "diagnose"] {
        let reply = commands::run(&mut monitor, &Access::Read, key, &json!({})).unwrap();
        assert_eq!(reply["readOnly"], true);
    }
    let reply = commands::run(&mut monitor, &Access::Console, "set_lights", &json!({"enabled":false})).unwrap();
    assert_eq!(reply["saved"], true);
    assert_eq!(reply["hardwareApplied"], false);
    assert!(!monitor.0.0.lighting.enabled);
    let reason = commands::run(&mut monitor, &Access::Console, "identify", &json!({"id":"z0000000000000000"})).unwrap_err();
    assert!(reason.contains("read-only"));
    let demo = commands::run(&mut Demo::default(), &Access::Read, "status", &json!({})).unwrap();
    assert_eq!(demo["readOnly"], false);
}

#[test]
fn profile_approval_names_the_profile_and_its_id() {
    let mut demo = Demo::default();
    demo.0.cooling.profiles.push(nocue_core::config::CoolingProfile { id: "user-3".into(), name: "Night".into(), ..Default::default() });
    let prepared = commands::prepare(&mut demo, "set_profile", &json!({"id":"user-3"})).unwrap();
    assert!(prepared.message.contains("Night (user-3)"));
    let built_in = commands::prepare(&mut demo, "set_profile", &json!({"id":"quiet"})).unwrap();
    assert!(built_in.message.contains("Quiet (quiet)"));
}

fn invoke(s: &mut mcp::Session, b: &mut Demo, access: &Access, method: &str, args: Value) -> Value {
    s.request(b, access, &json!({"jsonrpc":"2.0","id":"r","method":method,"params":args})).unwrap()
}
fn initialized() -> (mcp::Session, Demo) {
    let (mut s, mut b) = (mcp::Session::default(), Demo::default());
    let reply = invoke(
        &mut s,
        &mut b,
        &Access::Read,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"tester","version":"1"}}),
    );
    assert_eq!(reply["result"]["protocolVersion"], "2025-11-25");
    assert!(s.request(&mut b, &Access::Read, &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
    (s, b)
}

#[test]
fn demo_exposes_two_fan_groups_and_a_separate_pump() {
    let status = commands::run(&mut Demo::default(), &Access::Read, "status", &json!({})).unwrap();
    let channels = status["channels"].as_array().unwrap();
    assert_eq!(channels.len(), 7);
    for group in ["Radiator", "Case"] {
        assert_eq!(channels.iter().filter(|c| c["group"] == group).count(), 3);
    }
    assert!(channels.iter().any(|c| c["kind"] == "pump" && c["group"].is_null()));
}

#[test]
fn demo_pairing_shows_both_an_active_and_a_sleeping_peer() {
    let (mut session, mut demo) = initialized();
    let reply = invoke(&mut session, &mut demo, &Access::Read, "tools/call", json!({"name":"nocue_pairing"}));
    let receiver = &reply["result"]["structuredContent"]["pairing"]["receivers"][0];
    assert_eq!(receiver["paired"], true);
    assert_eq!(receiver["slots"][0]["connected"], true);
    assert_eq!(receiver["slots"][1]["connected"], false);
    assert!(!receiver.to_string().contains("receiver:simulated"));
}

#[test]
fn no_access_until_initialized_and_no_implicit_permissions() {
    let (mut s, mut b) = (mcp::Session::default(), Demo::default());
    assert!(invoke(&mut s, &mut b, &Access::Read, "tools/list", json!({})).get("error").is_some());
    let (mut s, mut b) = initialized();
    let list = invoke(&mut s, &mut b, &Access::Read, "tools/list", json!({}));
    let items = list["result"]["tools"].as_array().unwrap();
    assert_eq!(items.len(), 16);
    for item in items {
        assert_eq!(item["annotations"]["readOnlyHint"], true);
        let response = invoke(&mut s, &mut b, &Access::Read, "tools/call", json!({"name":item["name"]}));
        assert_eq!(response["result"]["isError"], false, "{item}");
    }
    let initial = b.0.clone();
    for name in
        ["nocue_set_profile", "nocue_set_brightness", "nocue_clear_scene", "nocue_flash_firmware", "nocue_adjust_fan", "nocue_close_icue"]
    {
        let response = invoke(&mut s, &mut b, &Access::Read, "tools/call", json!({"name":name,"arguments":{"percent":21}}));
        assert_eq!(response["error"]["code"], -32602);
    }
    assert_eq!(b.0, initial);
}

#[test]
fn offline_firmware_lookup_never_connects_or_accepts_actions() {
    struct Offline;
    impl Backend for Offline {
        fn snapshot(&mut self) -> Result<monitor::Snapshot, String> {
            panic!("offline lookup must not open the service")
        }
        fn apply(&mut self, _: Request, _: u64) -> Result<(), String> {
            panic!("firmware tool only reports")
        }
    }
    let (key, args) = commands::parse(&["firmware".into(), "1BAC".into(), "1.6.26".into()]).unwrap();
    let data = commands::run(&mut Offline, &Access::Read, &key, &args).unwrap();
    assert_eq!(data["historicalLvfsRecord"]["observedComparedToRecord"], "equal");
    assert!(data["updateAvailable"].is_null());
    for invalid in [
        json!({"version":"1.6.26"}),
        json!({"pid":1234}),
        json!({"pid":"1BAC","version":null}),
        json!({"pid":"1BAC","pause":true}),
        json!({"pid":"1BAC","version":"1.6.26","flash":true}),
    ] {
        assert!(commands::run(&mut Offline, &Access::Console, "firmware", &invalid).is_err());
    }
}

#[test]
fn stateless_discovery_and_tool_calls_validate_each_envelope() {
    let (mut s, mut b) = (mcp::Session::default(), Demo::default());
    let mut params =
        json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}});
    let discover = invoke(&mut s, &mut b, &Access::Read, "server/discover", params.clone());
    assert_eq!(discover["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(discover["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "noCUE");
    let list = invoke(&mut s, &mut b, &Access::Read, "tools/list", params.clone());
    assert_eq!(list["result"]["resultType"], "complete");
    params["name"] = json!("nocue_status");
    let call = invoke(&mut s, &mut b, &Access::Read, "tools/call", params.clone());
    assert_eq!(call["result"]["structuredContent"]["channels"].as_array().unwrap().len(), 7);
    params["_meta"]["io.modelcontextprotocol/clientCapabilities"] = Value::Null;
    assert_eq!(invoke(&mut s, &mut b, &Access::Read, "tools/call", params.clone())["error"]["code"], -32602);
    params["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2099-01-01");
    assert_eq!(invoke(&mut s, &mut b, &Access::Read, "tools/list", params)["error"]["code"], -32022);
    assert!(invoke(&mut s, &mut b, &Access::Read, "tools/call", json!({"name":"nocue_devices"})).get("error").is_some());
}

#[test]
fn writes_are_exact_and_denial_keeps_the_entire_configuration() {
    let (mut s, mut b) = initialized();
    b.0.scenes.push(Scene { id: "one".into(), name: "Night".into(), ..Default::default() });
    let valid = [
        ("set_profile", json!({"id":"quiet"})),
        ("set_brightness", json!({"percent":15})),
        ("set_effect", json!({"id":"gradient"})),
        ("set_lights", json!({"enabled":false})),
        ("set_scene", json!({"id":"one"})),
        ("clear_scene", json!({})),
    ];
    let allow = Access::Confirm(|_, _| true);
    let deny = Access::Confirm(|_, _| false);
    assert_eq!(commands::tools(allow.writable()).len(), 34);
    for (key, args) in valid {
        let msg = json!({"name":format!("nocue_{key}"),"arguments":args});
        let previous = b.0.clone();
        assert_eq!(invoke(&mut s, &mut b, &deny, "tools/call", msg.clone())["result"]["isError"], true);
        assert_eq!(b.0, previous);
        assert_eq!(invoke(&mut s, &mut b, &allow, "tools/call", msg)["result"]["structuredContent"]["accepted"], true);
        if key == "set_scene" {
            assert_eq!(b.0.scene.id.as_deref(), Some("one"));
        }
    }
    assert_eq!(b.0.cooling.active_profile_id, "quiet");
    assert_eq!(b.0.lighting.brightness, 15);
    assert!(!b.0.lighting.enabled);
    assert!(b.0.scene.id.is_none());
    let saved = b.0.clone();
    for (key, args) in [
        ("set_profile", json!({"id":"fake"})),
        ("set_brightness", json!({"percent":101})),
        ("set_brightness", json!({"percent":-1})),
        ("set_brightness", json!({"percent":"2"})),
        ("set_lights", json!({"enabled":1})),
        ("set_effect", json!({"id":"bad"})),
        ("set_scene", json!({"id":"one","confirmed":true})),
        ("clear_scene", json!({"run":true})),
        ("set_scene", json!({"id":"missing"})),
    ] {
        assert!(commands::run(&mut b, &allow, key, &args).is_err());
    }
    assert_eq!(saved, b.0);
}

#[test]
fn changing_the_target_during_a_prompt_aborts_the_change() {
    struct Changing(Demo);
    impl Backend for Changing {
        fn snapshot(&mut self) -> Result<monitor::Snapshot, String> {
            self.0.0.lighting.brightness = if self.0.0.lighting.brightness == 10 { 20 } else { 10 };
            self.0.snapshot()
        }
        fn apply(&mut self, _: Request, _: u64) -> Result<(), String> {
            panic!("The stale request must not be sent")
        }
    }
    let err =
        commands::run(&mut Changing(Demo::default()), &Access::Confirm(|_, _| true), "set_lights", &json!({"enabled":true})).unwrap_err();
    assert!(err.contains("Settings changed"));
}

#[test]
fn approval_expires_when_the_service_reconnects_with_identical_settings() {
    struct Reconnecting(u64);
    impl Backend for Reconnecting {
        fn snapshot(&mut self) -> Result<monitor::Snapshot, String> {
            let mut snapshot = Demo::default().snapshot()?;
            self.0 += 1;
            snapshot.connection = self.0;
            Ok(snapshot)
        }
        fn apply(&mut self, _: Request, _: u64) -> Result<(), String> {
            panic!("must not apply a request approved for a different connection")
        }
    }
    let err = commands::run(&mut Reconnecting(0), &Access::Confirm(|_, _| true), "set_lights", &json!({"enabled":true})).unwrap_err();
    assert!(err.contains("reconnected"));
}

#[test]
fn invalid_and_oversized_input_does_not_consume_the_next_request() {
    let mut data = Cursor::new(format!("{}\n{{\n{{\"ok\":true}}\r\n", "x".repeat(1024 * 1024)));
    for _ in 0..2 {
        assert!(mcp::next(&mut data).unwrap().unwrap().is_err());
    }
    assert_eq!(mcp::next(&mut data).unwrap().unwrap().unwrap(), json!({"ok":true}));
    assert!(mcp::next(&mut data).unwrap().is_none());
}

#[test]
fn partial_adjustments_are_not_arbitrary_ipc() {
    for arg in ["set brightness 101", "set lights maybe", "set profile quiet extra", "set fan 45", "restore", "flash", "diagnose extra"] {
        let words = arg.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(commands::parse(&words).is_err());
    }
}

#[test]
fn new_controls_require_one_fresh_approval_and_preserve_private_data() {
    use nocue_core::{color::Rgb, config::ScreenFace};
    let (mut s, mut b) = initialized();
    b.0.screen.media_id = Some("personal".into());
    b.0.screens.insert("secret-screen".into(), b.0.screen.clone());
    b.0.screen.primary_sensor_id = "device-secret/sensor".into();
    let screens = b.0.screens.clone();
    let zone = commands::run(&mut b, &Access::Read, "zones", &json!({})).unwrap()["zones"][0]["id"].as_str().unwrap().to_owned();
    for command in [
        "set lcd off",
        "set lcd-face dual",
        "set lcd-brightness 0",
        "set lcd-rotation 270",
        "set lcd-clock24 off",
        "set fahrenheit on",
        "set effect rainbowWave",
        "set speed 67",
        "set reverse on",
        "set color #10a9EE",
        &format!("identify {zone}"),
        &format!("set zone {zone} spinner"),
        &format!("clear-zone {zone}"),
    ] {
        let words = command.split_whitespace().map(String::from).collect::<Vec<_>>();
        let (key, args) = commands::parse(&words).unwrap();
        let msg = json!({"name":format!("nocue_{key}"),"arguments":args});
        let before = b.0.clone();
        assert_eq!(invoke(&mut s, &mut b, &Access::Read, "tools/call", msg.clone())["error"]["code"], -32602);
        assert_eq!(invoke(&mut s, &mut b, &Access::Confirm(|_, _| false), "tools/call", msg.clone())["result"]["isError"], true);
        assert_eq!(b.0, before);
        let response = invoke(&mut s, &mut b, &Access::Confirm(|_, _| true), "tools/call", msg);
        assert_eq!(response["result"]["structuredContent"]["accepted"], true, "{command}: {response}");
        if key == "set_reverse" {
            assert_eq!(b.0.lighting.effect.speed, 67);
            assert!(b.0.lighting.effect.reverse);
        } else if key == "set_zone" {
            assert_eq!(commands::run(&mut b, &Access::Read, "zones", &json!({})).unwrap()["zones"][0]["effect"], "spinner");
        }
    }
    assert!(b.0.general.fahrenheit && !b.0.screen.clock_24_hour && !b.0.screen.enabled);
    assert_eq!((b.0.screen.face, b.0.screen.rotation, b.0.screen.brightness), (ScreenFace::Dual, 270, 0));
    assert_eq!(b.0.screen.media_id.as_deref(), Some("personal"));
    assert_eq!(b.0.screens, screens);
    assert_eq!(b.0.lighting.effect.colors, [Rgb::new(16, 169, 238)]);
    assert!(b.0.lighting.zone_overrides.is_empty());
    for key in ["lcd", "settings", "zones", "profiles"] {
        let result = commands::run(&mut b, &Access::Read, key, &json!({})).unwrap().to_string();
        for forbidden in ["personal", "secret", "simulated", "mediaId"] {
            assert!(!result.contains(forbidden), "{result}");
        }
    }
}

#[test]
fn rules_are_public_without_override_paths_and_invalid_controls_never_prompt() {
    use nocue_core::config::{ChannelRule, CoolingProfile, RuleKind};
    let mut b = Demo::default();
    b.0.cooling.profiles.push(CoolingProfile {
        id: "custom".into(),
        name: "Custom".into(),
        pump: ChannelRule { kind: RuleKind::Curve, sensor_id: "private/pump".into(), ..Default::default() },
        fans: ChannelRule { kind: RuleKind::Rpm, target_rpm: Some(1200), ..Default::default() },
        overrides: [("private/fan".into(), ChannelRule::default())].into(),
        ..Default::default()
    });
    let rows = commands::run(&mut b, &Access::Read, "profiles", &json!({})).unwrap();
    assert!(!rows.to_string().contains("private"));
    let custom = rows["profiles"].as_array().unwrap().last().unwrap();
    assert_eq!(custom["fans"]["targetRpm"], 1200);
    assert_eq!(custom["overrides"], 1);
    let original = b.0.clone();
    for (key, args) in [
        ("set_lcd", json!({"enabled":1})),
        ("set_lcd_face", json!({"face":"image"})),
        ("set_lcd_face", json!({"face":"design"})),
        ("set_lcd_rotation", json!({"degrees":360})),
        ("set_lcd_rotation", json!({"degrees":65536})),
        ("set_lcd_brightness", json!({"percent":101})),
        ("set_lcd_clock24", json!({"enabled":true,"command":"anything"})),
        ("set_speed", json!({"percent":5})),
        ("set_reverse", json!({"enabled":true})),
        ("set_color", json!({"hex":"#+12345"})),
        ("set_fahrenheit", json!({"enabled":"true"})),
        ("set_zone", json!({"id":"simulated/ring","effect":"static"})),
        ("identify", json!({"id":"simulated/ring"})),
        ("clear_zone", json!({"id":"z0000000000000000"})),
        ("set_zone", json!({"id":"z0000000000000000"})),
    ] {
        assert!(commands::run(&mut b, &Access::Confirm(|_, _| panic!("must not prompt")), key, &args).is_err(), "{key} {args}");
    }
    assert_eq!(b.0, original);
}

#[test]
fn disappearing_device_or_consent_change_cancels_an_approval() {
    struct Unavailable(Demo, bool);
    impl Backend for Unavailable {
        fn snapshot(&mut self) -> Result<monitor::Snapshot, String> {
            let mut live = self.0.snapshot()?;
            std::sync::Arc::make_mut(&mut live.state).devices[0].needs_consent = self.1;
            self.1 = true;
            Ok(live)
        }
        fn apply(&mut self, _: Request, _: u64) -> Result<(), String> {
            panic!("must not send a stale request")
        }
    }
    let mut b = Demo::default();
    let id = commands::run(&mut b, &Access::Read, "zones", &json!({})).unwrap()["zones"][0]["id"].clone();
    assert!(commands::run(&mut Unavailable(b, false), &Access::Confirm(|_, _| true), "identify", &json!({"id":id})).is_err());
}

#[test]
fn zone_targets_are_unique_and_bound_to_the_current_strip_length() {
    use nocue_engine::public::controls::{ZoneAction, zones};
    let live = Demo::default().snapshot().unwrap();
    let state = &live.state;
    let id = zones(state, &live.config)[0]["id"].clone();
    let valid: ZoneAction = serde_json::from_value(json!({"id":id,"action":"identify"})).unwrap();
    assert!(valid.resolve(state, &live.config).is_some());
    for bad in [
        json!({"id":id,"action":"identify","effect":"off"}),
        json!({"id":id,"action":"set","effect":"bogus"}),
        json!({"id":id,"action":"set","effect":"off","device":"raw"}),
        json!({"id":id,"action":"inherit","extra":true}),
    ] {
        assert!(serde_json::from_value::<ZoneAction>(bad).is_err());
    }
    let mut changed = state.as_ref().clone();
    changed.devices[0].zones[0].count += 1;
    assert!(valid.resolve(&changed, &live.config).is_none());
    let mut duplicated = state.as_ref().clone();
    duplicated.devices.push(duplicated.devices[0].clone());
    assert!(valid.resolve(&duplicated, &live.config).is_none());
}

#[test]
fn changing_one_zone_never_drops_another_override_or_overwrites_its_colour() {
    use nocue_core::{color::Rgb, config::EffectSettings};
    let mut b = Demo::default();
    let id = commands::run(&mut b, &Access::Read, "zones", &json!({})).unwrap()["zones"][0]["id"].clone();
    let custom = EffectSettings { colors: vec![Rgb::new(7, 11, 83)], ..Default::default() };
    for n in 0..500 {
        b.0.lighting.zone_overrides.insert(format!("device/{n}"), custom.clone());
    }
    let old = b.0.clone();
    let args = json!({"id":id,"effect":"static"});
    assert!(commands::run(&mut b, &Access::Console, "set_zone", &args).is_err());
    assert_eq!(b.0, old);
    b.0.lighting.zone_overrides.remove("device/0");
    b.0.lighting.zone_overrides.insert("simulated/ring".into(), custom);
    let original = b.0.clone();
    commands::run(&mut b, &Access::Console, "set_zone", &args).unwrap();
    assert_eq!(b.0, original);
    commands::run(&mut b, &Access::Console, "clear_zone", &json!({"id":id})).unwrap();
    assert_eq!(b.0.lighting.zone_overrides.len(), 499);
}
