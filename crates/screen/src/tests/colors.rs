// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{
    color::Rgb,
    config::ScreenConfig,
    screen::Typeface,
    sensor::{SensorInfo, SensorKind, ids},
};

use super::{
    files::{Random, hsv},
    gallery::known,
    pictures,
};
use crate::{
    canvas::{Canvas, Pixel},
    dial::{Dial, HEAT_STEPS, STEPS, Scale},
    letters::Letters,
    painter::Painter,
    palette::Palette,
    scene::{Face, Scene},
    shade,
};

fn apart(a: f64, b: f64) -> f64 {
    ((a - b + 540.0) % 360.0 - 180.0).abs()
}

#[test]
fn any_colours_give_a_readable_face() {
    let mut random = Random(5);
    let mut any = || match random.below(4) {
        0 => Rgb::new(random.next() as u8, random.next() as u8, random.next() as u8),
        1 => {
            let v = random.next() as u8;
            Rgb::new(v, v, v)
        }
        _ => Rgb::new(random.below(3) as u8 * 127, random.below(3) as u8 * 127, random.below(3) as u8 * 127),
    };
    for i in 0..3000 {
        let mut config = ScreenConfig { accent: any(), text: any(), background: any(), ..ScreenConfig::default() };
        if i % 10 == 0 {
            (config.text, config.accent) = (config.background, config.background);
        }
        for p in [Palette::new(&config), Palette::on_picture(&config)] {
            for words in [p.text, p.muted, p.for_words(p.accent), p.for_words(p.second), p.for_words(p.hot)] {
                assert!(shade::contrast(words, p.back) >= 4.45, "{words} on {}", p.back);
            }
            for shape in [p.accent, p.second, p.warm, p.hot] {
                assert!(shade::contrast(shape, p.back) >= 2.95, "{shape} on {}", p.back);
            }
            // There, but quiet. The least is for red text on black.
            assert!((1.04..=3.2).contains(&shade::contrast(p.track, p.back)), "{} on {}", p.track, p.back);
        }
    }
}

#[test]
fn good_colours_are_left_alone() {
    let p = Palette::new(&ScreenConfig::default());
    assert_eq!((p.back, p.text, p.accent), (Rgb::BLACK, Rgb::WHITE, Rgb::new(0x4C, 0xC2, 0xFF)));
    assert_eq!((p.warm, p.hot), (Rgb::new(0xFF, 0xB2, 0x2E), Rgb::new(0xFF, 0x4B, 0x3A)));
}

#[test]
fn the_two_colours_of_dual_are_far_apart_and_neither_looks_hot() {
    for hue in (0..360).step_by(5) {
        let p = Palette::new(&ScreenConfig { accent: hsv(hue as f32, 0.8, 0.95), ..ScreenConfig::default() });
        let (first, second) = (shade::hue(p.accent).unwrap(), shade::hue(p.second).unwrap());
        assert!((55.0..=125.0).contains(&apart(first, second)), "{hue}: {first:.0} and {second:.0}");
        assert!(apart(second, 50.0) > 45.0, "{hue}: {second:.0}");
    }
    assert!(shade::hue(Palette::new(&ScreenConfig { accent: Rgb::WHITE, ..ScreenConfig::default() }).second).is_some());
}

#[test]
fn heat_ends_in_red_and_never_passes_through_grey() {
    for accent in [0x4CC2FF, 0x3DE07C, 0xB47CFF, 0x2040FF, 0xFF40A0u32] {
        let [_, r, g, b] = accent.to_be_bytes();
        let p = Palette::new(&ScreenConfig { accent: Rgb::new(r, g, b), ..ScreenConfig::default() });
        assert_eq!(p.heated(p.accent, 0.0), p.accent);
        assert!((0..=20).all(|heat| shade::hue(p.heated(p.accent, f64::from(heat) / 20.0)).is_some()));
        assert!((65.0..=85.0).contains(&shade::hue(p.heated(p.accent, 0.5)).unwrap())); // amber
        assert!((15.0..=40.0).contains(&shade::hue(p.heated(p.accent, 1.0)).unwrap())); // red
    }
}

#[test]
fn a_reading_is_readable_on_any_picture() {
    let mut painter = Painter::new();
    let mut canvas = Canvas::new();
    let nothing = Dial { label: String::new(), value: Some(String::new()), unit: "", fill: 0, heat: 0 };
    let yellow = Rgb::new(255, 255, 0);
    let backs: [Vec<Pixel>; 6] = [
        pictures::white(),
        pictures::busy(),
        pictures::solid(Rgb::BLACK),
        pictures::solid(Rgb::WHITE),
        pictures::solid(yellow),
        pictures::landscape(),
    ];
    for picture in backs {
        for text in [Rgb::WHITE, Rgb::BLACK, Rgb::new(0xFF, 0xD0, 0x40), Rgb::new(0x20, 0x30, 0x90), Rgb::new(0x80, 0x80, 0x80)] {
            let palette = Palette::on_picture(&ScreenConfig { text, ..ScreenConfig::default() });
            let face =
                Face::Image { backdrop: Rgb::BLACK, is_missing: false, picture: None, reading: Some(nothing.clone()), overlay: vec![] };
            painter.draw(&mut canvas, &Scene { palette, face, phase: None }, Some(&picture));
            for i in (340 * 480..442 * 480).step_by(3).filter(|i| (100..380).contains(&(i % 480))) {
                let [r, g, b, _] = canvas.pixels[i];
                let behind = Rgb::new(r, g, b);
                assert!(shade::contrast(palette.text, behind) > 4.0, "{text}: {} on {behind}", palette.text);
            }
        }
    }
}

#[test]
fn classic_faces_distinguish_volts_from_amps() {
    let mut painter = Painter::new();
    let palette = Palette::new(&ScreenConfig::default());
    for face in ["gauge", "dual", "image"] {
        let draw = |unit| {
            let dial = Dial { label: "Rail".into(), value: Some("12.1".into()), unit, ..Dial::default() };
            let face = match face {
                "gauge" => Face::Gauge(dial),
                "dual" => Face::Dual(dial, Dial::default()),
                _ => Face::Image { backdrop: Rgb::BLACK, is_missing: false, picture: None, reading: Some(dial), overlay: vec![] },
            };
            let mut canvas = Canvas::new();
            painter.draw(&mut canvas, &Scene { palette, face, phase: None }, None);
            canvas.pixels
        };
        let [bare, volts, amps] = ["", "V", "A"].map(draw);
        assert!(volts != bare && amps != bare && volts != amps, "{face}");
    }
}

#[test]
fn the_mains_voltage_arc_covers_the_input_range_without_changing_rail_scales() {
    let id = "psu:1/voltage.in";
    let info =
        [SensorInfo::new(id, "Input voltage", SensorKind::Voltage), SensorInfo::new("psu:1/12v.voltage", "Rail", SensorKind::Voltage)];
    let mains = Scale::of(id, &info);
    let fill = [70., 110., 230., 253., 300.].map(|v| mains.read(Some(v), false).fill);
    assert!(fill.windows(2).all(|p| p[0] < p[1]), "{fill:?}");
    assert_eq!(fill[4], STEPS);
    assert_eq!(Scale::of("psu:1/12v.voltage", &info).read(Some(14.), false).fill, STEPS);
}

#[test]
fn readings_become_short_texts() {
    let cases = [
        (ids::COOLANT, 31.6, false, "32", "°"),
        (ids::COOLANT, 31.6, true, "89", "°"),
        (ids::CPU_TEMPERATURE, 97.0, true, "207", "°"),
        (ids::COOLER_PROBE, -4.6, false, "−5", "°"),
        (ids::COOLER_PROBE, -0.2, false, "0", "°"),
        (ids::CPU_LOAD, 99.6, true, "100", "%"),
        (ids::PUMP_RPM, 2254.0, false, "2250", "RPM"),
        (ids::GPU_POWER, 386.4, false, "386", "W"),
        ("cpu.clock", 5512.0, false, "5.5", "GHz"),
        ("other.load", 12.0, false, "12", "%"),
        ("other.rpm", 12.0, false, "10", "RPM"),
        ("other.power", 12.0, false, "12", "W"),
        ("other", 12.0, false, "12", "°"),
    ];
    for (id, value, fahrenheit, text, unit) in cases {
        let scale = Scale::of(id, &known());
        let dial = scale.read(Some(value), fahrenheit);
        assert_eq!((dial.value.as_deref(), dial.unit), (Some(text), unit), "{id}");
        assert!(dial.fill <= STEPS);
        assert_eq!(scale.read(None, fahrenheit).value, None);
    }
}

#[test]
fn sensors_have_short_names() {
    let cases = [
        (ids::COOLANT, "Coolant"),
        (ids::CPU_TEMPERATURE, "CPU"),
        ("cooler.fan3.rpm", "Fan 3"),
        ("cooler.fan9.rpm", "Fan 9"),
        ("gpu.hotspot", "GPU hot spot"),
        ("unheard.of", "unheard.of"),
    ];
    for (id, name) in cases {
        assert_eq!(Scale::of(id, &known()).label, name);
    }
}

#[test]
fn only_temperatures_get_hot() {
    let heat = |id: &str, value: f64| Scale::of(id, &known()).read(Some(value), false).heat;
    assert_eq!((heat(ids::COOLANT, 38.0), heat(ids::COOLANT, 53.0)), (0, HEAT_STEPS));
    assert_eq!((heat(ids::CPU_TEMPERATURE, 70.0), heat(ids::CPU_TEMPERATURE, 100.0)), (0, HEAT_STEPS));
    assert!((HEAT_STEPS / 3..=HEAT_STEPS * 2 / 3).contains(&heat(ids::COOLANT, 46.0)));
    for id in [ids::CPU_LOAD, ids::PUMP_RPM, ids::GPU_POWER, "cpu.clock"] {
        assert_eq!(heat(id, 1e9), 0);
    }
}

#[test]
fn the_typeface_has_every_sign_it_is_asked_for() {
    let letters = Letters::load(Typeface::Plain);
    // The colon, the minus and the degree sign are drawn by hand.
    for c in "0123456789.%W ABCDEFGHIJKLMNOPQRSTUVWXYZ…-_/()+ÄÖÜÉÑ".chars() {
        assert!(letters.has(c), "{c}");
    }
    assert!((letters.width("8") - 0.53).abs() < 0.003, "{}", letters.width("8"));
}

/// Bahnschrift could be missing. The others are plainer, but must work.
#[test]
fn other_typefaces_can_stand_in() {
    let mut painted = 0;
    // What fontconfig finds is different on every PC. The narrow one is narrower than all that Windows has, so it has less ink.
    // So does a light one: 6,350 in the thinnest that was tried, DejaVu Sans ExtraLight.
    #[cfg(target_os = "linux")]
    let faces = [
        ("plain", Typeface::Plain, 0.5, 10_000),
        ("light", Typeface::Light, 0.5, 5_000),
        ("mono", Typeface::Mono, 0.5, 10_000),
        ("narrow", Typeface::Narrow, 0.4, 8_000),
    ]
    .map(|(name, face, width, ink)| (name, Letters::load(face), width, ink));
    #[cfg(windows)]
    let faces =
        [("SegUIVar.ttf", [("wght", 600.0), ("opsz", 36.0)].as_slice()), ("seguisb.ttf", &[]), ("segoeuib.ttf", &[]), ("arialbd.ttf", &[])]
            .into_iter()
            .filter_map(|(file, axes)| Some((file, Letters::read_only(file, axes)?, 0.5, 10_000)));
    for (file, letters, narrowest, least) in faces {
        assert!((narrowest..0.7).contains(&letters.width("8")), "{file}: {}", letters.width("8"));
        let mut canvas = Canvas::new();
        letters.figures(&mut canvas, "2047", [240.0, 240.0], 150.0, Rgb::WHITE);
        letters.words(&mut canvas, "Coolant", [240.0, 400.0], 36.0, 236.0, Rgb::WHITE);
        let ink = canvas.pixels.iter().map(|p| u32::from(p[0])).sum::<u32>() / 255;
        assert!((least..40_000).contains(&ink), "{file}: {ink}");
        painted += 1;
    }
    assert!(painted >= 2);
    // With no typeface at all, everything else is still drawn.
    let mut canvas = Canvas::new();
    Letters::default().figures(&mut canvas, "12:34", [240.0, 240.0], 150.0, Rgb::WHITE);
    Letters::default().words(&mut canvas, "Coolant", [240.0, 400.0], 36.0, 236.0, Rgb::WHITE);
}

/// The fonts for Chinese, Japanese and Korean come several to a file, and with those languages they are the usual ones.
#[cfg(target_os = "linux")]
#[test]
fn a_typeface_can_be_one_of_several_in_a_file() {
    use crate::letters::file_and_place;
    assert_eq!(file_and_place("1 /usr/share/fonts/Noto Sans.ttc"), Some(("/usr/share/fonts/Noto Sans.ttc", 1)));
    assert_eq!(file_and_place("262144 /a.otf"), Some(("/a.otf", 0)), "the fourth style of the only font");
    assert_eq!(file_and_place(""), None);

    let answer = std::process::Command::new("fc-match").args(["-f", "%{index} %{file}", "sans-serif"]).output().expect("fontconfig");
    let answer = String::from_utf8(answer.stdout).expect("a file name");
    let (file, place) = file_and_place(&answer).expect("a font");
    let single = std::fs::read(file).expect("the font");
    let alone = Letters::read_one(&single, place, &[]).expect("figures");
    if single.starts_with(b"ttcf") {
        return;
    }
    // An empty font first, and then this one. What its tables are at is counted from the beginning of the file.
    let (empty, second) = (20u32, 32u32);
    let mut several = b"ttcf\0\x01\0\0\0\0\0\x02".to_vec();
    several.extend([empty, second].map(u32::to_be_bytes).concat());
    several.extend(b"\0\x01\0\0\0\0\0\0\0\0\0\0");
    several.extend(&single);
    for table in 0..usize::from(u16::from_be_bytes([single[4], single[5]])) {
        let at = second as usize + 12 + table * 16 + 8;
        let old = u32::from_be_bytes(several[at..at + 4].try_into().expect("four bytes"));
        several[at..at + 4].copy_from_slice(&(old + second).to_be_bytes());
    }
    assert!(Letters::read_one(&several, 0, &[]).is_none(), "the empty one");
    let found = Letters::read_one(&several, 1, &[]).expect("the second font");
    assert_eq!((found.width("2047"), found.has('W')), (alone.width("2047"), true));
}

#[test]
fn shapes_that_leave_the_picture_are_cut() {
    let letters = Letters::load(Typeface::Plain);
    let mut canvas = Canvas::new();
    for at in [[0.0, 0.0], [480.0, 480.0], [-300.0, 240.0], [240.0, 900.0], [1e9, -1e9], [f32::NAN, 0.0]] {
        letters.figures(&mut canvas, "−8:8", at, 200.0, Rgb::WHITE);
        letters.words(&mut canvas, "Coolant", at, 200.0, 2000.0, Rgb::WHITE);
        canvas.disc(at, 50.0, Rgb::WHITE);
        canvas.ring(at, 50.0, 9.0, Rgb::WHITE);
        canvas.line(at, [240.0, 240.0], 9.0, Rgb::WHITE);
    }
    assert!(canvas.pixels.iter().all(|p| p[3] == 255));
}
