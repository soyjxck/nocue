// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::time::Clock;
use nocue_core::{
    device::{Device, DeviceIdentity, Measured},
    option::{OptionKind, OptionValue},
    store::NoLog,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

struct Supply {
    identity: DeviceIdentity,
    changed: AtomicUsize,
    on: AtomicBool,
}

impl Device for Supply {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn close(&self) {}
    fn options(&self) -> Vec<DeviceOption> {
        vec![DeviceOption {
            id: "fan".into(),
            name: "Fan".into(),
            group: String::new(),
            kind: OptionKind::Switch,
            value: OptionValue::Switch(self.on.load(SeqCst)),
            usual: OptionValue::Switch(false),
            is_kept: false,
            reopens: false,
        }]
    }
    fn set_option(&self, _: &str, value: &OptionValue, _: &Limit) -> DeviceResult<()> {
        if self.changed.fetch_add(1, SeqCst) == 0 {
            return Err(DeviceError::timeout("No reply."));
        }
        self.on.store(*value == OptionValue::Switch(true), SeqCst);
        Ok(())
    }
}

impl MeterDevice for Supply {
    fn read(&self, _: &Limit) -> DeviceResult<Vec<Measured>> {
        Ok(Vec::new())
    }
}

struct Plug {
    supply: Arc<Supply>,
    opened_with: Mutex<Vec<Options>>,
}

impl Family<dyn MeterDevice> for Plug {
    fn name(&self) -> &str {
        "Supply"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        unreachable!()
    }
    fn open(&self, _: &str, options: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        lock(&self.opened_with).push(options.clone());
        Ok(Some(self.supply.clone()))
    }
}

fn setup() -> (Hub, Run, Arc<Plug>, Meter) {
    let hub = Hub::new(Clock::manual(), Arc::new(NoLog), Default::default());
    let found = Found { id: "psu:one".into(), name: "Supply".into(), is_tested: true, parent: None };
    let identity = DeviceIdentity { id: found.id.clone(), name: found.name.clone(), firmware: None, is_tested: true };
    let supply = Arc::new(Supply { identity, changed: AtomicUsize::default(), on: false.into() });
    let plug = Arc::new(Plug { supply, opened_with: Mutex::default() });
    let meter = Meter::new(plug.clone(), found);
    (hub, Run::new(), plug, meter)
}

fn set(hub: &Hub, on: bool) {
    let mut settings = lock(&hub.settings);
    let device = Arc::make_mut(&mut settings.config).devices.entry("psu:one".into()).or_default();
    device.options.insert("fan".into(), OptionValue::Switch(on));
}

#[test]
fn a_meter_retries_without_reopening_or_publishing_a_refusal_as_success() {
    let (hub, run, plug, mut meter) = setup();
    meter.tick(&hub, &run);
    set(&hub, true);
    meter.tick(&hub, &run);
    assert_eq!(meter.shown[0].value, OptionValue::Switch(false));
    assert!(hub.capture().alerts.iter().any(|a| a.code == "device-setting"));
    hub.clock.advance(29_999);
    meter.tick(&hub, &run);
    assert_eq!(plug.supply.changed.load(SeqCst), 1);
    hub.clock.advance(1);
    meter.tick(&hub, &run);
    assert_eq!(plug.supply.changed.load(SeqCst), 2);
    assert_eq!(meter.shown[0].value, OptionValue::Switch(true));
    assert!(hub.capture().alerts.is_empty());
    assert!(lock(&hub.changed).is_empty());
    assert_eq!(lock(&plug.opened_with).len(), 1);
}

#[test]
fn monitor_mode_never_passes_settings_to_open_or_to_a_live_meter() {
    let (hub, run, plug, mut meter) = setup();
    hub.read_only.store(true, SeqCst);
    set(&hub, true);
    meter.tick(&hub, &run);
    assert_eq!(&*lock(&plug.opened_with), &[Options::new()]);
    for on in [false, true, true] {
        set(&hub, on);
        hub.clock.advance(60_000);
        meter.tick(&hub, &run);
    }
    assert_eq!(plug.supply.changed.load(SeqCst), 0);
    assert!(meter.shown.is_empty());
    assert!(hub.capture().alerts.is_empty());
}
