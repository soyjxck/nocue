// SPDX-License-Identifier: GPL-3.0-or-later
// Captured readings from liquidctl tests/test_corsair_hid_psu.py, GPL-3.0-or-later.
mod curves;
mod failures;
mod fake;
mod monitoring;
mod settings;

use std::sync::atomic::Ordering;

use nocue_core::{
    device::{Family, Fault, Measured},
    option::{OptionValue, Options},
    sensor::SensorKind,
};

use crate::data::{MODELS, linear11};
use fake::*;

fn find(readings: &[Measured], id: &str) -> Option<f64> {
    readings.iter().find(|m| m.id == id).map(|m| m.value)
}

#[test]
fn captured_rmi_sample_and_page_order() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    assert_eq!(dev.options().len(), 4);
    assert_eq!(dev.options()[0].id, "psu.readRails");
    assert_eq!(dev.identity().name, "RM1000i");
    let readings = dev.read(&limit()).unwrap();
    for (id, value) in [
        ("temperature.vrm", 33.5),
        ("temperature.case", 26.5),
        ("temperature.max", 33.5),
        ("fan.rpm", 968.0),
        ("fan.manual", 1.0),
        ("fan.duty", 27.0),
        ("ocp.multi", 1.0),
        ("voltage.in", 230.0),
        ("power.out", 140.0),
        ("power.rated", 1000.0),
        ("load", 14.0),
        ("12v.voltage", 11.984375),
        ("12v.current", 10.75),
        ("12v.power", 124.0),
        ("5v.voltage", 5.015625),
        ("5v.current", 1.6875),
        ("5v.power", 8.0),
        ("3v3.voltage", 3.296875),
        ("3v3.current", 0.5625),
        ("3v3.power", 1.5),
    ] {
        assert_eq!(find(&readings, id), Some(value), "{id}");
    }
    assert_eq!(find(&readings, "current.in"), None);
    assert_eq!(find(&readings, "power.in.estimated"), Some(159.0));
    assert_eq!(find(&readings, "efficiency.estimated"), Some(88.0));
    assert!(readings.iter().any(|m| m.id == "load" && m.kind == SensorKind::Load));
    assert!(readings.iter().any(|m| m.id == "power.rated" && m.kind == SensorKind::Power));
    assert!(readings.iter().any(|m| m.kind == SensorKind::Current));
    let mut expected = vec![[0xfe, 3, 0], [3, 0x88, 0], [3, 0x89, 0], [3, 0x8d, 0], [3, 0x8e, 0], [3, 0x90, 0], [3, 0xee, 0]];
    for page in 0..=2 {
        expected.extend([[2, 0, page], [3, 0x8b, 0], [3, 0x8c, 0], [3, 0x96, 0], [3, 0x8b, 0]]);
        if page != 0 {
            expected.push([2, 0, 0]);
        }
    }
    expected.extend([[3, 0xf0, 0], [3, 0x3b, 0], [3, 0xf0, 0], [3, 0xd8, 0]]);
    assert_eq!(&*rig.shared.sent.lock().unwrap(), &expected);
    assert_eq!(rig.shared.page.load(Ordering::Acquire), 0);
    drop(dev);
    assert!(rig.shared.closed.load(Ordering::Acquire));
}

#[test]
fn all_fifteen_hid_models_and_only_their_own_curves() {
    assert_eq!(MODELS.len(), 15);
    for model in MODELS {
        let rig = Rig::new(model.pid);
        let found = rig.family.find().unwrap();
        assert_eq!(rig.shared.opened.load(Ordering::Relaxed), 0);
        assert_eq!(found.len(), 1);
        let dev = rig.open().unwrap();
        assert_eq!(dev.identity().id, found[0].id);
        assert_eq!(dev.identity().name, found[0].name);
        assert!(!dev.identity().is_tested);
        let values = dev.read(&limit()).unwrap();
        assert!(values.iter().any(|m| m.id == "temperature.max" && m.kind == SensorKind::Temperature && m.value == 33.5));
        assert!(values.iter().any(|m| m.id == "fan.manual" && m.kind == SensorKind::Switch && m.value == 1.0));
        assert!(values.iter().any(|m| m.id == "fan.duty" && m.kind == SensorKind::Load && m.value == 27.0));
        assert!(values.iter().any(|m| m.id == "ocp.multi" && m.kind == SensorKind::Switch && m.value == 1.0));
        assert_eq!(find(&values, "power.out"), Some(140.0));
        assert_eq!(find(&values, "power.rated"), Some(model.watts));
        assert_eq!(find(&values, "load"), Some(14_000.0 / model.watts));
        let expected = !matches!(model.pid, 0x1c03 | 0x1c04 | 0x1c09 | 0x1c1f);
        for id in ["power.in.estimated", "efficiency.estimated"] {
            assert_eq!(find(&values, id).is_some(), expected);
        }
    }
}

#[test]
fn only_known_ocp_modes_are_shown_and_a_silent_supply_keeps_the_fan_sample() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    for (data, expected) in [
        (Some([0xd8, 2]), Some(1.0)),
        (Some([0xd8, 1]), Some(0.0)),
        (Some([0xd8, 0]), None),
        (Some([0xd8, 3]), None),
        (Some([0, 0]), None),
        (None, None),
    ] {
        rig.shared.intercept(move |_, cmd, reply| {
            if cmd == [3, 0xd8, 0] {
                match data {
                    Some(bytes) => reply[2..4].copy_from_slice(&bytes),
                    None => reply.clear(),
                }
            }
        });
        let values = dev.read(&limit()).unwrap();
        assert_eq!(find(&values, "ocp.multi"), expected);
        assert_eq!(find(&values, "fan.duty"), Some(27.0));
        assert_eq!(find(&values, "temperature.max"), Some(33.5));
    }
}

#[test]
fn auto_and_unknown_modes_never_use_a_stored_manual_setting() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    assert_eq!(find(&dev.read(&limit()).unwrap(), "fan.duty"), Some(27.0));
    for (raw, expected) in [(Some(0_u16), Some(0.0)), (Some(2), None), (Some(0xf801), None), (None, None)] {
        rig.shared.intercept(move |_, cmd, reply| match cmd {
            [3, 0x90, 0] => reply[3..5].fill(0),
            [3, 0xf0, 0] => match raw {
                Some(word) => reply[3..5].copy_from_slice(&word.to_le_bytes()),
                None => reply[2] = 0,
            },
            [3, 0x3b, 0] => panic!("read fixed duty outside manual control"),
            _ => {}
        });
        let values = dev.read(&limit()).unwrap();
        assert_eq!(find(&values, "fan.manual"), expected);
        assert_eq!(find(&values, "fan.duty"), None);
        assert_eq!(find(&values, "fan.rpm"), Some(0.0));
    }
}

#[test]
fn manual_request_is_independent_of_measured_speed_and_never_clamped() {
    let rig = Rig::new(0x1c05);
    let dev = rig.open().unwrap();
    for (raw, expected) in [
        (Some(0_u16), Some(0.0)),
        (Some(0xf850), Some(40.0)),
        (Some(100), Some(100.0)),
        (Some(101), None),
        (Some(0xffff), None),
        (None, None),
    ] {
        rig.shared.intercept(move |_, cmd, reply| match cmd {
            [3, 0x90, 0] => reply[2] = 0,
            [3, 0x3b, 0] => match raw {
                Some(word) => reply[3..5].copy_from_slice(&word.to_le_bytes()),
                None => reply[2] = 0,
            },
            _ => {}
        });
        let values = dev.read(&limit()).unwrap();
        assert_eq!(find(&values, "fan.manual"), Some(1.0));
        assert_eq!(find(&values, "fan.duty"), expected);
        assert_eq!(find(&values, "fan.rpm"), None);
    }
}

#[test]
fn case_fan_input_requires_both_temperatures_from_the_same_sample_and_never_sets_a_duty() {
    let rig = Rig::new(0x1c0d);
    let options = Options::from([("fan".into(), OptionValue::Number(10))]);
    let dev = rig.family.open("psu-hid:abc", &options, &limit()).unwrap().unwrap();
    assert!(dev.options().iter().all(|o| matches!(o.id.as_str(), "psu.readRails" | "psu.readLimits" | "psu.checkFan" | "psu.fanCurve")));
    let error = dev.set_option("fan", &OptionValue::Number(100), &limit()).unwrap_err();
    assert_eq!(error.fault, Fault::NotAllowed);
    assert_eq!(rig.shared.sent.lock().unwrap().len(), 1);

    for (vrm, case, expected) in [
        (Some(40_u16), Some(60_u16), Some(60.0)),
        (None, Some(30), None),
        (Some(40), None, None),
        (Some(0), Some(30), None),
        (Some(40), Some(126), None),
        (Some(151), Some(30), None),
        (None, None, None),
        (Some(150), Some(125), Some(150.0)),
        (Some(45), Some(45), Some(45.0)),
    ] {
        rig.shared.intercept(move |_, command, reply| {
            let value = match command {
                [3, 0x8d, 0] => vrm,
                [3, 0x8e, 0] => case,
                [3, 0x90, 0] => Some(0),
                _ => return,
            };
            match value {
                Some(value) => reply[3..5].copy_from_slice(&value.to_le_bytes()),
                None => reply[2] = 0,
            }
        });
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "temperature.max"), expected);
        assert_eq!(find(&sample, "fan.rpm"), Some(0.0));
    }
}

#[test]
fn load_needs_only_valid_output_and_preserves_peaks_above_the_rating() {
    let rig = Rig::new(0x1c03); // HX550i, no efficiency curve.
    let dev = rig.open().unwrap();
    for (watts, load) in [(0_u16, Some(0.0)), (550, Some(100.0)), (660, Some(120.0)), (825, Some(150.0)), (826, None)] {
        rig.shared.intercept(move |_, command, r| match command {
            [3, 0x88, 0] => r[2] = 0,
            [3, 0xee, 0] => r[3..5].copy_from_slice(&watts.to_le_bytes()),
            _ => {}
        });
        let readings = dev.read(&limit()).unwrap();
        assert_eq!(find(&readings, "voltage.in"), None);
        assert_eq!(find(&readings, "power.in.estimated"), None);
        assert_eq!(find(&readings, "load"), load);
        assert_eq!(find(&readings, "power.rated"), load.map(|_| 550.0));
    }
}

#[test]
fn missing_total_never_falls_back_to_the_sum_of_the_rails() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    rig.shared.intercept(|_, command, r| {
        if command == [3, 0xee, 0] {
            r[2] = 0;
        }
    });
    let readings = dev.read(&limit()).unwrap();
    assert_eq!(find(&readings, "12v.power"), Some(124.0));
    for id in ["power.out", "power.rated", "load", "power.in.estimated", "efficiency.estimated"] {
        assert_eq!(find(&readings, id), None);
    }
}

#[test]
fn hxi_curve_matches_liquidctl_and_never_invents_missing_inputs() {
    let model = MODELS.iter().find(|m| m.pid == 0x1c05).unwrap();
    let mut values = Vec::new();
    for (mains, output) in
        [(Some(230.0), None), (None, Some(140.0)), (Some(230.0), Some(74.9)), (Some(230.0), Some(751.0)), (Some(10.0), Some(140.0))]
    {
        model.estimates(mains, output, &mut values);
        assert!(values.is_empty());
    }
    model.estimates(Some(230.0), Some(140.0), &mut values);
    assert_eq!(find(&values, "power.in.estimated"), Some(153.0));
    assert_eq!(find(&values, "efficiency.estimated"), Some(92.0));
    assert!(values.iter().all(|m| m.name.starts_with("Estimated")));
}

#[test]
fn ignores_axi_dongle_unverified_axi_models_non_control_interfaces_and_other_vendors() {
    let rig = Rig::new(0x1c0d);
    let mut infos = rig.hid.infos.lock().unwrap();
    let mut other = infos[0].clone();
    other.serial = None;
    other.product_id = 0x1c06;
    infos.push(other.clone());
    for pid in [0x1c00, 0x1c02, 0x1c11] {
        assert!(!rig.family.products().contains(&pid));
        other.product_id = pid;
        infos.push(other.clone());
    }
    other.product_id = 0x1c03;
    other.interface = Some(1);
    infos.push(other.clone());
    other.interface = Some(0);
    other.vendor_id = 1234;
    infos.push(other);
    drop(infos);
    let found = rig.family.find().unwrap();
    assert!(found.iter().map(|f| f.id.as_str()).eq(["psu-hid:1C06", "psu-hid:abc"]));
    rig.hid.infos.lock().unwrap().clear();
    assert!(rig.family.open(&found[0].id, &Options::new(), &limit()).unwrap().is_none());
    assert_eq!(rig.shared.opened.load(Ordering::Relaxed), 0);
}

#[test]
fn wrong_lengths_and_inaccessible_psu_never_open() {
    for (input_len, output_len) in [(0, 0), (65, 64), (64, 65), (usize::MAX, 65)] {
        let rig = Rig::new(0x1c05);
        let mut infos = rig.hid.infos.lock().unwrap();
        infos[0].input_len = input_len;
        infos[0].output_len = output_len;
        drop(infos);
        assert_eq!(rig.open().err().unwrap().fault, Fault::BadReply);
        assert_eq!(rig.shared.opened.load(Ordering::Relaxed), 0);
    }
}

#[test]
fn both_fields_of_every_linear11_word_are_signed() {
    for raw in 0..=u16::MAX {
        let mut mantissa = i32::from(raw % 2048);
        if mantissa >= 1024 {
            mantissa -= 2048;
        }
        let mut exponent = i32::from(raw / 2048);
        if exponent >= 16 {
            exponent -= 32;
        }
        assert_eq!(linear11(raw.to_le_bytes()), f64::from(mantissa) * 2.0_f64.powi(exponent));
    }
}

#[test]
fn missing_and_absurd_readings_are_independent_and_zero_rpm_is_real() {
    let rig = Rig::new(0x1c05);
    let dev = rig.open().unwrap();
    rig.shared.intercept(|_, command, r| match command {
        [3, 0x89, 0] => r[2..5].copy_from_slice(&[0x89, 1, 0]),
        [3, 0x90, 0] => r[3..5].fill(0),
        [3, 0x8d | 0xee | 0x8c, 0] => r[3..5].fill(0xff),
        _ => {}
    });
    let values = dev.read(&limit()).unwrap();
    for id in ["power.out", "power.rated", "load", "temperature.vrm", "power.in.estimated", "efficiency.estimated", "5v.current"] {
        assert_eq!(find(&values, id), None);
    }
    assert_eq!(find(&values, "current.in"), Some(1.0));
    assert_eq!(find(&values, "fan.rpm"), Some(0.0));
    assert_eq!(find(&values, "temperature.case"), Some(26.5));
    assert_eq!(find(&values, "5v.power"), Some(8.0));
}

#[test]
fn invalid_serial_uses_the_product_number() {
    let rig = Rig::new(0x1c0d);
    rig.hid.infos.lock().unwrap()[0].serial = Some("A\u{1b}B".into());
    assert_eq!(rig.family.find().unwrap()[0].id, "psu-hid:1C0D");
}
