// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::key::{KeyChange, KeyDevice, KeyEvent, Press};
use nocue_core::{
    option::{OptionKind, OptionValue},
    screen::WallClock,
    sensor::{SensorSnapshot, ids},
    state::DeviceKind,
};
use nocue_lcd::NexusFamily;
use std::collections::BTreeSet;

fn found(family: &NexusFamily) -> Vec<String> {
    super::found::<dyn ScreenDevice>(family)
}
fn open(family: &NexusFamily, id: &str) -> DeviceResult<Option<Arc<dyn ScreenDevice>>> {
    super::open::<dyn ScreenDevice>(family, id)
}

const NEXUS: u16 = 0x1B8E;
const SWITCH: &str = "nexus.display";
const BYE: [[u8; 2]; 2] = [[0x0d, 1], [0x01, 0x64]];

fn setup() -> (NexusFamily, Arc<Screen>) {
    let mut strip = plugged(NEXUS, 1, Some("BAR"));
    strip.interface = Some(0);
    strip.feature_len = 33;
    let hid = Hid::with(vec![strip.clone()]);
    (NexusFamily::new(hid.clone()), hid.screen(&strip.path))
}

fn connect(family: &NexusFamily, value: OptionValue) -> Arc<dyn ScreenDevice> {
    let options = Options::from([(SWITCH.into(), value)]);
    Family::<dyn ScreenDevice>::open(family, "nexus:BAR", &options, &soon()).unwrap().unwrap()
}

fn draw(dev: &dyn ScreenDevice) -> DeviceResult<()> {
    dev.show_status(&SensorSnapshot::default(), WallClock::default(), false, &soon())
}

#[test]
fn finds_only_the_display_and_keeps_unserialised_strips_separate() {
    let good = plugged(NEXUS, 2, None);
    let mut touch = plugged(NEXUS, 1, Some("TOUCH"));
    touch.output_len = 0;
    let mut short = plugged(NEXUS, 3, Some("SHORT"));
    short.feature_len = 3;
    let mut other = plugged(NEXUS, 4, Some("OTHER"));
    other.interface = Some(1);
    let mut wrong = plugged(NEXUS, 5, Some("WRONG"));
    wrong.output_len = 1023;
    let hid = Hid::with(vec![touch, good.clone(), short, other, wrong, plugged(ELITE, 6, Some("PUMP")), plugged(NEXUS, 7, None)]);
    let family = NexusFamily::new(hid.clone());
    assert_eq!(Family::<dyn ScreenDevice>::products(&family), [NEXUS]);
    assert!(Family::<dyn ScreenDevice>::is_status_display(&family));
    let ids = found(&family);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    hid.devices.lock().unwrap().reverse();
    assert_eq!(found(&family), ids);
    assert!(open(&family, "nexus:TOUCH").unwrap().is_none());
    assert_eq!(hid.opened.load(Ordering::SeqCst), 0);
    let id = format!("nexus:{}", good.place());
    let dev = open(&family, &id).unwrap().unwrap();
    assert_eq!(dev.identity().id, id);
    assert_eq!(fault(open(&family, &id)), Fault::NotAllowed);
    dev.close();
    hid.devices.lock().unwrap().retain(|d| d.path == good.path);
    assert_eq!(found(&family).as_slice(), std::slice::from_ref(&id));
    assert!(open(&family, &id).unwrap().is_some());
    assert!(hid.screen(&good.path).is_untouched());
}

#[test]
fn the_regular_scan_notices_unplug_while_disabled_and_never_revives_a_stale_handle() {
    let info = plugged(NEXUS, 1, Some("BAR"));
    let hid = Hid::with(vec![info.clone()]);
    let family = NexusFamily::new(hid.clone());
    let dev = connect(&family, OptionValue::Switch(false));
    draw(&*dev).unwrap();
    hid.devices.lock().unwrap().clear();
    assert!(found(&family).is_empty());
    assert_eq!(fault(draw(&*dev)), Fault::ConnectionLost);
    hid.devices.lock().unwrap().push(info.clone());
    assert_eq!(found(&family).len(), 1);
    assert_eq!(fault(dev.set_option(SWITCH, &OptionValue::Switch(true), &soon())), Fault::ConnectionLost);
    dev.close();
    let replacement = connect(&family, OptionValue::Switch(true));
    hid.devices.lock().unwrap()[0].serial = Some("NEW".into());
    assert_eq!(found(&family), ["nexus:NEW"]);
    assert_eq!(fault(draw(&*replacement)), Fault::ConnectionLost);
    replacement.close();
    assert!(hid.screen(&info.path).is_untouched());
}

#[test]
fn the_opened_connection_must_match_the_collection_that_was_found() {
    struct Swapped(Arc<Hid>);
    impl HidSystem for Swapped {
        fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
            self.0.enumerate(vendor)
        }
        fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
            self.0.open(&HidInfo { product_id: ELITE, ..info.clone() })
        }
    }
    let info = plugged(NEXUS, 1, Some("BAR"));
    let hid = Hid::with(vec![info.clone()]);
    let family = NexusFamily::new(Arc::new(Swapped(hid.clone())));
    assert_eq!(fault(open(&family, "nexus:BAR")), Fault::ConnectionLost);
    let screen = hid.screen(&info.path);
    assert!(screen.is_untouched());
    assert_eq!(screen.closed.load(Ordering::SeqCst), 1);
}

#[test]
fn no_io_before_explicit_opt_in_or_when_off() {
    let (family, screen) = setup();
    {
        let dev = open(&family, "nexus:BAR").unwrap().unwrap();
        assert!(!dev.identity().is_tested);
        assert_eq!(dev.kind(), Some(DeviceKind::Accessory));
        assert_eq!(dev.size(), (640, 48));
        assert_eq!(dev.max_fps(), 1);
        let options = dev.options();
        assert!(options.iter().all(|o| !o.is_kept && !o.reopens && o.kind.fits(&o.usual) && o.value == o.usual));
        let opt = &options[0];
        assert_eq!(opt.id, SWITCH);
        assert_eq!(opt.kind, OptionKind::Switch);
        assert_eq!(opt.value, OptionValue::Switch(false));
        assert_eq!(opt.usual, opt.value);
        assert!(!opt.is_kept && !opt.reopens);
        assert_eq!(fault(dev.set_option("other", &OptionValue::Switch(true), &soon())), Fault::NotAllowed);
        assert_eq!(fault(dev.set_option(SWITCH, &OptionValue::Number(1), &soon())), Fault::NotAllowed);
        dev.set_brightness(50, &soon()).unwrap();
        assert_eq!(fault(dev.set_brightness(101, &soon())), Fault::NotAllowed);
        assert_eq!(fault(dev.show_jpeg(&jpeg(16, 0), &soon())), Fault::NotAllowed);
        draw(&*dev).unwrap();
        dev.release(&soon()).unwrap();
        dev.set_option(SWITCH, &OptionValue::Switch(true), &soon()).unwrap();
        dev.close();
        assert_eq!(fault(draw(&*dev)), Fault::ConnectionLost);
        assert_eq!(fault(dev.set_option(SWITCH, &OptionValue::Switch(true), &soon())), Fault::ConnectionLost);
    }
    let dev = connect(&family, OptionValue::Number(1));
    draw(&*dev).unwrap();
    drop(dev);
    assert!(screen.is_untouched());
}

#[test]
fn one_opaque_rgba_frame_in_121_exact_reports_and_one_handback() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(false));
    dev.set_option(SWITCH, &OptionValue::Switch(true), &soon()).unwrap();
    assert_eq!(dev.options()[0].value, OptionValue::Switch(true));
    assert!(screen.is_untouched());
    let mut sample = SensorSnapshot::default();
    sample.values.insert(ids::COOLANT.into(), 35.2);
    sample.values.insert(ids::CPU_LOAD.into(), 48.);
    let clock = WallClock { hour: 23, minute: 50, second: 18, ..Default::default() };
    dev.show_status(&sample, clock, false, &soon()).unwrap();
    let frame = screen.shown.lock().unwrap()[0].clone();
    assert_eq!(frame.len(), 640 * 48 * 4);
    let pixels = frame.as_chunks::<4>().0;
    assert!(pixels.iter().all(|p| p[3] == 255));
    assert!(pixels.contains(&[75, 226, 206, 255]));
    let packets = screen.packets();
    assert_eq!(packets.len(), 121);
    assert_eq!(packets, packets_of(&frame, 0x40));
    assert_eq!(&packets[120][..8], &[2, 5, 0x40, 1, 120, 0, 0xc0, 0x03]);
    dev.show_status(&sample, clock, true, &soon()).unwrap();
    assert_ne!(frame, screen.shown.lock().unwrap()[1]);
    assert!(screen.commands().is_empty());
    dev.set_option(SWITCH, &OptionValue::Switch(false), &soon()).unwrap();
    assert_eq!(screen.commands(), BYE);
    screen.clear();
    draw(&*dev).unwrap();
    dev.release(&soon()).unwrap();
    dev.close();
    assert!(screen.is_untouched());
}

#[test]
fn stop_during_transfer_restarts_at_zero_and_drop_restores_the_panel() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(true));
    let stop = Stop::new();
    let limit = Limit::new(Duration::from_secs(2), &stop);
    screen.on_write(move |index, _| {
        if index == 2 {
            stop.request();
        }
        Ok(())
    });
    assert_eq!(fault(dev.show_status(&SensorSnapshot::default(), WallClock::default(), false, &limit)), Fault::Stopped);
    assert_eq!(screen.packets().len(), 3);
    assert!(screen.shown.lock().unwrap().is_empty());
    draw(&*dev).unwrap();
    assert_eq!(screen.packets()[3][4], 0);
    assert_eq!(screen.shown.lock().unwrap().len(), 1);
    drop(dev);
    assert_eq!(screen.commands(), BYE);
    assert_eq!(screen.closed.load(Ordering::SeqCst), 1);
}

#[test]
fn partial_frame_is_handed_back_but_a_dead_connection_is_never_used_again() {
    for lost in [false, true] {
        let (family, screen) = setup();
        let dev = connect(&family, OptionValue::Switch(true));
        screen.on_write(move |i, _| {
            if i != 4 {
                return Ok(());
            }
            if lost { Err(DeviceError::lost("unplugged")) } else { Err(DeviceError::bad_reply("refused")) }
        });
        assert_eq!(fault(draw(&*dev)), if lost { Fault::ConnectionLost } else { Fault::BadReply });
        dev.close();
        dev.close();
        assert_eq!(screen.packets().len(), 4);
        if lost {
            assert!(screen.commands().is_empty());
        } else {
            assert_eq!(screen.commands(), BYE);
        }
        assert_eq!(screen.closed.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn refused_first_handback_command_does_not_block_the_second_or_resume_frames() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(true));
    draw(&*dev).unwrap();
    screen.clear();
    screen.on_feature(|report| if report[1] == 0x0d { Err(DeviceError::bad_reply("refused")) } else { Ok(()) });
    assert_eq!(fault(dev.set_option(SWITCH, &OptionValue::Switch(false), &soon())), Fault::BadReply);
    assert_eq!(screen.commands(), [BYE[1]]);
    screen.clear();
    screen.on_feature(|_| Ok(()));
    draw(&*dev).unwrap();
    assert!(screen.is_untouched());
    dev.release(&soon()).unwrap();
    dev.close();
    assert_eq!(screen.commands(), BYE);
}

const TOUCH: &str = "nexus.touch";
const LAYOUT: &str = "nexus.layout";
fn pick(id: &str) -> OptionValue {
    OptionValue::Choice(id.into())
}

fn listen(family: &NexusFamily) -> Arc<dyn KeyDevice> {
    let keys: &dyn Family<dyn KeyDevice> = family;
    keys.open("nexus:BAR", &Options::new(), &soon()).unwrap().unwrap()
}

fn contact(state: u8, x: u16) -> Vec<u8> {
    let [lo, hi] = x.to_le_bytes();
    let mut report = vec![1, 2, 0x21, 0, 0, state, lo, hi];
    report.resize(512, 0);
    report
}

fn tap(screen: &Screen, x: u16) {
    screen.inputs.lock().unwrap().extend([contact(1, x), contact(0, x)]);
}

fn prime(keys: &dyn KeyDevice) {
    assert_eq!(keys.next_key(&Limit::time_only(Duration::from_millis(5))).unwrap(), None);
}

fn click(keys: &dyn KeyDevice, expected: usize) {
    assert_eq!(
        keys.next_key(&Limit::time_only(Duration::from_millis(200))).unwrap(),
        Some(KeyEvent { key: expected, change: KeyChange::Clicked })
    );
}

#[test]
fn tap_assignments_require_an_enabled_current_page_and_a_live_user() {
    let (family, screen) = setup();
    let clone = family.clone();
    let inputs: &dyn Family<dyn KeyDevice> = &clone;
    assert!(inputs.find().unwrap().is_empty());
    let dev = connect(&family, OptionValue::Switch(true));
    assert_eq!(found(&family), super::found(inputs));
    let keys = listen(&clone);
    assert_eq!(keys.identity(), dev.identity());
    assert_eq!(keys.keys().len(), 12);
    assert!(!keys.needs_hands());
    assert_eq!(keys.keys()[0].id, "tile1");
    assert_eq!(keys.keys()[6].usual, Some(Press::VolumeDown));
    assert_eq!(fault(inputs.open("nexus:BAR", &Options::new(), &soon())), Fault::NotAllowed);
    assert_eq!(fault(keys.take_keys(&BTreeSet::from(["invalid".into()]), &soon())), Fault::NotAllowed);
    keys.take_keys(&BTreeSet::from(["tile1".into(), "tile6".into()]), &soon()).unwrap();
    draw(&*dev).unwrap();
    tap(&screen, 10);
    prime(&*keys);
    assert_eq!(screen.flushes.load(Ordering::SeqCst), 0);
    dev.set_option(TOUCH, &OptionValue::Switch(true), &soon()).unwrap();
    prime(&*keys);
    assert_eq!(screen.flushes.load(Ordering::SeqCst), 0, "touch cannot run on a stale frame");
    draw(&*dev).unwrap();
    prime(&*keys);
    assert_eq!(screen.flushes.load(Ordering::SeqCst), 1, "contacts from before opt-in must be discarded");
    tap(&screen, 77);
    tap(&screen, 76);
    click(&*keys, 0);
    tap(&screen, 640);
    click(&*keys, 5);
    tap(&screen, 0);
    keys.take_keys(&BTreeSet::new(), &soon()).unwrap();
    prime(&*keys);
    assert!(screen.inputs.lock().unwrap().is_empty());
    dev.set_option(SWITCH, &OptionValue::Switch(false), &soon()).unwrap();
    tap(&screen, 0);
    prime(&*keys);
    assert_eq!(screen.inputs.lock().unwrap().len(), 2);
    assert_eq!(screen.commands(), BYE);
    dev.close();
    assert_eq!(fault(keys.next_key(&soon())), Fault::ConnectionLost);
    assert!(inputs.find().unwrap().is_empty());
}

#[test]
fn media_gaps_noisy_reports_and_partial_swipes_do_not_trigger_a_click() {
    let (family, screen) = setup();
    let options = Options::from([
        (SWITCH.into(), OptionValue::Switch(true)),
        (TOUCH.into(), OptionValue::Switch(true)),
        (LAYOUT.into(), pick("media")),
    ]);
    let dev = Family::<dyn ScreenDevice>::open(&family, "nexus:BAR", &options, &soon()).unwrap().unwrap();
    draw(&*dev).unwrap();
    let keys = listen(&family);
    keys.take_keys(&BTreeSet::new(), &soon()).unwrap();
    prime(&*keys);
    tap(&screen, 77);
    tap(&screen, 641);
    let mut noise = contact(0, 20);
    noise[2] = 0x22;
    screen.inputs.lock().unwrap().extend([
        contact(0, 10),
        contact(1, 10),
        contact(1, 31),
        contact(0, 31),
        contact(1, 10),
        noise,
        contact(0, 10),
        contact(1, 10),
        contact(3, 10),
        contact(0, 10),
        contact(1, 10),
        vec![1, 2, 0x21, 0, 0, 0, 10, 0],
        contact(0, 10),
    ]);
    for (x, expected) in [(240, 8), (0, 6), (175, 7), (295, 9), (505, 10), (640, 11)] {
        tap(&screen, x);
        click(&*keys, expected);
    }
    let stop = Stop::new();
    stop.request();
    assert_eq!(fault(keys.next_key(&Limit::new(Duration::from_secs(1), &stop))), Fault::Stopped);
    keys.close();
    draw(&*dev).unwrap();
    assert!(screen.commands().is_empty());
    dev.release(&soon()).unwrap();
    assert_eq!(screen.commands(), BYE);
}

#[test]
fn a_swipe_changes_page_without_tapping_or_replacing_the_saved_starting_page() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(true));
    let keys = listen(&family);
    dev.set_option(TOUCH, &OptionValue::Switch(true), &soon()).unwrap();
    dev.set_option(LAYOUT, &pick("performance"), &soon()).unwrap();
    keys.take_keys(&BTreeSet::from(["tile1".into()]), &soon()).unwrap();
    draw(&*dev).unwrap();
    prime(&*keys);
    screen.inputs.lock().unwrap().extend([contact(1, 170), contact(1, 90), contact(0, 90)]);
    assert_eq!(keys.next_key(&Limit::time_only(Duration::from_millis(200))).unwrap(), None);
    tap(&screen, 12);
    prime(&*keys);
    draw(&*dev).unwrap();
    prime(&*keys);
    tap(&screen, 12);
    click(&*keys, 6);
    assert_eq!(dev.options()[2].value, pick("performance"));
    screen.inputs.lock().unwrap().extend([contact(1, 170), contact(1, 250), contact(0, 250)]);
    assert_eq!(keys.next_key(&Limit::time_only(Duration::from_millis(200))).unwrap(), None);
    draw(&*dev).unwrap();
    prime(&*keys);
    tap(&screen, 12);
    click(&*keys, 0);
    let frames = screen.shown.lock().unwrap();
    assert!(frames[0] != frames[1] && frames[0] == frames[2]);
}

#[test]
fn every_declared_widget_and_button_label_can_be_selected_without_stored_writes() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(true));
    assert_eq!(fault(dev.set_option(LAYOUT, &pick("unknown"), &soon())), Fault::NotAllowed);
    assert_eq!(fault(dev.set_option("nexus.tile7", &pick("MUTE"), &soon())), Fault::NotAllowed);
    assert_eq!(fault(dev.set_option("nexus.tile1", &pick("untrusted"), &soon())), Fault::NotAllowed);
    dev.set_option(LAYOUT, &pick("custom"), &soon()).unwrap();
    let options = dev.options();
    assert!(options.iter().all(|opt| !opt.is_kept && !opt.reopens && opt.kind.fits(&opt.value)));
    let tiles: Vec<_> = options.iter().filter(|o| o.id.starts_with("nexus.tile")).collect();
    assert_eq!(tiles.len(), 6);
    let OptionKind::Choice(items) = &tiles[0].kind else { panic!("expected a tile picker") };
    assert!(items.iter().any(|item| item.id == "MUTE"));
    for (index, item) in items.iter().enumerate() {
        let option = tiles[index % 6];
        dev.set_option(&option.id, &pick(&item.id), &soon()).unwrap();
        assert_eq!(dev.options().iter().find(|o| o.id == option.id).unwrap().value, pick(&item.id));
    }
    assert!(screen.is_untouched());
    draw(&*dev).unwrap();
    assert!(screen.commands().is_empty());
}

#[test]
fn an_unrelated_input_collection_never_becomes_a_source_of_key_events() {
    for (usage_page, usage, input_len) in [(1, 6, 512), (1, 2, 512), (7, 1, 512), (0x0c, 1, 0), (0x0c, 1, 7), (0x0c, 1, 513)] {
        let info = HidInfo { usage_page, usage, input_len, ..plugged(NEXUS, 1, Some("BAR")) };
        let hid = Hid::with(vec![info]);
        let family = NexusFamily::new(hid.clone());
        let _dev = connect(&family, OptionValue::Switch(true));
        let touch: &dyn Family<dyn KeyDevice> = &family;
        assert!(touch.find().unwrap().is_empty());
        assert!(touch.open("nexus:BAR", &Options::new(), &soon()).unwrap().is_none());
        assert_eq!(hid.opened.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn a_blank_tile_and_partial_contacts_from_previous_layouts_are_inert() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(true));
    let keys = listen(&family);
    keys.take_keys(&BTreeSet::from(["tile1".into(), "tile2".into()]), &soon()).unwrap();
    dev.set_option(TOUCH, &OptionValue::Switch(true), &soon()).unwrap();
    draw(&*dev).unwrap();
    prime(&*keys);
    screen.inputs.lock().unwrap().push_back(contact(1, 160));
    prime(&*keys);
    dev.set_option(LAYOUT, &pick("custom"), &soon()).unwrap();
    dev.set_option("nexus.tile1", &pick("blank"), &soon()).unwrap();
    dev.set_option("nexus.tile2", &pick("STREAM"), &soon()).unwrap();
    draw(&*dev).unwrap();
    prime(&*keys);
    screen.inputs.lock().unwrap().push_back(contact(0, 160));
    tap(&screen, 0);
    prime(&*keys);
    tap(&screen, 160);
    click(&*keys, 1);
    dev.release(&soon()).unwrap();
    tap(&screen, 160);
    prime(&*keys);
    assert_eq!(screen.inputs.lock().unwrap().len(), 2);
}

#[test]
fn software_brightness_preserves_alpha_and_black_frames_cannot_trigger_buttons() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(true));
    let keys = listen(&family);
    dev.set_option(TOUCH, &OptionValue::Switch(true), &soon()).unwrap();
    dev.set_option(LAYOUT, &pick("media"), &soon()).unwrap();
    draw(&*dev).unwrap();
    dev.set_brightness(50, &soon()).unwrap();
    let level = "nexus.brightness";
    assert_eq!(dev.options().iter().find(|o| o.id == level).unwrap().value, OptionValue::Number(50));
    draw(&*dev).unwrap();
    dev.set_option(level, &OptionValue::Number(0), &soon()).unwrap();
    draw(&*dev).unwrap();
    {
        let frames = screen.shown.lock().unwrap();
        assert_eq!(frames.len(), 3);
        for (i, &channel) in frames[0].iter().enumerate() {
            if i % 4 == 3 {
                assert_eq!((frames[1][i], frames[2][i]), (255, 255));
            } else {
                assert_eq!((frames[1][i], frames[2][i]), (channel.div_ceil(2), 0));
            }
        }
    }
    tap(&screen, 10);
    prime(&*keys);
    assert_eq!(screen.flushes.load(Ordering::SeqCst), 0);
    dev.set_brightness(100, &soon()).unwrap();
    draw(&*dev).unwrap();
    prime(&*keys);
    assert!(screen.inputs.lock().unwrap().is_empty());
    tap(&screen, 10);
    click(&*keys, 6);
    assert!(screen.commands().is_empty());
    dev.release(&soon()).unwrap();
    assert_eq!(screen.commands(), BYE);
}

#[test]
fn weighted_custom_tiles_share_calibration_with_taps_and_ignore_hidden_bindings() {
    let (family, screen) = setup();
    let saved = Options::from([
        (SWITCH.into(), OptionValue::Switch(true)),
        (TOUCH.into(), OptionValue::Switch(true)),
        (LAYOUT.into(), pick("custom")),
        ("nexus.count".into(), OptionValue::Number(2)),
        ("nexus.width1".into(), OptionValue::Number(3)),
        ("nexus.tile1".into(), pick("button")),
        ("nexus.label1".into(), pick("Desk + mic!")),
        ("nexus.color1".into(), OptionValue::Color(Rgb::new(127, 215, 82))),
        ("nexus.tile2".into(), pick("cpu.load")),
        ("nexus.label2".into(), pick("CPU %")),
        ("nexus.tile6".into(), pick("MUTE")),
    ]);
    let dev = Family::<dyn ScreenDevice>::open(&family, "nexus:BAR", &saved, &soon()).unwrap().unwrap();
    for (key, value) in &saved {
        assert_eq!(&dev.options().iter().find(|o| &o.id == key).unwrap().value, value);
    }
    let keys = listen(&family);
    keys.take_keys(&BTreeSet::from(["tile1".into(), "tile2".into(), "tile6".into()]), &soon()).unwrap();
    draw(&*dev).unwrap();
    prime(&*keys);
    // Three quarters of the display is 480px. In the 400..510 touch segment,
    // raw 458 maps to pixel 479 and raw 459 maps to 480.
    let frame = screen.shown.lock().unwrap()[0].clone();
    let row = &frame.as_chunks::<4>().0[10 * 640..11 * 640];
    assert_eq!(row[480], [40, 55, 76, 255]);
    assert!(frame.as_chunks::<4>().0.contains(&[127, 215, 82, 255]));
    for (x, expected) in [(0, 0), (458, 0), (459, 1), (640, 1)] {
        tap(&screen, x);
        click(&*keys, expected);
    }
    dev.set_option("nexus.label1", &pick("Desk + mic?"), &soon()).unwrap();
    tap(&screen, 50);
    prime(&*keys);
    draw(&*dev).unwrap();
    prime(&*keys);
    assert!(screen.shown.lock().unwrap()[1] != frame);
    dev.set_option("nexus.label1", &pick("Desk + mic!"), &soon()).unwrap();
    dev.set_option("nexus.label2", &pick("New title"), &soon()).unwrap();
    draw(&*dev).unwrap();
    assert!(screen.shown.lock().unwrap()[2] != frame);
    dev.set_option("nexus.tile2", &pick("blank"), &soon()).unwrap();
    draw(&*dev).unwrap();
    prime(&*keys);
    tap(&screen, 640);
    prime(&*keys);
    assert!(screen.commands().is_empty());
}

#[test]
fn malformed_custom_settings_are_ignored_on_open_and_rejected_live_without_a_partial_change() {
    use OptionValue::{Number, Switch};
    let (family, screen) = setup();
    let invalid = Options::from([
        ("nexus.label1".into(), pick("New\nline")),
        ("nexus.label2".into(), pick(&"X".repeat(33))),
        ("nexus.label3".into(), pick("λ")),
        ("nexus.label0".into(), pick("bad")),
        ("nexus.width1".into(), Number(0)),
        ("nexus.width2".into(), Number(4)),
        ("nexus.width99".into(), Number(1)),
        ("nexus.count".into(), Number(i32::MIN)),
        ("nexus.brightness".into(), Number(i32::MAX)),
        ("nexus.color1".into(), Switch(true)),
        ("nexus.history".into(), Number(1)),
    ]);
    let dev = Family::<dyn ScreenDevice>::open(&family, "nexus:BAR", &invalid, &soon()).unwrap().unwrap();
    let before = dev.options();
    assert!(before.iter().all(|o| o.value == o.usual));
    for (id, value) in &invalid {
        assert_eq!(fault(dev.set_option(id, value, &soon())), Fault::NotAllowed);
    }
    assert_eq!(dev.options(), before);
    dev.set_option("nexus.label1", &pick(&"X".repeat(32)), &soon()).unwrap();
    dev.set_option("nexus.label1", &pick(""), &soon()).unwrap();
    assert_eq!(dev.options(), before);
    assert!(screen.is_untouched());
}

#[test]
fn saved_pages_round_trip_and_draw_specific_sensors_without_writing_device_settings() {
    let (family, screen) = setup();
    let code = "N1|Lab~2desk~1~0|#102030|2g,#0011ff,temp@block~2water,Flow~3 in|1l,#de1234,time,|";
    let saved = Options::from([(LAYOUT.into(), pick("page3")), ("nexus.page3".into(), pick(code))]);
    let dev = Family::<dyn ScreenDevice>::open(&family, "nexus:BAR", &saved, &soon()).unwrap().unwrap();
    let options = dev.options();
    let OptionKind::Choice(pages) = &options[2].kind else { panic!("page choices") };
    assert!(pages.iter().any(|p| p.id == "page3" && p.name == "Page 3 · Lab/desk|~"));
    for (id, value) in &saved {
        let setting = options.iter().find(|o| &o.id == id).unwrap();
        assert!(!setting.is_kept && !setting.reopens && setting.kind.fits(value));
        assert_eq!(&setting.value, value);
    }
    draw(&*dev).unwrap();
    assert!(screen.is_untouched());
    dev.set_option(SWITCH, &OptionValue::Switch(true), &soon()).unwrap();
    let mut sample = SensorSnapshot::default();
    let paint = |s: &SensorSnapshot| dev.show_status(s, WallClock::default(), false, &soon()).unwrap();
    paint(&sample);
    sample.values.insert("other/water".into(), 25.);
    paint(&sample);
    sample.values.insert("block/water".into(), 0.);
    paint(&sample);
    let frames = screen.shown.lock().unwrap();
    assert!(frames[0] == frames[1] && frames[1] != frames[2]);
    let pixels = frames[2].as_chunks::<4>().0;
    assert_eq!(pixels[0], [16, 32, 48, 255]);
    assert_eq!(pixels[640 * 6 + 426], [40, 55, 76, 255]);
    assert!(pixels.contains(&[0, 17, 255, 255]));
    assert!(pixels.contains(&[222, 18, 52, 255]));
    assert_eq!(screen.packets().len(), 3 * 121);
    assert!(screen.commands().is_empty());
}

#[test]
fn saved_pages_skip_empty_slots_and_navigation_never_runs_a_key_assignment() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(true));
    let keys = listen(&family);
    keys.take_keys(&BTreeSet::from(["tile1".into(), "tile2".into()]), &soon()).unwrap();
    dev.set_option(TOUCH, &OptionValue::Switch(true), &soon()).unwrap();
    dev.set_option("nexus.page2", &pick("N1|Home|#080808|1n,#00ff33,text,PLAY|1n,#fffaaa,page5,Studio|"), &soon()).unwrap();
    dev.set_option("nexus.page5", &pick("N1|Studio|#000011|1n,#001111,prev,Back|"), &soon()).unwrap();
    dev.set_option(LAYOUT, &pick("page2"), &soon()).unwrap();
    let paint = || {
        draw(&*dev).unwrap();
        prime(&*keys);
        screen.shown.lock().unwrap().last().unwrap().clone()
    };
    let tap_page = |x| {
        tap(&screen, x);
        assert_eq!(keys.next_key(&Limit::time_only(Duration::from_millis(200))).unwrap(), None);
    };
    let home = paint();
    tap_page(0);
    assert!(paint() == home);
    tap_page(640);
    // This contact was queued before the new frame. It cannot navigate back.
    tap(&screen, 0);
    let studio = paint();
    assert!(studio != home && screen.inputs.lock().unwrap().is_empty());
    tap_page(0);
    assert!(paint() == home);
    assert_eq!(dev.options()[2].value, pick("page2"));
    dev.set_option("nexus.page5", &pick(""), &soon()).unwrap();
    assert!(paint() == home);
    tap_page(640);
    assert!(paint() == home);
    dev.set_option("nexus.page2", &pick(""), &soon()).unwrap();
    assert!(paint() != home);
    tap(&screen, 0);
    prime(&*keys);
    assert!(screen.commands().is_empty());
}

#[test]
fn bad_page_codes_cannot_partially_replace_the_active_screen_or_enable_touch() {
    let (family, screen) = setup();
    let dev = connect(&family, OptionValue::Switch(false));
    let id = "nexus.page1";
    let code = "N1|Workstation|#090f1a|2n,#4be2ce,cpu.temp,CPU|2n,#bfa0ff,gpu.temp,GPU|1n,#65bfff,time,|";
    dev.set_option(id, &pick(code), &soon()).unwrap();
    let before = dev.options();
    for bad in [
        "N1|Empty|#090f1a|".to_owned(),
        format!("N1|Many|#090f1a|{}", "1g,#ffffff,time,|".repeat(7)),
        code.replace("CPU", &"A".repeat(33)),
        code.replace("CPU", "A~5"),
        code.replace("CPU", "test/desk"),
        code.replace("CPU", "CPU\n"),
        code.replace("CPU", "🚀"),
        code.replace("cpu.temp", "temp@"),
        code.replace("cpu.temp", "button"),
        code.replace("cpu.temp", "media"),
        code.replace("cpu.temp", "macro"),
        code.replace("2n", "0n"),
        code.replace("2n", "4n"),
        code.replace("2n", "2?"),
        code.replace("N1", "N2"),
        code.replace("#090f1a", "#FFF"),
        code.replace("#65bfff", "#gggggg"),
        code.repeat(3),
    ] {
        assert_eq!(fault(dev.set_option(id, &pick(&bad), &soon())), Fault::NotAllowed, "{bad}");
    }
    assert_eq!(dev.options(), before);
    dev.close();
    let saved = Options::from([(id.into(), pick("broken")), (LAYOUT.into(), pick("page1"))]);
    let next = Family::<dyn ScreenDevice>::open(&family, "nexus:BAR", &saved, &soon()).unwrap().unwrap();
    assert_eq!(next.options().iter().find(|o| o.id == id).unwrap().value, pick(""));
    draw(&*next).unwrap();
    assert!(screen.is_untouched());
}
