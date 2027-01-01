// SPDX-License-Identifier: GPL-3.0-or-later
//! A wired SCIMITAR RGB ELITE WIRELESS and its independent event collection.
use super::bench::*;
use crate::{PeripheralFamily, model::by_product, unit::CALIBRATION};
use nocue_bragi::{Wire, Wrapping};
use nocue_core::{
    color::Rgb,
    config::NoCueConfig,
    device::{DeviceMode, Family, Fault, LightingDevice},
    hid::HidSystem,
    limit::Limit,
    option::{DeviceOption, OptionKind, OptionValue, Options},
    scene::{Scene, scene_option},
    state::{DeviceKind, DeviceState},
};
use nocue_fakes::{Bragi, Firmware, Format, Plug, World};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const ID: &str = "mouse:ABC123";

struct Mouse {
    base: Bragi,
    commands: Vec<u8>,
    lose_start: bool,
}

impl Firmware for Mouse {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        if bytes[2] != 0x0a {
            return self.base.report(bytes, now);
        }
        assert_eq!(bytes.len(), 65);
        assert!(matches!(bytes, [0, 8, 0x0a, 1 | 2, ..]));
        assert!(bytes[4..].iter().all(|&b| b == 0));
        assert_eq!(self.base.main().mode, 2);
        self.commands.push(bytes[3]);
        if self.lose_start && bytes[3] == 1 {
            return vec![];
        }
        let mut answer = vec![0; 65];
        answer[2] = 0x0a;
        vec![answer]
    }
}

struct Rig {
    family: Arc<PeripheralFamily>,
    mouse: Plug<Mouse>,
    events: Plug<Bragi>,
    lights: Arc<dyn LightingDevice>,
    _hands: Hands,
}

impl Rig {
    fn new(options: &Options) -> Self {
        let world = World::new();
        let model = by_product(0x1BDB).unwrap();
        let mut base = Bragi::new(Format::V1, 65);
        fill(base.main(), model);
        let [main, events] = infos(0x1BDB, "ABC123");
        let mouse = world.plug(main, Mouse { base, commands: vec![], lose_start: false });
        let events = world.plug(events, Bragi::new(Format::V1, 65));
        let family = family(&world, CALM);
        let lights = Family::<dyn LightingDevice>::open(&*family, ID, options, &soon()).unwrap().unwrap();
        assert!(!lights.options().iter().any(|option| option.id == CALIBRATION));
        let hands = Hands::on(&family.keys(ID));
        eventually("software control", || {
            lights.show(&vec![Rgb::WHITE; lights.led_count()], &soon()).unwrap();
            lights.options().iter().any(|option| option.id == CALIBRATION)
        });
        Self { family, mouse, events, lights, _hands: hands }
    }

    fn option(&self, id: &str) -> DeviceOption {
        self.lights.options().into_iter().find(|o| o.id == id).unwrap()
    }

    fn choices(&self) -> Vec<String> {
        let OptionKind::Choice(choices) = self.option(CALIBRATION).kind else { panic!() };
        choices.iter().map(|c| c.name.clone()).collect()
    }

    fn action(&self) -> OptionValue {
        let OptionKind::Choice(choices) = self.option(CALIBRATION).kind else { panic!() };
        choice(&choices[1].id)
    }

    fn click(&self) {
        self.lights.set_option(CALIBRATION, &self.action(), &soon()).unwrap();
    }

    fn report(&self, phase: u8, tenths: u16) {
        let [low, high] = tenths.to_le_bytes();
        self.events.inject(event(Format::V1, 0, 3, &[phase, low, high]));
    }

    fn commands(&self) -> Vec<u8> {
        self.mouse.firmware.lock().unwrap().commands.clone()
    }
}

#[test]
fn only_a_live_choice_can_start_calibration() {
    let rig = Rig::new(&Options::new());
    let action = rig.action();
    let saved = Options::from([(CALIBRATION.into(), action.clone())]);
    let unit = rig.family.units.all().pop().unwrap();
    // A second job can open even while the live choice still fits. Restore must skip it.
    rig.family.restore(&unit, &saved, &soon()).unwrap();
    let mut scene = Scene::default();
    scene.options.insert(ID.into(), saved.clone());
    let device = DeviceState {
        kind: DeviceKind::Mouse,
        id: ID.into(),
        parent: None,
        name: rig.lights.identity().name.clone(),
        firmware: None,
        is_tested: false,
        connected: true,
        problem: None,
        needs_consent: false,
        cooling: None,
        zones: rig.lights.zones().to_vec(),
        options: rig.lights.options(),
        keys: vec![],
    };
    assert!(scene_option(&device, "dpi.step").is_some());
    assert!(scene_option(&device, CALIBRATION).is_none());
    let applied = NoCueConfig::default().with_scenes(&[&scene], |id, key| id == ID && scene_option(&device, key).is_some());
    assert!(!applied.devices.contains_key(ID));
    assert!(rig.commands().is_empty());
    assert!(rig.lights.set_option(CALIBRATION, &action, &Limit::time_only(Duration::ZERO)).is_err());
    assert!(rig.commands().is_empty());
    rig.lights.set_option(CALIBRATION, &action, &soon()).unwrap();
    assert!(rig.lights.set_option(CALIBRATION, &action, &soon()).is_err());
    assert!(rig.lights.set_option("lift.height", &choice("high"), &soon()).is_err());
    assert!(rig.lights.set_option("polling.rate", &choice("500"), &soon()).is_err());
    assert_eq!(rig.commands(), [1]);
    rig.lights.release(&soon()).unwrap();
    assert_eq!(rig.commands(), [1, 2]);
    assert_eq!(rig.mouse.firmware.lock().unwrap().base.main().mode, 1);
    let reconnected = Rig::new(&saved);
    assert!(!reconnected.option(CALIBRATION).kind.fits(&action));
    assert!(reconnected.lights.set_option(CALIBRATION, &action, &soon()).is_err());
    assert!(reconnected.commands().is_empty());
}

#[test]
fn progress_needs_a_request_and_completion_needs_a_lift_readback() {
    let rig = Rig::new(&Options::new());
    rig.report(3, 1000);
    rig.report(1, 500);
    // A battery event on the same queue serves as a barrier before starting.
    let meter = rig.family.meter(ID);
    meter.read(&soon()).unwrap();
    rig.events.inject(event(Format::V1, 0, 1, &[15, 0, 0xf4, 1]));
    eventually("event queue drained", || meter.read(&soon()).unwrap()[0].value == 50.0);
    assert_eq!(rig.choices()[0], "Ready");
    rig.click();
    rig.report(1, 350);
    eventually("35%", || rig.choices()[0].contains("35%"));
    rig.report(1, 300);
    rig.report(3, 999);
    rig.report(1, 65535);
    rig.events.inject(vec![0, 0, 3, 3, 0xe8, 3]);
    rig.events.inject(event(Format::V1, 2, 3, &[3, 0xe8, 3]));
    rig.report(1, 1000);
    eventually("100% is not a finish event", || rig.choices()[0].contains("100%"));
    {
        let mut mouse = rig.mouse.firmware.lock().unwrap();
        mouse.base.main().properties.insert(6, vec![6]);
        mouse.base.main().properties.insert(0x20, 500u16.to_le_bytes().to_vec());
    }
    rig.report(3, 1000);
    eventually("verified result", || rig.choices() == ["Calibrated"]);
    let lift = rig.option("lift.height");
    assert_eq!(lift.value, choice("calibrated"));
    assert!(lift.kind.fits(&lift.value));
    assert_eq!(rig.commands(), [1]);
    let mut mouse = rig.mouse.firmware.lock().unwrap();
    assert_eq!(mouse.base.main().properties[&0x20], 900u16.to_le_bytes());
    assert_eq!(mouse.base.main().kept_writes, 1);
}

#[test]
fn cancel_and_timeout_retire_the_request_and_ignore_late_events() {
    for timeout in [false, true] {
        let rig = Rig::new(&Options::new());
        rig.click();
        let cancel = rig.action();
        if timeout {
            let unit = rig.family.units.all().pop().unwrap();
            unit.check_calibration(Instant::now() + Duration::from_secs(121), &soon());
        } else {
            rig.click();
        }
        assert_eq!(rig.choices(), ["Cancellation requested"]);
        assert!(rig.lights.set_option(CALIBRATION, &cancel, &soon()).is_err());
        rig.report(1, 850);
        rig.report(3, 1000);
        rig.lights.release(&soon()).unwrap();
        assert_eq!(rig.commands(), [1, 2]);
        assert_eq!(rig.option("lift.height").value, choice("low"));
    }
}

#[test]
fn no_retry_on_a_missing_ack_and_no_success_without_confirmation() {
    let rig = Rig::new(&Options::new());
    rig.mouse.firmware.lock().unwrap().lose_start = true;
    let start = rig.action();
    assert_eq!(rig.lights.set_option(CALIBRATION, &start, &soon()).unwrap_err().fault, Fault::Timeout);
    assert_eq!(rig.commands(), [1, 2]);
    assert_eq!(rig.choices(), ["Calibration not confirmed"]);

    let rig = Rig::new(&Options::new());
    rig.click();
    rig.report(3, 1000);
    eventually("unconfirmed result", || rig.choices() == ["Calibration not confirmed"]);
    assert_eq!(rig.option("lift.height").value, choice("low"));
    assert_eq!(rig.commands(), [1]);
}

#[test]
fn preflight_refuses_missing_or_invalid_settings() {
    for (register, bad) in [(6, vec![0]), (0x20, vec![0xff, 0xff])] {
        let rig = Rig::new(&Options::new());
        rig.mouse.firmware.lock().unwrap().base.main().properties.insert(register, bad);
        assert!(rig.lights.set_option(CALIBRATION, &rig.action(), &soon()).is_err());
        assert!(rig.commands().is_empty());
    }
}

#[test]
fn wire_refuses_other_models_routes_and_unowned_devices_before_io() {
    for case in 0..7 {
        let world = World::new();
        let [mut info, _] = infos(0x1BDB, "ABC123");
        let mut route = Wrapping::V1(0);
        match case {
            0 => info.vendor_id = 0x1234,
            1 => info.product_id = 0x1BDC,
            2 => info.interface = Some(2),
            3 => info.usage = 2,
            4 => info.input_len = 64,
            5 => route = Wrapping::V1(1),
            _ => {} // The correct cable with no software session.
        }
        let mut firmware = Bragi::new(Format::V1, info.input_len);
        if case != 6 {
            firmware.target(u8::from(case == 5)).mode = 2;
        }
        let mouse = world.plug(info.clone(), firmware);
        let wire = Wire::new(world.open(&info).unwrap(), route, crate::own_mutex()).unwrap();
        if case != 6 {
            assert_eq!(wire.call(&soon()).mode().unwrap(), DeviceMode::Software);
            mouse.clear();
        }
        for start in [true, false] {
            assert_eq!(wire.call(&soon()).scimitar_calibration(start).unwrap_err().fault, Fault::NotAllowed);
        }
        assert!(mouse.reports().is_empty());
    }
}

#[test]
fn no_dpi_or_cancel_writes_after_the_mouse_returns_to_its_own_mode() {
    let rig = Rig::new(&Options::new());
    rig.click();
    {
        let mut mouse = rig.mouse.firmware.lock().unwrap();
        mouse.base.main().mode = 1;
        mouse.base.main().properties.insert(0x20, 500u16.to_le_bytes().to_vec());
    }
    assert_eq!(rig.lights.set_option(CALIBRATION, &rig.action(), &soon()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(rig.choices(), ["Calibration not confirmed"]);
    assert_eq!(rig.commands(), [1]);
    assert_eq!(rig.mouse.firmware.lock().unwrap().base.main().kept_writes, 0);
}
