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
