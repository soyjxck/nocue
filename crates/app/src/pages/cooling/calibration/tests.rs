// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{
    config::{FanGroup, NoCueConfig},
    ipc::{Request, Response},
    state::Alert,
};

fn fan(device: &str, index: u8, duty: u8, rpm: u16) -> ChannelState {
    ChannelState {
        device_id: device.into(),
        index,
        key: index.to_string(),
        kind: ChannelKind::Fan,
        name: format!("Fan {index}"),
        rpm: Some(rpm),
        duty: Some(duty),
        target: Some(duty),
        follows: None,
    }
}

fn report(channels: Vec<ChannelState>) -> SystemState {
    SystemState { cooling: CoolingStatus::Normal, channels, ..Default::default() }
}

fn feed(calibration: &mut Calibration, state: &SystemState, from: u64, to: u64) {
    let event = ServiceEvent::State(state.clone().into());
    for at in from..=to {
        calibration.hear(&event, Duration::from_secs(at));
    }
}

#[test]
fn startup_repeated_reports_and_lagging_readback_do_not_count() {
    let mut c = Calibration::default();
    let mut state = report(vec![fan("a", 1, 40, 900)]);
    feed(&mut c, &state, 0, 6);
    for _ in 0..30 {
        feed(&mut c, &state, 6, 6);
    }
    assert!(c.fans["a/1"].curve().is_empty());
    feed(&mut c, &state, 7, 7);
    assert_eq!(c.fans["a/1"].curve(), [Point { duty: 40, rpm: 900 }]);
    state.channels[0].target = Some(90);
    state.channels[0].rpm = Some(1900);
    feed(&mut c, &state, 8, 30);
    assert_eq!(c.fans["a/1"].curve(), [Point { duty: 40, rpm: 900 }]);
}

#[test]
fn never_learn_targets_missing_values_zero_rpm_bad_duties_or_pumps() {
    let mut channels = vec![
        fan("a", 1, 35, 0),
        fan("a", 2, 0, 500),
        fan("a", 3, 101, 900),
        fan("a", 4, 40, 800),
        fan("a", 5, 50, 900),
        fan("a", 6, 50, 2000),
    ];
    channels[3].rpm = None;
    channels[4].duty = None;
    channels[5].kind = ChannelKind::Pump;
    let mut c = Calibration::default();
    feed(&mut c, &report(channels), 0, 30);
    assert_eq!(c.fans.len(), 5);
    assert!(c.fans.values().all(|fan| fan.curve().is_empty()));
}

#[test]
fn a_single_tachometer_spike_does_not_skew_the_median_but_unsteady_speeds_are_rejected() {
    let mut c = Calibration::default();
    for (t, rpm) in [980, 995, 1000, 1010, 990, 1000, 9999, 1010, 1000, 990].into_iter().enumerate() {
        let second = t as u64;
        feed(&mut c, &report(vec![fan("a", 1, 50, rpm)]), second, second);
    }
    assert_eq!(c.fans["a/1"].curve(), [Point { duty: 50, rpm: 1000 }]);
    feed(&mut c, &report(vec![fan("a", 1, 50, 1500)]), 10, 11);
    assert!(c.fans["a/1"].curve().is_empty());
}

#[test]
fn the_same_port_on_another_controller_is_separate_and_replugging_starts_over() {
    let mut c = Calibration::default();
    let state = report(vec![fan("a", 1, 40, 900), fan("b", 1, 40, 1100)]);
    feed(&mut c, &state, 0, 8);
    assert_eq!(estimate(&c.fans["a/1"].curve(), 40), Some(900));
    assert_eq!(estimate(&c.fans["b/1"].curve(), 40), Some(1100));
    feed(&mut c, &report(vec![fan("b", 1, 40, 1100)]), 9, 9);
    feed(&mut c, &state, 10, 10);
    assert!(c.fans["a/1"].curve().is_empty());
    assert_eq!(estimate(&c.fans["b/1"].curve(), 40), Some(1100));
    feed(&mut c, &state, 15, 15);
    assert!(c.fans["b/1"].curve().is_empty(), "reports went stale");
    c.hear(&ServiceEvent::Disconnected, Duration::from_secs(17));
    assert!(c.fans.is_empty());
}

#[test]
fn rpm_estimates_remain_within_close_observed_points() {
    let points = [Point { duty: 30, rpm: 650 }, Point { duty: 40, rpm: 955 }, Point { duty: 60, rpm: 1300 }, Point { duty: 65, rpm: 1275 }];
    assert_eq!(estimate(&points, 30), Some(650));
    assert_eq!(estimate(&points, 35), Some(803));
    assert_eq!(estimate(&points, 65), Some(1275));
    for duty in [0, 29, 50, 61, 66, 100] {
        assert_eq!(estimate(&points, duty), None);
    }
}

#[test]
fn warnings_failures_and_handover_pause_calibration() {
    let mut state = report(vec![fan("a", 1, 50, 1000)]);
    let mut c = Calibration::default();
    feed(&mut c, &state, 0, 9);
    state.alerts.push(Alert::new("pump", AlertLevel::Warning, "Check Home."));
    feed(&mut c, &state, 10, 16);
    assert!(c.fans.is_empty());
    state.alerts.clear();
    for status in [CoolingStatus::Blocked, CoolingStatus::Critical, CoolingStatus::Failsafe, CoolingStatus::Disconnected] {
        state.cooling = status;
        feed(&mut c, &state, 17, 25);
        assert!(c.fans.is_empty());
        assert!(advice_for(Some(&state), Some(30.0), 52.0, false).is_some());
    }
    state.cooling = CoolingStatus::Normal;
    assert!(advice_for(Some(&state), Some(30.0), 52.0, false).is_none());
    assert!(advice_for(Some(&state), Some(49.0), 52.0, true).unwrap().contains("°F"));
    assert!(advice_for(None, None, 52.0, false).is_some());
}

#[test]
fn old_speeds_expire_and_memory_is_bounded() {
    let mut c = Calibration::default();
    feed(&mut c, &report(vec![fan("a", 1, 40, 800)]), 0, 10);
    feed(&mut c, &report(vec![fan("a", 1, 60, 1400)]), 11, 1810);
    assert_eq!(c.fans["a/1"].curve(), [Point { duty: 60, rpm: 1400 }]);
    assert_eq!(c.fans["a/1"].levels[&60].len(), 9);
    let state = report((1..=200).map(|i| fan("a", i, 45, 900)).collect());
    feed(&mut c, &state, 1811, 1811);
    assert_eq!(c.fans.len(), MAX_FANS);
}

#[test]
fn the_selected_group_shows_only_its_own_fans_with_estimates_and_low_speed_advice() {
    let mut session = Session::new(Duration::ZERO);
    session.on_event(ServiceEvent::Connected, Duration::ZERO);
    let groups = vec![
        FanGroup {
            name: "Radiator".into(),
            id: "radiator".into(),
            fans: (1..=3).map(|i| format!("a/{i}")).collect(),
            ..Default::default()
        },
        FanGroup { name: "Case".into(), id: "case".into(), fans: (4..=6).map(|i| format!("a/{i}")).collect(), ..Default::default() },
    ];
    let config = NoCueConfig { groups, ..Default::default() };
    for (ticket, request) in session.poll(Duration::ZERO) {
        if matches!(request, Request::Config) {
            session.on_answer(ticket, Ok(Response::Config(config.clone())), Duration::ZERO);
        }
    }
    let mut c = Calibration::default();
    let at = |duty, rpm| report((1..=6).map(|i| fan("a", i, duty, rpm)).collect());
    feed(&mut c, &at(30, 700), 0, 8);
    let state = at(40, 900);
    feed(&mut c, &state, 9, 17);
    session.on_event(ServiceEvent::State(state.clone().into()), Duration::from_secs(17));
    let case: Vec<_> = state.channels.iter().skip(3).collect();
    let (_, rows) = c.describe(&session, &case, Some(35), 52.0);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.name.contains("Case") && r.estimate.contains("800 RPM")));
    let (tip, rows) = c.describe(&session, &case, Some(20), 52.0);
    assert!(tip.contains("below"));
    assert!(rows.iter().all(|r| r.estimate.contains("no estimate")));
    assert!(session.poll(Duration::from_secs(17)).is_empty(), "calibration never writes to the service");
}
