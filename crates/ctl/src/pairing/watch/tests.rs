// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::{
    monitor::{Demo, Snapshot},
    pairing::tests::radio,
};
use nocue_core::{firmware::FirmwareTarget, ipc::Request, sensor::SensorKind};
use nocue_core::{
    pairing::{
        model,
        watch::{CHANGED, CURRENT, TIMEOUT},
    },
    state::{CoolingStatus, SystemState},
};
use std::cell::Cell;

const DEVICE: &str = "receiver:PRIVATE";
const V1: &str = "SLIPSTREAM receiver";
const V2: &str = "SLIPSTREAM V2 receiver";

fn report(name: &str, samples: &[(&str, f64)]) -> SystemState {
    let mut state = radio(DEVICE, samples);
    state.devices[0].name = name.into();
    state
}

fn state(s: SystemState) -> ServiceEvent {
    ServiceEvent::State(Arc::new(s))
}

fn empty() -> ServiceEvent {
    state(report(V1, &[("radio.paired", 0.0)]))
}

fn stage(connected: bool, verified: Option<bool>) -> ServiceEvent {
    let mut fields = vec![("radio.paired", 1.0), ("radio.1.2B02", f64::from(connected))];
    if let Some(verified) = verified {
        fields.push(("radio.new.1.2B02", f64::from(verified)));
    }
    state(report(V1, &fields))
}

fn script(pid: &str, frames: impl IntoIterator<Item = (u64, ServiceEvent)>) -> (Result<Value, &'static str>, String) {
    let target = parse(&[pid.into()]).unwrap();
    let clock = Cell::new(Duration::ZERO);
    let mut frames = frames.into_iter();
    let next = |until: Duration| {
        let next = frames.next().map(|(at, frame)| (Duration::from_secs(at), frame)).filter(|(at, _)| *at <= until);
        clock.set(next.as_ref().map_or(until, |(at, _)| *at));
        next
    };
    let mut out = Vec::new();
    let result = follow(&target, next, || clock.get(), &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("PRIVATE") && !format!("{result:?}").contains("PRIVATE"));
    (result, text)
}

#[test]
fn all_shortcuts_require_two_baselines_then_a_new_online_confirmation() {
    for (pid, family, slot) in [("2B02", V1, 1), ("2B0F", V2, 3), ("2B21", V2, 7)] {
        let peer = format!("radio.{slot}.{pid}");
        let flag = format!("radio.new.{slot}.{pid}");
        let vacant = || state(report(family, &[("radio.paired", 0.0)]));
        let sample = |connected, verified| state(report(family, &[("radio.paired", 1.0), (&flag, verified), (&peer, connected)]));
        let (result, text) = script(
            &pid.to_ascii_lowercase(),
            [
                (0, ServiceEvent::Connected),
                (0, vacant()),
                (1, vacant()),
                (2, vacant()),
                (5, sample(1.0, 0.0)),
                (6, sample(0.0, 0.0)),
                (9, sample(0.0, 1.0)),
                (12, sample(1.0, 1.0)),
            ],
        );
        let model = model(usb_id(pid).unwrap()).unwrap();
        assert_eq!(
            result.unwrap(),
            json!({"pairing":{
                "source":"watch","model":model.name,"pid":pid,"slot":slot,"connected":true,"association":"confirmed"
            }})
        );
        assert!(text.contains(model.name) && text.contains("Fn + Delete") && text.contains("observed"));
        assert_eq!(text.matches("Fn + Delete").count(), 1);
    }
}

#[test]
fn a_wake_or_previous_pairing_can_never_be_a_new_success() {
    let asleep = || stage(false, None);
    let awake = || stage(true, None);
    let observed = || stage(true, Some(false));
    let confirmed = || stage(true, Some(true));
    for initial in [observed(), confirmed(), awake()] {
        let (result, text) = script("2B02", [(0, initial), (1, confirmed())]);
        assert_eq!(result, Err(CURRENT));
        assert!(text.is_empty());
    }
    let (result, text) = script("2B02", [(0, empty()), (1, observed())]);
    assert_eq!(result, Err(CHANGED));
    assert!(text.is_empty());
    assert_eq!(script("2B02", [(0, asleep()), (1, asleep()), (2, awake())]).0, Err(CURRENT));
    assert_eq!(script("2B02", [(0, empty()), (1, empty()), (2, confirmed())]).0, Err(CHANGED));
    let result = script("2B02", [(0, asleep()), (1, asleep()), (2, observed()), (3, confirmed())]).0;
    assert_eq!(result.unwrap()["pairing"]["association"], "confirmed");
}

#[test]
fn watch_stops_on_receiver_changes_or_ambiguity_even_if_the_next_frame_looks_good() {
    let initial = || report(V1, &[("radio.paired", 0.0)]);
    let mut extra = initial();
    extra.devices.push(extra.devices[0].clone());
    let mut blocked = initial();
    blocked.cooling = CoolingStatus::Blocked;
    let mut bad = initial();
    bad.devices[0].problem = Some("PRIVATE".into());
    let mut wrong = initial();
    wrong.sensors[0].kind = SensorKind::Battery;
    let mut stale = initial();
    stale.values.clear();
    let mut lost = initial();
    lost.devices[0].connected = false;
    let mut firmware = initial();
    firmware.firmware.paused = Some(FirmwareTarget { id: "PRIVATE".into(), pid: 1, version: "old".into() });
    let mut switched = radio("receiver:PRIVATE2", &[("radio.paired", 1.0), ("radio.1.2B02", 1.0), ("radio.new.1.2B02", 1.0)]);
    switched.devices[0].name = V1.into();
    for frame in [
        extra,
        blocked,
        bad,
        wrong,
        stale,
        lost,
        firmware,
        switched,
        initial(),
        report(V2, &[("radio.paired", 0.0)]),
        report(V1, &[("radio.readable", 0.0)]),
        report(V1, &[("radio.paired", 1.0), ("radio.1.2B02", 1.0), ("radio.new.1.2B02", 2.0)]),
        report(V1, &[("radio.paired", 1.0), ("radio.1.2B02", 1.0), ("radio.new.1.2B02", 1.0), ("radio.new.1.2B02", 1.0)]),
        report(V1, &[("radio.paired", 1.0), ("radio.2.2B02", 1.0), ("radio.new.2.2B02", 1.0)]),
        report(V1, &[("radio.paired", 1.0), ("radio.1.2B0F", 1.0), ("radio.new.1.2B0F", 1.0)]),
        report(V1, &[("radio.paired", 1.0), ("radio.1.2B02", 1.0), ("radio.new.2.2B02", 1.0)]),
        report(V1, &[("radio.paired", 1.0), ("radio.1.2B02", 1.0), ("radio.new.1.2B02", 1.0), ("radio.2.unknown", 1.0)]),
    ] {
        let result =
            script("2B02", [(0, empty()), (1, empty()), (2, stage(true, Some(false))), (3, state(frame)), (4, stage(true, Some(true)))]).0;
        assert!(result.is_err());
    }
}

#[test]
fn deadlines_disconnections_and_missed_frames_fail_closed() {
    for event in [ServiceEvent::Disconnected, ServiceEvent::Connected, ServiceEvent::VersionMismatch] {
        assert_eq!(script("2B02", [(0, empty()), (1, empty()), (2, event)]).0, Err(LOST));
    }
    assert_eq!(script("2B02", [(0, empty())]).0, Err(LOST));
    assert_eq!(script("2B02", [(0, empty()), (1, empty()), (1, stage(true, Some(false)))]).0, Err(LOST));
    assert_eq!(script("2B02", [(0, empty()), (1, empty()), (6, stage(true, Some(false)))]).0, Err(LOST));
    let stream = (0..=121).map(|n| (n, if n < 2 { empty() } else { stage(true, Some(n == 121)) }));
    assert_eq!(script("2B02", stream).0, Err(TIMEOUT));
}

#[test]
fn bad_requests_and_demo_cannot_start_a_watch_and_overflow_aborts_it() {
    struct Flood;
    impl Backend for Flood {
        fn snapshot(&mut self) -> Result<Snapshot, String> {
            panic!("never poll the cache")
        }
        fn apply(&mut self, _: Request, _: u64) -> Result<(), String> {
            panic!("no device commands")
        }
        fn subscribe(&mut self, send: Box<dyn Fn(ServiceEvent) + Send + Sync>) -> Result<(), String> {
            for _ in 0..16 {
                send(empty());
            }
            Ok(())
        }
    }
    let mut out = Vec::new();
    for args in ["", "2B10", "1B98", "2B02 2B0F", "2B02 PRIVATE", "2B02/PRIVATE", "2B02\n"] {
        let words = args.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert_eq!(run(&mut Flood, &words, &mut out).unwrap_err(), USAGE);
    }
    assert_eq!(run(&mut Flood, &["2B02".into()], &mut out).unwrap_err(), LOST);
    assert!(run(&mut Demo::default(), &["2B02".into()], &mut out).is_err());
    assert!(out.is_empty());
}
