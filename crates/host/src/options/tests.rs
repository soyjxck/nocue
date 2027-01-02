// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::{ms, time::Clock};
use nocue_core::{
    device::{DeviceError, DeviceIdentity, DeviceResult},
    option::OptionKind,
    store::NoLog,
};
use std::sync::{Arc, Mutex};

struct Mouse {
    identity: DeviceIdentity,
    options: Mutex<Vec<DeviceOption>>,
    calls: Mutex<Vec<(String, OptionValue)>>,
    refused: Mutex<Vec<String>>,
}

fn option(id: &str) -> DeviceOption {
    DeviceOption {
        id: id.into(),
        name: id.into(),
        group: String::new(),
        kind: OptionKind::Number { min: 0, max: 8000, step: 1, unit: String::new() },
        value: OptionValue::Number(800),
        usual: OptionValue::Number(800),
        is_kept: true,
        reopens: false,
    }
}

impl Mouse {
    fn new(ids: &[&str], refused: &[&str]) -> Self {
        Self {
            identity: DeviceIdentity { id: "mouse:one".into(), name: "Mouse".into(), firmware: None, is_tested: true },
            options: Mutex::new(ids.iter().map(|id| option(id)).collect()),
            calls: Mutex::default(),
            refused: Mutex::new(refused.iter().map(|id| id.to_string()).collect()),
        }
    }
    fn follow(&self, tracker: &mut Tracker, wanted: &Options, at: u64) -> Option<Change> {
        tracker.follow(self, wanted.clone(), ms(at), &Limit::time_only(SECOND))
    }
    fn count(&self, id: &str) -> usize {
        lock(&self.calls).iter().filter(|(called, _)| called == id).count()
    }
}

impl Device for Mouse {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn close(&self) {}
    fn options(&self) -> Vec<DeviceOption> {
        lock(&self.options).clone()
    }
    fn set_option(&self, id: &str, value: &OptionValue, _: &Limit) -> DeviceResult<()> {
        lock(&self.calls).push((id.into(), value.clone()));
        if lock(&self.refused).iter().any(|s| s == id) {
            return Err(DeviceError::not_allowed("Wake the mouse."));
        }
        let mut options = lock(&self.options);
        let setting = options.iter_mut().find(|o| o.id == id).unwrap();
        setting.value = value.clone();
        Ok(())
    }
}

fn dpi(n: i32) -> Options {
    [("dpi".into(), OptionValue::Number(n))].into()
}

#[test]
fn only_the_failed_option_retries_and_edits_to_another_option_do_not_bypass_the_delay() {
    let mouse = Mouse::new(&["dpi", "brightness"], &["dpi"]);
    let mut tracker = Tracker::default();
    let mut wanted = dpi(1600);
    wanted.insert("brightness".into(), OptionValue::Number(40));
    let change = mouse.follow(&mut tracker, &wanted, 0).unwrap();
    assert_eq!(change.problems.len(), 1);
    assert!(tracker.problem().is_some_and(|problem| problem.contains("Wake the mouse.")));
    wanted.insert("brightness".into(), OptionValue::Number(50));
    mouse.follow(&mut tracker, &wanted, 500).unwrap();
    assert_eq!((mouse.count("dpi"), mouse.count("brightness")), (1, 2));
    lock(&mouse.refused).clear();
    assert!(mouse.follow(&mut tracker, &wanted, 29_999).is_none());
    assert!(mouse.follow(&mut tracker, &wanted, 30_000).unwrap().problems.is_empty());
    assert!(tracker.problem().is_none());
    assert!(mouse.follow(&mut tracker, &wanted, 600_000).is_none());
    assert_eq!((mouse.count("dpi"), mouse.count("brightness")), (2, 2));
}

#[test]
fn a_lost_confirmation_and_a_new_edit_do_not_repeat_old_writes() {
    let mouse = Mouse::new(&["dpi"], &["dpi"]);
    let mut tracker = Tracker::default();
    mouse.follow(&mut tracker, &dpi(1600), 0).unwrap();
    lock(&mouse.options)[0].value = OptionValue::Number(1600);
    mouse.follow(&mut tracker, &dpi(1600), 30_000).unwrap();
    assert_eq!(mouse.count("dpi"), 1);
    assert!(tracker.problem().is_none());
    mouse.follow(&mut tracker, &dpi(2400), 31_000).unwrap();
    lock(&mouse.refused).clear();
    mouse.follow(&mut tracker, &dpi(3200), 31_001).unwrap();
    assert!(mouse.follow(&mut tracker, &dpi(3200), 61_000).is_none());
    assert_eq!(mouse.options()[0].value, OptionValue::Number(3200));
    assert_eq!(mouse.count("dpi"), 3);
}

#[test]
fn the_write_budget_is_finite_and_a_one_off_action_is_never_replayed() {
    let ids = ["dpi", "surface.calibration", "scuf.control", "nexus.touch"];
    let mouse = Mouse::new(&ids, &ids);
    let wanted = ids.map(|id| (id.into(), OptionValue::Number(42))).into();
    let mut tracker = Tracker::default();
    for at in [0, 30_000, 90_000, 210_000] {
        assert!(!mouse.follow(&mut tracker, &wanted, at).unwrap().problems.is_empty());
        assert!(mouse.follow(&mut tracker, &wanted, at + 29_999).is_none());
    }
    assert!(mouse.follow(&mut tracker, &wanted, u64::MAX).is_none());
    assert_eq!(ids.map(|id| mouse.count(id)), [4, 1, 1, 1]);
    assert!(tracker.problem().is_some());
}

#[test]
fn a_temporarily_missing_option_and_a_removed_setting_both_become_due() {
    let mouse = Mouse::new(&[], &[]);
    let mut tracker = Tracker::default();
    mouse.follow(&mut tracker, &dpi(1600), 0).unwrap();
    lock(&mouse.options).push(option("dpi"));
    assert!(mouse.follow(&mut tracker, &dpi(1600), 999).is_none());
    mouse.follow(&mut tracker, &dpi(1600), 1000).unwrap();
    assert_eq!(mouse.options()[0].value, OptionValue::Number(1600));
    lock(&mouse.refused).push("dpi".into());
    mouse.follow(&mut tracker, &Options::new(), 1500).unwrap();
    lock(&mouse.refused).clear();
    mouse.follow(&mut tracker, &Options::new(), 31_500).unwrap();
    assert_eq!(mouse.options()[0].value, OptionValue::Number(800));
}

#[test]
fn a_long_sleep_waits_for_the_option_to_reappear_without_polling_forever() {
    let hub = Hub::new(Clock::manual(), Arc::new(NoLog), Default::default());
    let mouse = Mouse::new(&[], &[]);
    let mut tracker = Tracker::default();
    for cycle in 0..9 {
        mouse.follow(&mut tracker, &dpi(1600), cycle * 30_000).unwrap();
    }
    assert!(mouse.follow(&mut tracker, &dpi(1600), 3_600_000).is_none());
    lock(&mouse.options).push(option("dpi"));
    tracker.notice(&hub, "mouse:one", "settings", &mut Vec::new(), mouse.options());
    mouse.follow(&mut tracker, &dpi(1600), 3_600_001).unwrap();
    assert_eq!(mouse.options()[0].value, OptionValue::Number(1600));
}

#[test]
fn a_change_at_the_device_cancels_a_pending_retry_and_its_message() {
    let hub = Hub::new(Clock::manual(), Arc::new(NoLog), Default::default());
    let mouse = Mouse::new(&["dpi"], &["dpi"]);
    let mut tracker = Tracker::default();
    let mut shown = mouse.options();
    Arc::make_mut(&mut lock(&hub.settings).config).devices.entry("mouse:one".into()).or_default().options = dpi(1600);
    tracker.live(&mouse, dpi(1600), &hub, "settings", &Stop::new()).unwrap();
    let state = hub.capture();
    assert!(state.alerts.iter().any(|a| a.device_id.as_deref() == Some("mouse:one") && a.level == AlertLevel::Info));
    lock(&mouse.options)[0].value = OptionValue::Number(400);
    tracker.notice(&hub, "mouse:one", "settings", &mut shown, mouse.options());
    assert_eq!(lock(&hub.changed)[0].value, OptionValue::Number(400));
    assert!(hub.capture().alerts.is_empty());
    assert!(mouse.follow(&mut tracker, &dpi(1600), 40_000).is_none());
    mouse.follow(&mut tracker, &dpi(400), 41_000).unwrap();
    assert_eq!(mouse.count("dpi"), 1);
}

#[test]
fn a_delayed_device_report_cannot_overwrite_an_incoming_edit() {
    let hub = Hub::new(Clock::manual(), Arc::new(NoLog), Default::default());
    let mouse = Mouse::new(&["dpi"], &[]);
    let mut tracker = Tracker::default();
    let mut shown = mouse.options();
    Arc::make_mut(&mut lock(&hub.settings).config).devices.entry("mouse:one".into()).or_default().options = dpi(1600);
    lock(&mouse.options)[0].value = OptionValue::Number(400);
    tracker.notice(&hub, "mouse:one", "settings", &mut shown, mouse.options());
    assert!(lock(&hub.changed).is_empty());
    mouse.follow(&mut tracker, &dpi(1600), 0).unwrap();
    assert_eq!(mouse.options()[0].value, OptionValue::Number(1600));
}
