// SPDX-License-Identifier: GPL-3.0-or-later
//! Exercise the handler in memory. No service, pipe client, worker or simulated PC is started.
use super::*;
use nocue_core::{firmware::FirmwareTarget, ipc::Adjustment, key::KeyNews, sensor::ids};

const FIXTURE: &str = include_str!("../../tests/replay.json");

#[cfg(windows)]
#[test]
fn reject_non_file_paths_lexically_without_opening_anything() {
    for path in [r"\\.\pipe\some-name", r"\\?\GLOBALROOT\Device\example", r"\\host\folder\file", "COM1.json", "lpt²", "NUL", "file:other"]
    {
        assert!(!file_path(Path::new(path)));
    }
    for path in [r"F:\Data\report.json", "example.json", r"tests\community.json"] {
        assert!(file_path(Path::new(path)));
    }
}

#[test]
fn requires_an_explicit_isolated_pipe_and_one_report() {
    let parse = |args: &[&str], name: &str| options(args.iter().map(OsString::from), name);
    let name = "noCUE.Fake.Replay1";
    assert_eq!(parse(&["report.json"], name), Ok(("report.json".into(), None)));
    assert_eq!(parse(&["example file", "15"], name), Ok(("example file".into(), Some(Duration::from_secs(15)))));
    for invalid in ["", "noCUE.Service", "noCUE.Fake", "noCUE.Fake.", "noCUE.Fake.1.2", r"noCUE.Fake.a\other", "noCUE.Fake.à"] {
        assert_eq!(parse(&["report.json"], invalid), Err(PIPE));
    }
    assert_eq!(parse(&["report.json"], &format!("noCUE.Fake.{}", "x".repeat(65))), Err(PIPE));
    for invalid in [&[][..], &[""], &["--replay"], &["one", "two"], &["one", "0"], &["one", "-1"], &["one", "5", "extra"]] {
        assert_eq!(parse(invalid, name), Err(USAGE));
    }
}

#[test]
fn report_is_a_single_static_observation_with_no_permissions() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/replay.json");
    let replay = Replay::load(&source).unwrap();
    let state = replay.state();
    assert_eq!(state.devices.len(), 1);
    assert_eq!(state.devices[0].name, "Replay 0C32");
    assert!(!state.devices[0].is_tested);
    assert_eq!(state.devices[0].zones[0].count, 12);
    assert_eq!(state.channels.len(), 2);
    assert_eq!(state.channels[0].rpm, Some(2350));
    assert_eq!(state.values.get(ids::COOLANT), Some(&33.25));
    assert!(state.firmware.is_empty());
    assert!(state.alerts.iter().any(|a| a.code == "offline-replay"));
    assert!(Arc::ptr_eq(&state, &replay.state()));
    assert_eq!(replay.handle(Request::ListMedia, None), (Response::Media(vec![]), None));
    assert_eq!(replay.handle(Request::Config, None), (Response::Config(NoCueConfig::default()), None));
    assert!(matches!(replay.handle(Request::Info, None), (Response::Info(info), None) if !info.memory_driver_installed));
    let (Response::Text(diagnostics), None) = replay.handle(Request::Diagnostics, None) else { panic!("missing offline status") };
    assert!(diagnostics.contains(NOTICE));
    assert!(diagnostics.contains(r#""verified":false"#));
    assert!(diagnostics.contains("simulation"));
    assert!(!diagnostics.contains("replay.json"));
}

#[test]
fn malformed_or_oversized_data_cannot_start_a_replay() {
    assert!(Replay::read(&b"{}"[..]).is_err());
    assert!(Replay::read(FIXTURE.replace("noCUE report 1", "noCUE observations 1").as_bytes()).is_err());
    assert!(Replay::read(FIXTURE.replace("33.25", "200").as_bytes()).is_err());
    assert!(Replay::read(FIXTURE.replace("\"keys\": 0", "\"keys\": 0, \"serial\": \"private\"").as_bytes()).is_err());
    let mut data = FIXTURE.as_bytes().to_vec();
    data.resize(MAX_REPORT, b' ');
    assert!(Replay::read(data.as_slice()).is_ok());
    data.push(b' ');
    assert!(Replay::read(data.as_slice()).is_err());
    assert!(Replay::load(Path::new(env!("CARGO_MANIFEST_DIR"))).is_err());
}

#[test]
fn only_reads_are_accepted_even_with_a_session_or_attached_data() {
    let replay = Replay::read(FIXTURE.as_bytes()).unwrap();
    let state = replay.state();
    let config = replay.config();
    let target = FirmwareTarget { id: "mouse:TEST".into(), pid: 0x1BAC, version: "1.6.26".into() };
    for request in [
        Request::SetCooling(Default::default()),
        Request::SetLighting(Default::default()),
        Request::Adjust(Adjustment::Lights(false)),
        Request::SetScreen(Default::default()),
        Request::SetScreenOf { device_id: "replay".into(), config: None },
        Request::SetDevice { device_id: "replay".into(), config: None },
        Request::SetGeneral(Default::default()),
        Request::SetGroups(vec![]),
        Request::SetScenes(vec![]),
        Request::ChooseScene(None),
        Request::Restore(Default::default()),
        Request::RestoreIfUnchanged(Default::default()),
        Request::AddMedia { name: "sample".into() },
        Request::GetMedia { id: "sample".into() },
        Request::DeleteMedia { id: "sample".into() },
        Request::DiscardMedia { id: "sample".into() },
        Request::Identify { zone: "replay/zone0".into() },
        Request::CalibrateFan { fan: Some("replay/1".into()) },
        Request::StreamZone { device_id: "replay".into(), zone: "zone0".into(), pixels: vec![] },
        Request::CloseIcue,
        Request::PauseFirmware(target.clone()),
        Request::ResumeFirmware(target.clone()),
        Request::ClearFirmwarePause(target),
        Request::Hands(Default::default()),
        Request::Cued(vec!["scene".into()]),
    ] {
        assert_eq!(replay.handle_from(Some(1), request, None), (Response::Error(NOTICE.into()), None));
    }
    for request in [Request::Config, Request::AddMedia { name: "sample".into() }] {
        assert_eq!(replay.handle(request, Some(vec![1])), (Response::Error(NOTICE.into()), None));
    }
    assert!(Arc::ptr_eq(&state, &replay.state()));
    assert!(Arc::ptr_eq(&config, &replay.config()));
}

#[test]
fn pipe_subscriptions_do_not_keep_a_client_or_emit_keys() {
    struct App;
    impl Hands for App {
        fn session(&self) -> u32 {
            1
        }
        fn tell(&self, _: &KeyNews) -> bool {
            panic!("replay may not send a key")
        }
        fn is_there(&self) -> bool {
            true
        }
    }
    let replay = Replay::read(FIXTURE.as_bytes()).unwrap();
    let app = Arc::new(App);
    replay.lend(app.clone(), Default::default());
    replay.cued(app.clone(), vec!["scene".into()]);
    assert_eq!(Arc::strong_count(&app), 1);
    assert!(replay.state().scenes.is_empty());
}
