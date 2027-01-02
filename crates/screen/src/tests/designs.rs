// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use nocue_core::{
    color::Rgb,
    config::{ScreenConfig, ScreenFace, Slide},
    screen::{
        Align, Background, ClockStyle, Coloring, Design, Element, ElementKind, Framing, Gradient, MAX_ELEMENTS, MAX_WORDS, Pattern,
        ScreenMedia, ScreenRenderer, Typeface, WallClock,
    },
    sensor::{SensorInfo, SensorKind, ids},
};

use super::{
    files::Random,
    gallery::{Shot, evening, face, preview, showing_design},
    pictures,
};
use crate::{
    Renderer,
    canvas::{Canvas, Pixel},
    design::{LOOP, Part, compose::FRAME},
    designs,
    media::{Frame, Media},
    painter::Painter,
    renderer::cut_round,
    scene::Face,
    shade,
};

fn at(design: &Design, seconds: f64, values: &[(&str, f64)]) -> Shot {
    let mut shot = Shot::new("", ScreenConfig { design: design.clone(), ..face(ScreenFace::Design) }, values);
    shot.time = Duration::from_secs_f64(seconds);
    shot.sensors.at = Duration::from_secs(seconds as u64);
    shot
}

fn only(element: Element) -> Design {
    Design { elements: vec![element], ..Design::default() }
}

fn number(sensor: &str, height: u32) -> Element {
    Element { kind: ElementKind::Number, sensor_id: sensor.into(), height, ..Element::default() }
}

fn parts(renderer: &mut Renderer, shot: &Shot) -> Vec<Part> {
    match renderer.compose(&shot.input()).face {
        Face::Design { parts, .. } | Face::Image { overlay: parts, .. } => parts,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_built_in_designs_keep_to_the_limits_and_to_usual_sensors() {
    let all = designs();
    assert!(all.len() >= 6);
    assert_eq!(all.iter().map(|design| design.name.clone()).collect::<HashSet<_>>().len(), all.len());
    let usual = [
        ids::COOLANT,
        ids::CPU_TEMPERATURE,
        ids::GPU_TEMPERATURE,
        ids::CPU_LOAD,
        ids::GPU_LOAD,
        ids::MEMORY_LOAD,
        "", // a decoration
    ];
    for design in all {
        assert_eq!(design.clone().within_limits(), design, "{}", design.name);
        assert!(design.elements.iter().all(|element| usual.contains(&element.sensor_id.as_str())), "{}", design.name);
    }
}

/// The corners of the picture are never seen, and next to the rim there is no room for anything that has to be read.
#[test]
fn nothing_written_leaves_the_circle() {
    let hot =
        [(ids::COOLANT, 58.0), (ids::CPU_TEMPERATURE, 100.0), (ids::GPU_TEMPERATURE, 88.0), (ids::CPU_LOAD, 100.0), (ids::GPU_LOAD, 100.0)];
    for mut design in designs() {
        let is_written = |kind: ElementKind| matches!(kind, ElementKind::Number | ElementKind::Text | ElementKind::Clock);
        design.elements.retain(|element| is_written(element.kind) && element.clock != ClockStyle::Hands);
        design.elements.iter_mut().for_each(|element| element.glow = 0);
        design.background = Background::default();
        for fahrenheit in [false, true] {
            let mut renderer = Renderer::new();
            let shot = Shot { fahrenheit, ..at(&design, 5.0, &hot) };
            renderer.compose(&shot.input());
            renderer.render_pixels(&shot.input());
            // Not cut by the circle, so from the picture for the screen.
            let written = preview(&mut renderer, &shot);
            for (i, pixel) in written.iter().enumerate().filter(|(_, pixel)| pixel[1] > 100) {
                let (x, y) = ((i % 480) as f32 - 239.5, (i / 480) as f32 - 239.5);
                assert!(x.hypot(y) < 232.0, "{}: {x},{y} {pixel:?}", design.name);
            }
        }
    }
}

#[test]
fn numbers_show_what_the_user_wants() {
    let mut r = Renderer::new();
    let mut show = |element: Element, value: f64| {
        let id = element.sensor_id.clone();
        match parts(&mut r, &at(&only(element), 1.0, &[(&id, value)])).remove(0) {
            Part::Number(number) => number,
            other => panic!("{other:?}"),
        }
    };
    let usual = show(number(ids::COOLANT, 80), 31.6);
    assert_eq!((usual.value.as_deref(), usual.unit, usual.name.as_str(), usual.height), (Some("32"), "°", "Coolant", 80.0));
    let own = show(Element { text: Some("Water".into()), hides_unit: true, x: -50, y: 60, ..number(ids::COOLANT, 0) }, 31.6);
    assert_eq!((own.unit, own.name.as_str(), own.x, own.y), ("", "Water", -50.0, 60.0));
    assert_eq!(show(Element { text: Some(String::new()), ..number(ids::COOLANT, 0) }, 31.6).name, "");
    // Its colour follows the reading, if that is wanted.
    let shades = vec![Rgb::new(0, 0, 255), Rgb::new(255, 0, 0)];
    let mut colored = |coloring: Coloring, value: f64| {
        let element = Element { colors: shades.clone(), coloring, low: Some(0.0), high: Some(100.0), ..number(ids::COOLANT, 0) };
        show(element, value).style.color
    };
    assert_eq!(colored(Coloring::Along, 90.0), shades[0]);
    assert_eq!((colored(Coloring::Reading, 0.0), colored(Coloring::Reading, 100.0)), (shades[0], shades[1]));
    assert_eq!(colored(Coloring::Heat, 30.0), shades[0]);
    assert!(colored(Coloring::Heat, 55.0).r > 200);
}

#[test]
fn every_kind_of_sensor_can_be_shown() {
    let kinds = [
        (SensorKind::Temperature, 41.4, "41", "°"),
        (SensorKind::Load, 12.0, "12", "%"),
        (SensorKind::Battery, 87.0, "87", "%"),
        (SensorKind::Speed, 1234.0, "1230", "RPM"),
        (SensorKind::Power, 212.4, "212", "W"),
        (SensorKind::Clock, 5512.0, "5.5", "GHz"),
        (SensorKind::Voltage, 1.254, "1.25", "V"),
        (SensorKind::Voltage, 12.08, "12.1", "V"),
        (SensorKind::Voltage, -11.94, "−11.9", "V"),
        (SensorKind::Current, 7.04, "7.0", "A"),
        (SensorKind::Switch, 1.0, "YES", ""),
        (SensorKind::Switch, 0.0, "NO", ""),
    ];
    for (kind, value, text, unit) in kinds {
        let mut shot = at(&only(number("psu:ABC/x", 90)), 1.0, &[("psu:ABC/x", value)]);
        shot.info = vec![SensorInfo::new("psu:ABC/x", "12 V rail", kind)];
        let mut r = Renderer::new();
        let Part::Number(number) = parts(&mut r, &shot).remove(0) else { panic!() };
        assert_eq!((number.value.as_deref(), number.unit, number.name.as_str()), (Some(text), unit, "12 V rail"));
        assert!(preview(&mut r, &shot).iter().filter(|pixel| pixel[0] > 200).count() > 800, "{text}");
    }
    // Whatever the driver calls it, and also on a PC without such a sensor.
    for (id, name) in [
        (ids::CPU_CLOCK, "CPU clock"),
        (ids::CPU_POWER, "CPU power"),
        (ids::GPU_CLOCK, "GPU clock"),
        (ids::GPU_FAN_RPM, "GPU fan"),
        (ids::GPU_HOTSPOT, "GPU hot spot"),
        (ids::GPU_MEMORY_TEMPERATURE, "GPU memory"),
    ] {
        for info in [vec![], vec![SensorInfo::new(id, "Something longer (from Windows)", SensorKind::Temperature)]] {
            let shot = Shot { info, ..at(&only(number(id, 90)), 1.0, &[]) };
            let Part::Number(number) = parts(&mut Renderer::new(), &shot).remove(0) else { panic!() };
            assert_eq!(number.name, name);
        }
    }
    // The coolant of one of several coolers, and a sensor that is gone: its serial number is nobody's business.
    for (id, name) in [("commander-core:SECRET/coolant", "Coolant"), ("commander-core:SECRET/fan3.rpm", "fan3.rpm")] {
        let shot = Shot { info: vec![], ..at(&only(number(id, 90)), 1.0, &[]) };
        let Part::Number(number) = parts(&mut Renderer::new(), &shot).remove(0) else { panic!() };
        assert_eq!(number.name, name);
    }
}

fn any(random: &mut Random, wild: bool) -> Design {
    use ElementKind::*;
    let sensors = [ids::COOLANT, ids::CPU_TEMPERATURE, ids::CPU_LOAD, "", "nobody.knows"];
    let color = |random: &mut Random| Rgb::new(random.next() as u8, random.next() as u8, random.next() as u8);
    let within =
        |random: &mut Random, most: usize| if wild && random.below(4) == 0 { random.next() as u32 } else { random.below(most) as u32 };
    let place = |random: &mut Random| if wild && random.below(5) == 0 { random.next() as i32 } else { random.below(400) as i32 - 200 };
    let texts = ["Hello", "", "a\u{301}🔥 温度", "W", "\u{0}\n\u{202E}x", "A rather long text that never ends and goes on and on"];
    let element = |random: &mut Random| Element {
        kind: [Number, Arc, Bar, Liquid, Graph, Text, Clock][random.below(7)],
        x: place(random),
        y: place(random),
        width: within(random, 480),
        height: within(random, 200),
        thickness: within(random, 60),
        from: place(random),
        sweep: place(random).wrapping_mul(2),
        segments: within(random, 70),
        sensor_id: sensors[random.below(5)].into(),
        low: [None, Some(20.0), Some(f64::NAN), Some(1e300)][random.below(if wild { 4 } else { 2 })],
        high: [None, Some(80.0), Some(f64::INFINITY), Some(-5.0)][random.below(if wild { 4 } else { 2 })],
        text: [None, Some(texts[random.below(6)].to_string())][random.below(2)].clone(),
        is_name_above: random.below(2) == 0,
        hides_unit: random.below(2) == 0,
        align: [Align::Middle, Align::Left, Align::Right][random.below(3)],
        typeface: [Typeface::Plain, Typeface::Light, Typeface::Narrow, Typeface::Mono][random.below(4)],
        colors: (0..random.below(6)).map(|_| color(random)).collect(),
        coloring: [Coloring::Along, Coloring::Reading, Coloring::Heat][random.below(3)],
        track: (random.below(2) == 0).then(|| color(random)),
        glow: within(random, 101) as u8,
        motion: within(random, 4) as u8,
        seconds: within(random, 90),
        clock: [ClockStyle::Time, ClockStyle::Seconds, ClockStyle::Date, ClockStyle::Hands][random.below(4)],
    };
    Design {
        accent: color(random),
        second: color(random),
        text: color(random),
        background: Background {
            color: color(random),
            second: color(random),
            gradient: [Gradient::None, Gradient::Down, Gradient::Round][random.below(3)],
            pattern: [Pattern::None, Pattern::Lines, Pattern::Grid, Pattern::Dots][random.below(4)],
            ..Background::default()
        },
        elements: (0..random.below(if wild { 20 } else { 7 })).map(|_| element(random)).collect(),
        ..Design::default()
    }
}

/// Only what has changed is drawn again. The result must not show it.
#[test]
fn a_design_looks_as_if_all_of_it_was_drawn_anew() {
    let mut random = Random(21);
    let film = [Frame::jpeg(&pictures::landscape(), 90), Frame::png(&pictures::sticker())];
    let media = [Media::still(pictures::sticker()), Media::animation(film.map(|frame| (frame, Duration::from_millis(700))).into(), None)]
        .map(|media| Arc::new(media) as Arc<dyn ScreenMedia>);
    for round in 0..if cfg!(debug_assertions) { 6 } else { 60 } {
        let mut design = any(&mut random, false);
        let (mut renderer, mut time) = (Renderer::new(), 5.0);
        let (mut values, mut behind) = ([30.0, 60.0, 40.0], None);
        for _ in 0..12 {
            time += [0.0333, 0.2, 1.0, 7.0][random.below(4)];
            if random.below(2) == 0 {
                values[random.below(3)] = random.below(1000) as f64 / 10.0;
            }
            match random.below(8) {
                0 => design.background = any(&mut random, false).background,
                1 => behind = media.get(random.below(3)),
                _ => {}
            }
            let mut shot = at(&design, time, &[(ids::COOLANT, values[0]), (ids::CPU_TEMPERATURE, values[1]), (ids::CPU_LOAD, values[2])]);
            shot.media = behind.cloned();
            let kept = preview(&mut renderer, &shot);
            let scene = renderer.compose(&shot.input());
            let picture = scene.picture().zip(behind).map(|(picture, media)| {
                let mut pixels = vec![[0; 4]; 480 * 480];
                assert!(media.as_any().downcast_ref::<Media>().unwrap().read(picture.frame, &mut pixels));
                pixels
            });
            assert_eq!(picture.is_some(), behind.is_some());
            let (mut canvas, mut anew) = (Canvas::new(), vec![[0; 4]; 480 * 480]);
            Painter::new().draw(&mut canvas, &scene, picture.as_deref());
            cut_round(&canvas.pixels, &mut anew);
            assert!(kept == anew, "round {round} at {time}: {design:?}");
        }
    }
}

/// As in an editor, where one thing changes at a time and the preview has to follow. Also says which setting matters for what.
#[test]
fn every_single_change_is_seen_at_once() {
    use ElementKind::*;
    type Change = (&'static str, fn(&mut Element));
    let changes: [Change; 23] = [
        ("x", |e| e.x += 20),
        ("y", |e| e.y += 20),
        ("width", |e| e.width = 40),
        ("height", |e| e.height = 50),
        ("thickness", |e| e.thickness = 25),
        ("from", |e| e.from = 40),
        ("sweep", |e| e.sweep = -90),
        ("segments", |e| e.segments = 9),
        ("sensor", |e| e.sensor_id = ids::CPU_LOAD.into()),
        ("low", |e| e.low = Some(-50.0)),
        ("high", |e| e.high = Some(200.0)),
        ("text", |e| e.text = Some("Other".into())),
        ("name", |e| e.is_name_above = true),
        ("unit", |e| e.hides_unit = true),
        ("align", |e| e.align = Align::Right),
        // As high as the plain one, so that nothing else changes with it.
        ("typeface", |e| e.typeface = Typeface::Light),
        ("colors", |e| e.colors[0] = Rgb::new(255, 0, 0)),
        ("coloring", |e| e.coloring = Coloring::Reading),
        ("track", |e| e.track = Some(Rgb::new(0, 0, 255))),
        ("glow", |e| e.glow = 90),
        ("motion", |e| e.motion = 1),
        ("seconds", |e| e.seconds = 8),
        ("clock", |e| e.clock = ClockStyle::Date),
    ];
    let base = Element {
        x: -30,
        y: 10,
        width: 200,
        sensor_id: ids::COOLANT.into(),
        low: Some(0.0),
        high: Some(100.0),
        align: Align::Left,
        colors: vec![Rgb::new(0, 200, 0), Rgb::new(200, 200, 0)],
        ..Element::default()
    };
    let show = |renderer: &mut Renderer, element: &Element| {
        let shot =
            |second: u32| at(&only(element.clone()), second.into(), &[(ids::COOLANT, 30.0 + f64::from(second)), (ids::CPU_LOAD, 70.0)]);
        (1..=5).for_each(|second| _ = renderer.compose(&shot(second).input()));
        preview(renderer, &shot(5))
    };
    for (kind, expected) in [
        (Number, "x y width height sensor text name unit align typeface colors coloring glow"),
        (Arc, "x y width thickness from sweep segments sensor low high colors coloring track glow"),
        (Bar, "x y width height segments sensor low high colors coloring track glow"),
        (Liquid, "x y width sensor low high colors coloring track motion"),
        (Graph, "x y width height thickness sensor low high colors coloring glow seconds"),
        // Its colour can depend on a reading too.
        (Text, "x y width height text align typeface colors coloring glow"),
        (Clock, "x y width height text align typeface colors coloring glow clock"),
    ] {
        let text = (kind == Text).then(|| "Some words".to_string());
        let base = Element { kind, text, ..base.clone() };
        let mut seen = Vec::new();
        for (name, change) in changes {
            let (mut renderer, mut other) = (Renderer::new(), base.clone());
            change(&mut other);
            let before = show(&mut renderer, &base);
            // Time goes on for this one, but for the graph nothing else is new.
            let after = show(&mut renderer, &other);
            assert!(after == show(&mut Renderer::new(), &other), "{kind:?}: {name}");
            if after != before {
                seen.push(name);
            }
        }
        assert_eq!(seen.join(" "), expected, "{kind:?}");
    }
}

/// Whatever is in a file from the internet, it is drawn in no time or not at all.
#[test]
fn no_design_is_too_odd() {
    // Many times as long as usual, but far from being a burden.
    const MOST: Duration = Duration::from_millis(250);
    let time = |action: &mut dyn FnMut()| {
        let start = Instant::now();
        action();
        start.elapsed()
    };
    let mut random = Random(99);
    let mut slowest = Duration::ZERO;
    for round in 0..if cfg!(debug_assertions) { 40 } else { 250 } {
        let design = any(&mut random, true);
        let safe = design.clone().within_limits();
        // NaN is not equal to itself, but there is none any more.
        assert_eq!(safe.clone().within_limits(), safe);
        assert!(safe.elements.len() <= MAX_ELEMENTS);
        let drawn = |design: &Design| Renderer::new().compose(&at(design, 3.0, &[(ids::COOLANT, 31.0)]).input());
        let over = |design: &Design| {
            let shot = Shot::new("", ScreenConfig { overlay: design.elements.clone(), ..face(ScreenFace::Image) }, &[(ids::COOLANT, 31.0)]);
            Renderer::new().compose(&shot.input())
        };
        // Whoever has forgotten to make it safe: this comes before anything is drawn, because that could take any amount of memory.
        assert!(drawn(&design) == drawn(&safe) && over(&design) == over(&safe));
        let overlay = ScreenConfig { overlay: design.elements.clone(), ..face(ScreenFace::Image) };
        let mut shot = at(&design, 3.0, &[(ids::COOLANT, [31.0, f64::NAN, -1e300, 1e300][round % 4]), (ids::CPU_LOAD, 50.0)]);
        shot.clock = WallClock { hour: 255, minute: 255, second: 255, millisecond: u16::MAX, ..WallClock::default() };
        for config in [shot.config.clone(), overlay] {
            shot.config = config;
            let mut renderer = Renderer::new();
            for seconds in [3.0, 3.1, 64.0] {
                shot.time = Duration::from_secs_f64(seconds);
                let mut took = time(&mut || _ = renderer.render_pixels(&shot.input()));
                // Other programs may have been in the way, but hardly each time.
                for _ in 0..5 {
                    if took >= MOST {
                        took = took.min(time(&mut || _ = Renderer::new().render_pixels(&shot.input())));
                    }
                }
                assert!(took < MOST, "{took:?}: {:?}", shot.config);
                slowest = slowest.max(took);
                let next = renderer.next_change(&shot.input());
                assert!((Duration::from_nanos(1)..=Duration::from_secs(3600)).contains(&next), "{next:?}");
            }
        }
    }
    println!("the slowest design takes {slowest:?}");
}

fn liquid(motion: u8) -> Design {
    only(Element { kind: ElementKind::Liquid, sensor_id: ids::COOLANT.into(), motion, ..Element::default() })
}

#[test]
fn a_movement_is_drawn_once_and_then_repeated() {
    let turning = Element { kind: ElementKind::Arc, sweep: 90, motion: 2, ..Element::default() };
    for design in [liquid(1), only(turning)] {
        let mut r = Renderer::new();
        let mut show = |frame: u32| {
            let seconds = (FRAME * frame + Duration::from_micros(100)).as_secs_f64();
            r.render_jpeg(&at(&design, seconds, &[(ids::COOLANT, 40.0)]).input())
        };
        // It begins at once, so the glide of the first reading is no matter.
        let frames = if cfg!(debug_assertions) { [0, 60, 120] } else { [1, 90, 179] };
        let first = frames.map(&mut show);
        assert!(first[0] != first[1] && first[1] != first[2]);
        for (frame, picture) in frames.into_iter().zip(&first) {
            assert!(Arc::ptr_eq(picture, &show(u32::from(LOOP) + frame)), "{frame}");
        }
    }
    // At most 30 frames a second, and none at all when it stands still.
    let next = |design: &Design, seconds: f64| {
        let (mut r, shot) = (Renderer::new(), at(design, seconds, &[(ids::COOLANT, 40.0)]));
        r.render_jpeg(&shot.input());
        r.next_change(&shot.input())
    };
    assert!((Duration::from_millis(1)..=FRAME).contains(&next(&liquid(1), 2.01)));
    assert!(next(&liquid(0), 2.0) > Duration::from_millis(500));
    assert_eq!(next(&only(Element { kind: ElementKind::Arc, ..Element::default() }), 2.0), Duration::from_secs(3600));
}

#[test]
fn turning_segmented_arcs_cross_the_loop_boundary_smoothly() {
    let blue = Rgb::new(0, 100, 255);
    for (sweep, colors) in [(180, vec![blue]), (360, vec![blue, Rgb::WHITE]), (-360, vec![blue])] {
        let design = only(Element { kind: ElementKind::Arc, sweep, segments: 10, motion: 1, colors, ..Element::default() });
        let mut r = Renderer::new();
        let frame = |n: u16| {
            let mut shot = at(&design, 0.0, &[]);
            shot.time = FRAME * u32::from(n);
            preview(&mut r, &shot)
        };
        let [before, last, first] = [LOOP - 2, LOOP - 1, LOOP].map(frame);
        let difference =
            |a: &[Pixel], b: &[Pixel]| a.as_flattened().iter().zip(b.as_flattened()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>();
        let normal = difference(&before, &last);
        let wrap = difference(&last, &first);
        assert!(normal > 0 && wrap > 0 && wrap < 2 * normal, "{sweep} degrees, {normal} then {wrap}");
    }
}

#[test]
fn a_liquid_stands_as_high_as_its_reading() {
    let mut r = Renderer::new();
    for (value, part) in [(20.0, 0.0), (30.0, 0.25), (50.0, 0.75), (60.0, 1.0)] {
        let design = Design { accent: Rgb::new(0, 200, 0), second: Rgb::new(0, 200, 0), ..liquid(0) };
        let picture = preview(&mut Renderer::new(), &at(&design, 1.0, &[(ids::COOLANT, value)]));
        // In the middle column. The waves take a few pixels.
        let high = (0..480).filter(|y| picture[y * 480 + 240][1] > 60).count() as f64 / 480.0;
        assert!((high - part).abs() < 0.03, "{value}: {high}");
    }
    let empty = preview(&mut r, &at(&liquid(1), 1.0, &[]));
    assert!(empty.iter().all(|pixel| pixel[..3] == [0; 3]));
}

/// Never a zero, which would look like a reading.
#[test]
fn a_missing_reading_is_a_dash_and_fills_nothing() {
    for typeface in [Typeface::Plain, Typeface::Light, Typeface::Narrow, Typeface::Mono] {
        let nameless = Element { text: Some(String::new()), typeface, ..number(ids::COOLANT, 120) };
        let picture = preview(&mut Renderer::new(), &at(&only(nameless), 1.0, &[]));
        let high = (0..480).filter(|y| picture[y * 480..][..480].iter().any(|pixel| pixel[1] > 60)).count();
        assert!((6..25).contains(&high), "{typeface:?}: {high}");
    }
    for (kind, segments) in [(ElementKind::Arc, 0), (ElementKind::Arc, 12), (ElementKind::Bar, 0), (ElementKind::Bar, 12)] {
        let (colors, track) = (vec![Rgb::new(255, 0, 0)], Some(Rgb::new(0, 0, 255)));
        let design =
            only(Element { kind, segments, height: 40, sensor_id: ids::COOLANT.into(), colors, track, glow: 50, ..Element::default() });
        let red = |values: &[(&str, f64)]| {
            let picture = preview(&mut Renderer::new(), &at(&design, 1.0, values));
            picture.iter().filter(|pixel| pixel[0] > 60).count()
        };
        assert_eq!(red(&[]), 0, "{kind:?}");
        assert!(red(&[(ids::COOLANT, 45.0)]) > 1000, "{kind:?}");
        // In one piece it is never quite empty: the lowest reading is a dot.
        assert!(segments > 0 || red(&[(ids::COOLANT, 5.0)]) > 100, "{kind:?}");
    }
}

fn graph(seconds: u32) -> Design {
    only(Element { kind: ElementKind::Graph, sensor_id: ids::CPU_LOAD.into(), seconds, ..Element::default() })
}

fn points(renderer: &mut Renderer, design: &Design, at_second: u64, value: Option<f64>) -> Vec<Option<u16>> {
    let mut shot = at(design, at_second as f64 + 0.3, &value.map(|value| (ids::CPU_LOAD, value)).into_iter().collect::<Vec<_>>());
    shot.sensors.at = Duration::from_secs(at_second);
    match parts(renderer, &shot).remove(0) {
        Part::Graph(graph) => graph.points,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_graph_remembers_the_last_minute() {
    let (mut r, design) = (Renderer::new(), graph(10));
    let high = |percent: f64| Some((percent / 100.0 * 1920.0) as u16);
    for second in 0..=14 {
        points(&mut r, &design, second, Some(second as f64 * 5.0));
    }
    let now = points(&mut r, &design, 14, Some(70.0));
    assert_eq!(now, (4..=14).map(|second| high(f64::from(second) * 5.0)).collect::<Vec<_>>());
    // One reading that is late leaves no gap. A sensor that is gone for a while does.
    let later = points(&mut r, &design, 16, Some(80.0));
    assert_eq!(later[8..], [high(70.0), high(70.0), high(80.0)]);
    for second in 17..=22 {
        points(&mut r, &design, second, None);
    }
    let gap = points(&mut r, &design, 23, Some(10.0));
    assert_eq!((gap[3], &gap[4..10], gap[10]), (high(80.0), [None; 6].as_slice(), high(10.0)));
    // After the PC was asleep, or when the caller begins again, there is nothing old in it.
    assert_eq!(points(&mut r, &design, 5000, Some(50.0))[..10], [None; 10]);
    assert_eq!(points(&mut r, &design, 1, Some(50.0))[9..], [None, high(50.0)]);
    // Ten minutes are not ten times as much work.
    assert_eq!(points(&mut Renderer::new(), &graph(600), 1, None).len(), 121);
}

#[test]
fn readings_glide_and_nothing_visible_is_missed() {
    // Something written whose colour follows a reading.
    let colored = |kind: ElementKind, y: i32| Element {
        text: Some("Load".into()),
        colors: vec![Rgb::new(0, 200, 0), Rgb::new(255, 0, 0)],
        coloring: Coloring::Reading,
        ..Element { kind, y, sensor_id: ids::CPU_LOAD.into(), ..Element::default() }
    };
    let own = [ElementKind::Clock, ElementKind::Text].map(|kind| Design { name: format!("{kind:?}"), ..only(colored(kind, 0)) });
    for design in designs().into_iter().chain(own).filter(|design| design.elements.iter().all(|element| element.motion == 0)) {
        let mut r = Renderer::new();
        let mut now = 10.0;
        let shot = |now: f64| {
            let values: Vec<(&str, f64)> = evening(f64::from((now * 1.0) as u32)).into_iter().collect();
            let mut shot = at(&design, now, &values);
            shot.clock = WallClock { second: (now as u32 % 60) as u8, millisecond: ((now % 1.0) * 1000.0) as u16, ..shot.clock };
            shot
        };
        let mut frames = 0;
        while now < if cfg!(debug_assertions) { 13.0 } else { 20.0 } {
            let scene = r.compose(&shot(now).input());
            let next = r.next_change(&shot(now).input()).as_secs_f64();
            assert!(next >= 0.0009, "{next}");
            // Up to the next reading, which nobody can know about.
            let end = (now + next - 0.034).min(now.floor() + 1.0);
            let mut t = now;
            while t < end {
                assert_eq!(scene, r.compose(&shot(t).input()), "{} at {t}, drawn at {now}", design.name);
                t += 0.004;
            }
            now += next.min(1.0);
            frames += 1;
        }
        assert!(frames < 400, "{}: {frames}", design.name);
    }
}

#[test]
fn a_clock_ticks_no_more_often_than_it_has_to() {
    let next = |clock: ClockStyle| {
        let mut shot = at(&only(Element { kind: ElementKind::Clock, clock, ..Element::default() }), 1.0, &[]);
        shot.clock = WallClock { second: 23, millisecond: 400, ..shot.clock };
        let mut r = Renderer::new();
        r.render_pixels(&shot.input());
        r.next_change(&shot.input())
    };
    assert_eq!([ClockStyle::Time, ClockStyle::Date].map(next), [Duration::from_millis(36_600); 2]);
    assert_eq!([ClockStyle::Seconds, ClockStyle::Hands].map(next), [Duration::from_millis(600); 2]);
}

#[test]
fn an_unchanged_design_costs_nothing() {
    for design in designs() {
        let mut r = Renderer::new();
        let still = Design { elements: design.elements.into_iter().map(|e| Element { motion: 0, ..e }).collect(), ..design };
        let first = r.render_jpeg(&at(&still, 5.0, &evening(0.0)).input());
        assert!(Arc::ptr_eq(&first, &r.render_jpeg(&at(&still, 5.5, &evening(0.0)).input())), "{}", still.name);
    }
}

/// More readings over a picture, each where the user wants it, and readable whatever is behind them.
#[test]
fn readings_can_be_put_anywhere_on_a_picture() {
    let own = |sensor: &str, x: i32, y: i32, text: &str| Element { x, y, text: Some(text.into()), ..number(sensor, 44) };
    let overlay =
        vec![own(ids::COOLANT, -110, -60, "Water"), own(ids::CPU_TEMPERATURE, 110, -60, ""), own(ids::GPU_TEMPERATURE, 0, 120, "Graphics")];
    let values = [(ids::COOLANT, 88.0), (ids::CPU_TEMPERATURE, 88.0), (ids::GPU_TEMPERATURE, 88.0)];
    let shot = |picture: Vec<Pixel>, overlay: &[Element]| {
        let config = ScreenConfig { overlay: overlay.to_vec(), ..face(ScreenFace::Image) };
        Shot::new("", config, &values).showing(picture)
    };
    for picture in [pictures::white(), pictures::busy(), pictures::solid(Rgb::BLACK), pictures::landscape()] {
        let without = preview(&mut Renderer::new(), &shot(picture.clone(), &[]));
        let with = preview(&mut Renderer::new(), &shot(picture, &overlay));
        for (x, y) in [(130, 180), (350, 180), (240, 360)] {
            // Around the figures: white ones, and next to them something dark enough.
            let near = |i: &usize| (i % 480).abs_diff(x) < 34 && (i / 480).abs_diff(y) < 24;
            let colors: Vec<Rgb> = (0..480 * 480).filter(near).map(|i| Rgb::new(with[i][0], with[i][1], with[i][2])).collect();
            let white = colors.iter().filter(|c| **c == Rgb::WHITE).count();
            assert!(white > 300, "{x},{y}: {white}");
            let mut behind: Vec<f64> = colors.iter().filter(|c| c.g < 250).map(|c| shade::contrast(Rgb::WHITE, *c)).collect();
            behind.sort_by(f64::total_cmp);
            assert!(behind[behind.len() / 2] > 3.0, "{x},{y}: {}", behind[behind.len() / 2]);
        }
        // Everything else is the picture as it was.
        let untouched = |x: usize, y: usize| with[y * 480 + x] == without[y * 480 + x];
        assert!(untouched(240, 20) && untouched(240, 240) && untouched(30, 300) && untouched(450, 300));
    }
}

#[test]
fn a_design_can_have_a_picture_behind_it() {
    let mut design = only(number(ids::COOLANT, 60));
    design.background =
        Background { color: Rgb::new(0, 0, 90), second: Rgb::new(0, 90, 0), gradient: Gradient::Down, dim: 50, ..design.background };
    let shot = at(&design, 1.0, &[(ids::COOLANT, 30.0)]).showing(pictures::sticker());
    let picture = preview(&mut Renderer::new(), &shot);
    // The picture at half its brightness, and the gradient where it is clear.
    assert_eq!(picture[330 * 480 + 240][..3], [127, 108, 30]);
    let (top, bottom) = (picture[20 * 480 + 240], picture[460 * 480 + 240]);
    assert!(top[2] > 35 && top[1] < 10 && bottom[1] > 35 && bottom[2] < 10, "{top:?} {bottom:?}");
}

#[test]
fn there_is_always_something_to_see() {
    let written = |config: ScreenConfig| {
        let picture = preview(&mut Renderer::new(), &Shot::new("", config, &[]));
        picture.iter().filter(|pixel| pixel[1] > 90).count()
    };
    assert!(written(face(ScreenFace::Design)) > 2000);
    let empty = Design { name: "Mine".into(), ..Design::default() };
    assert!(written(ScreenConfig { design: empty, ..face(ScreenFace::Design) }) > 2000);
    assert!(written(face(ScreenFace::Slides)) > 2000);
    let nested = Slide { screen: face(ScreenFace::Slides), ..Slide::default() };
    assert!(written(ScreenConfig { slides: vec![nested], ..face(ScreenFace::Slides) }) > 2000);
    // Readings without a picture are something to see. There is no message across them.
    let overlay = vec![number(ids::COOLANT, 40)];
    let alone = preview(&mut Renderer::new(), &Shot::new("", ScreenConfig { overlay, ..face(ScreenFace::Image) }, &[(ids::COOLANT, 30.0)]));
    assert!(alone[210 * 480 + 60..210 * 480 + 180].iter().all(|pixel| pixel[1] == 0));
}

#[test]
fn a_list_goes_round_and_round() {
    let id = |n: u8| Some(format!("{n:032}"));
    let framing = Framing { zoom: 150, ..Framing::default() };
    let slide = |seconds: u32, screen: ScreenConfig| Slide { seconds, screen };
    let list = ScreenConfig {
        rotation: 90,
        brightness: 40,
        slides: vec![
            slide(5, face(ScreenFace::Clock)),
            slide(0, ScreenConfig { media_id: id(1), framing, ..face(ScreenFace::Image) }),
            slide(4, ScreenConfig { design: designs().remove(0), ..face(ScreenFace::Design) }),
        ],
        ..face(ScreenFace::Slides)
    };
    let mut r = Renderer::new();
    for (seconds, expected, left, picture) in [
        (0.0, 0, 5.0, None),
        (4.9, 0, 0.1, None),
        (5.0, 1, 1.0, id(1)),
        (6.0, 2, 4.0, None),
        (9.5, 2, 0.5, None),
        (10.0, 0, 5.0, None),
        (1_000_006.25, 2, 3.75, None),
    ] {
        let time = Duration::from_secs_f64(seconds);
        let (shown, rest) = list.on_show(time);
        assert_eq!((shown, rest), (&list.slides[expected].screen, Duration::from_secs_f64(left)), "{seconds}");
        assert_eq!(list.picture(time), picture.as_deref().map(|id| (id, framing)));
        let shot = Shot { time, ..Shot::new("", list.clone(), &[]) };
        assert!(r.next_change(&shot.input()) <= Duration::from_secs_f64(left));
        // The same picture as if it was the only one, but turned like the screen itself.
        let alone = Shot { config: ScreenConfig { rotation: 90, ..list.slides[expected].screen.clone() }, ..shot.clone() };
        assert_eq!(r.render_jpeg(&shot.input()), Renderer::new().render_jpeg(&alone.input()));
    }
    // Nothing to go through, and one that is on show for ever.
    assert_eq!(face(ScreenFace::Slides).on_show(Duration::from_secs(7)).1, Duration::MAX);
    assert_eq!(face(ScreenFace::Gauge).on_show(Duration::from_secs(7)).1, Duration::MAX);
}

#[test]
fn settings_become_safe_whatever_they_were() {
    let mut random = Random(8);
    let mut config = ScreenConfig {
        design: any(&mut random, true),
        overlay: vec![Element::default(); 40],
        framing: Framing { zoom: 0, x: i32::MIN, y: i32::MAX, turn: 725 },
        ..face(ScreenFace::Slides)
    };
    config.design.name = "x".repeat(900);
    config.design.background.media_id = Some("../../secret".into());
    let slide = Slide { seconds: 0, screen: ScreenConfig { slides: vec![Slide::default()], ..config.clone() } };
    config.slides = vec![
        slide,
        Slide { seconds: u32::MAX, screen: ScreenConfig { face: ScreenFace::Design, slides: vec![Slide::default(); 3], ..config.clone() } },
    ];
    config.slides.extend(vec![Slide::default(); 60]);
    let safe = config.with_safe_designs();
    assert_eq!(safe.framing, Framing { zoom: 10, x: -50_000, y: 50_000, turn: 5 });
    assert_eq!((safe.overlay.len(), safe.slides.len()), (MAX_ELEMENTS, 20));
    assert_eq!((safe.design.name.len(), safe.design.background.media_id.as_deref()), (MAX_WORDS, None));
    // The one that was a list itself is gone, and so are the lists in the others.
    assert!(safe.slides.iter().all(|slide| slide.screen.face != ScreenFace::Slides && slide.screen.slides.is_empty()));
    assert_eq!(safe.slides[0].seconds, 86_400);
    assert_eq!(safe.clone().with_safe_designs(), safe);
}

/// It would be of little use if it began with nothing each time.
#[test]
fn a_graph_in_a_list_remembers_what_happened_while_it_was_away() {
    let slide = |seconds: u32, screen: ScreenConfig| Slide { seconds, screen };
    let shown = ScreenConfig { design: graph(10), ..face(ScreenFace::Design) };
    let list = ScreenConfig { slides: vec![slide(10, face(ScreenFace::Clock)), slide(5, shown)], ..face(ScreenFace::Slides) };
    let mut r = Renderer::new();
    for second in 0..=10u64 {
        let mut shot = Shot::new("", list.clone(), &[(ids::CPU_LOAD, 5.0 * second as f64)]);
        (shot.time, shot.sensors.at) = (Duration::from_millis(second * 1000 + 100), Duration::from_secs(second));
        let scene = r.compose(&shot.input());
        if second == 10 {
            let Face::Design { parts, .. } = scene.face else { panic!() };
            let Part::Graph(graph) = &parts[0] else { panic!() };
            assert!(graph.points.iter().all(Option::is_some) && graph.points.is_sorted(), "{:?}", graph.points);
        }
    }
}

/// Older versions of noCUE read these settings too.
#[test]
fn settings_without_any_of_this_look_as_before() {
    let json = serde_json::to_string(&ScreenConfig::default()).unwrap();
    for new in ["framing", "overlay", "design", "slides"] {
        assert!(!json.contains(new), "{json}");
    }
    let config = ScreenConfig {
        slides: vec![Slide { screen: ScreenConfig { design: designs().remove(1), ..face(ScreenFace::Design) }, ..Slide::default() }],
        ..face(ScreenFace::Slides)
    };
    let json = serde_json::to_string(&config).unwrap();
    assert_eq!(serde_json::from_str::<ScreenConfig>(&json).unwrap(), config);
    // As somebody would write it by hand.
    let short = r##"{"face":"design","design":{"elements":[{"kind":"arc","sensorId":"cpu.load","colors":["#FF0000"]},{"kind":"text","text":"Hi"}]}}"##;
    let config: ScreenConfig = serde_json::from_str(short).unwrap();
    assert_eq!(parts(&mut Renderer::new(), &Shot::new("", config, &[(ids::CPU_LOAD, 5.0)])).len(), 2);
}

/// By their names, so that a design from anywhere shows what it means.
#[test]
fn showing_a_design_needs_nothing_but_the_design() {
    for design in designs() {
        let mut shot = showing_design(design);
        shot.info.clear();
        let mut renderer = Renderer::new();
        let composed = parts(&mut renderer, &shot);
        let elements = &shot.config.design.elements;
        assert_eq!(composed.len(), elements.len());
        for (element, part) in elements.iter().zip(&composed).filter(|(e, _)| e.kind == ElementKind::Number) {
            let Part::Number(number) = part else { panic!("{part:?}") };
            let label = element.text.as_deref().unwrap_or_else(|| match element.sensor_id.as_str() {
                ids::COOLANT => "Coolant",
                ids::CPU_TEMPERATURE => "CPU",
                ids::GPU_TEMPERATURE => "GPU",
                id => panic!("Unexpected unlabelled sensor {id}"),
            });
            assert_eq!((number.name.as_str(), number.value.as_deref(), number.unit), (label, None, ""), "{}", shot.name);
        }
        // A background alone can light up the whole screen. Check the actual dashes and names.
        let picture = preview(&mut renderer, &shot);
        shot.config.design.elements.retain(|e| e.kind != ElementKind::Number);
        let without = preview(&mut renderer, &shot);
        assert!(picture.iter().zip(&without).filter(|(a, b)| a != b).count() > 100, "{}", shot.name);
    }
}
