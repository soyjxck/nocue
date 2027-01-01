// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{option::OptionValue, state::DeviceKind};
use nocue_lcd::EdgeFamily;

#[test]
fn dashboard_preferences_are_local_even_on_unplug() {
    let mut edge = plugged(0x1d0d, 1, Some("EDGE"));
    edge.output_len = 65;
    edge.input_len = 64;
    let mut touch = edge.clone();
    touch.interface = Some(1);
    let hid = Hid::with(vec![touch, edge, plugged(0x1d0d, 3, None)]);
    let family = EdgeFamily::new(hid.clone());
    assert_eq!(family.products(), [0x1d0d]);
    assert_eq!(found(&family), ["edge:EDGE"]);
    let id = "edge.dashboard";
    let val = |s: &str| OptionValue::Choice(s.into());
    let dev = open(&family, "edge:EDGE").unwrap().unwrap();
    assert_eq!(dev.kind(), Some(DeviceKind::Accessory));
    assert_eq!(dev.options()[0].value, val("none"));
    assert!(!dev.options()[0].is_kept && !dev.options()[0].reopens);
    for p in ["system", "cooling", "performance", "custom", "none"] {
        dev.set_option(id, &val(p), &soon()).unwrap();
        assert_eq!(dev.options()[0].value, val(p));
        assert!(dev.read(&soon()).unwrap().is_empty());
    }
    assert_eq!(fault(dev.set_option("brightness", &val("system"), &soon())), Fault::NotAllowed);
    assert_eq!(fault(dev.set_option(id, &val("other"), &soon())), Fault::NotAllowed);
    dev.close();
    let dev = family.open("edge:EDGE", &Options::from([(id.into(), val("custom"))]), &soon()).unwrap().unwrap();
    assert_eq!(dev.options()[0].value, val("custom"));
    hid.devices.lock().unwrap().clear();
    assert!(found(&family).is_empty());
    assert_eq!(fault(dev.read(&soon())), Fault::ConnectionLost);
    assert_eq!(hid.opened.load(Ordering::SeqCst), 0);
}

#[test]
fn appearance_and_layout_are_validated_and_never_open_a_monitor_handle() {
    use OptionValue::{Choice, Number, Switch};
    let edge = HidInfo { output_len: 64, input_len: 65, ..plugged(0x1d0d, 1, Some("EDGE")) };
    let hid = Hid::with(vec![edge]);
    let family = EdgeFamily::new(hid.clone());
    let mut saved = Options::from([
        ("edge.dashboard".into(), Choice("cooling".into())),
        ("edge.columns".into(), Choice("2".into())),
        ("edge.brightness".into(), Number(39)),
        ("edge.contrast".into(), Number(130)),
        ("edge.charts".into(), Switch(false)),
    ]);
    let dev = family.open("edge:EDGE", &saved, &soon()).unwrap().unwrap();
    let options = dev.options();
    assert_eq!(options.len(), saved.len());
    for option in &options {
        assert!(!option.is_kept && !option.reopens);
        assert_eq!(saved.get(&option.id), Some(&option.value));
        assert!(option.kind.fits(&option.value) && option.kind.fits(&option.usual));
        assert!(option.group.contains("dashboard only"));
    }
    for (id, value) in [
        ("edge.brightness", Number(9)),
        ("edge.brightness", Number(101)),
        ("edge.contrast", Number(49)),
        ("edge.contrast", Number(151)),
        ("edge.columns", Choice("4".into())),
        ("edge.charts", Number(0)),
        ("edge.backlight", Number(100)),
    ] {
        assert_eq!(fault(dev.set_option(id, &value, &soon())), Fault::NotAllowed);
        saved.insert(id.into(), value);
    }
    assert_eq!(dev.options(), options);
    for (id, value) in [
        ("edge.columns", Choice("6".into())),
        ("edge.charts", Switch(true)),
        ("edge.brightness", Number(10)),
        ("edge.contrast", Number(50)),
    ] {
        dev.set_option(id, &value, &soon()).unwrap();
        assert_eq!(dev.options().iter().find(|o| o.id == id).unwrap().value, value);
    }
    dev.close();
    assert_eq!(fault(dev.set_option("edge.charts", &Switch(false), &soon())), Fault::ConnectionLost);
    let other = family.open("edge:EDGE", &saved, &soon()).unwrap().unwrap();
    for option in other.options().iter().filter(|o| o.id != "edge.dashboard") {
        assert_eq!(option.value, option.usual);
    }
    assert_eq!(hid.opened.load(Ordering::SeqCst), 0);
}
