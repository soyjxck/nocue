// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{ipc::Request, scene::Scene};
use serde_json::{Value, json};
use std::io::Cursor;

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
fn no_access_until_initialized_and_no_implicit_permissions() {
    let (mut s, mut b) = (mcp::Session::default(), Demo::default());
    assert!(invoke(&mut s, &mut b, &Access::Read, "tools/list", json!({})).get("error").is_some());
    let (mut s, mut b) = initialized();
    let list = invoke(&mut s, &mut b, &Access::Read, "tools/list", json!({}));
    let items = list["result"]["tools"].as_array().unwrap();
    assert_eq!(items.len(), 9);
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
    let allow = Access::Confirm(|_| true);
    let deny = Access::Confirm(|_| false);
    assert_eq!(commands::tools(allow.writable()).len(), 15);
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
        fn apply(&mut self, _: Request) -> Result<(), String> {
            panic!("The stale request must not be sent")
        }
    }
    let err =
        commands::run(&mut Changing(Demo::default()), &Access::Confirm(|_| true), "set_lights", &json!({"enabled":true})).unwrap_err();
    assert!(err.contains("Settings changed"));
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
