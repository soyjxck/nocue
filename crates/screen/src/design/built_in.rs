// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{
    color::Rgb,
    screen::{Align, Background, ClockStyle, Coloring, Design, Element, ElementKind, Gradient, Pattern, Typeface},
    sensor::ids,
};

const fn rgb(hex: u32) -> Rgb {
    Rgb::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn design(name: &str, [accent, second, text]: [u32; 3], background: Background, elements: Vec<Element>) -> Design {
    Design { name: name.into(), author: "noCUE".into(), accent: rgb(accent), second: rgb(second), text: rgb(text), background, elements }
}

fn shaded(gradient: Gradient, color: u32, second: u32) -> Background {
    Background { color: rgb(color), second: rgb(second), gradient, ..Background::default() }
}

fn number(sensor: &str, x: i32, y: i32, height: u32) -> Element {
    Element { kind: ElementKind::Number, sensor_id: sensor.into(), x, y, height, ..Element::default() }
}

fn text(text: &str, x: i32, y: i32, height: u32) -> Element {
    Element { kind: ElementKind::Text, text: Some(text.into()), x, y, height, ..Element::default() }
}

/// Around the middle. The angles are in degrees from the top.
fn arc(sensor: &str, width: u32, thickness: u32, [from, sweep]: [i32; 2]) -> Element {
    Element { kind: ElementKind::Arc, sensor_id: sensor.into(), width, thickness, from, sweep, ..Element::default() }
}

fn bar(sensor: &str, y: i32, width: u32, height: u32) -> Element {
    Element { kind: ElementKind::Bar, sensor_id: sensor.into(), y, width, height, ..Element::default() }
}

fn colors<const N: usize>(all: [u32; N]) -> Vec<Rgb> {
    all.map(rgb).to_vec()
}

/// The designs that come with noCUE. All of them are ordinary data, so each is also an example.
pub fn designs() -> Vec<Design> {
    vec![aurora(), deep_water(), orbit(), phosphor(), rings(), pulse(), levels(), blocks(), whisper(), station_clock()]
}

/// A wide arc whose colour tells how warm it is, and a second reading in its opening.
fn aurora() -> Design {
    let elements = vec![
        Element {
            colors: colors([0x3AC8FF, 0x8F6BFF, 0xFF5C9E]),
            track: Some(rgb(0x20254A)),
            glow: 70,
            ..arc(ids::COOLANT, 456, 28, [225, 270])
        },
        number(ids::COOLANT, 0, -22, 132),
        Element { is_name_above: true, ..number(ids::CPU_TEMPERATURE, 0, 188, 40) },
    ];
    design("Aurora", [0x3AC8FF, 0xFF5C9E, 0xFFFFFF], shaded(Gradient::Round, 0x141A3C, 0x020207), elements)
}

/// The coolant is the liquid.
fn deep_water() -> Design {
    let liquid = Element {
        kind: ElementKind::Liquid,
        sensor_id: ids::COOLANT.into(),
        width: 480,
        colors: colors([0x082A66, 0x1267C9, 0x38C6F4]),
        motion: 1,
        ..Element::default()
    };
    let elements = vec![
        liquid,
        Element { text: Some(String::new()), ..number(ids::COOLANT, 0, -14, 150) },
        Element { height: 24, ..text("Coolant", 0, -128, 24) },
        Element { typeface: Typeface::Narrow, ..number(ids::CPU_TEMPERATURE, 0, 132, 40) },
    ];
    design("Deep water", [0x38C6F4, 0x1267C9, 0xFFFFFF], shaded(Gradient::Down, 0x0A1B33, 0x03060F), elements)
}

/// Like an instrument: thin rings, small pieces, and something that goes round.
fn orbit() -> Design {
    let scale = [210, 300];
    let elements = vec![
        Element { segments: 90, colors: colors([0x1B5B70]), ..arc("", 474, 4, [0, 360]) },
        Element { segments: 60, colors: colors([0x1CC8F0, 0x7DF3FF]), glow: 55, ..arc(ids::CPU_TEMPERATURE, 452, 20, scale) },
        Element { colors: colors([0xFFB02E, 0xFF7A2E]), glow: 35, ..arc(ids::COOLANT, 392, 7, scale) },
        Element { colors: colors([0x15495A]), ..arc("", 356, 2, [0, 360]) },
        Element { colors: colors([0x15495A, 0x7DF3FF]), motion: 1, ..arc("", 357, 3, [0, 110]) },
        Element { glow: 35, ..number(ids::CPU_TEMPERATURE, 0, -26, 104) },
        Element { typeface: Typeface::Narrow, colors: colors([0xFFB02E]), ..number(ids::COOLANT, -66, 100, 34) },
        Element { typeface: Typeface::Narrow, ..number(ids::GPU_TEMPERATURE, 66, 100, 34) },
    ];
    let background = Background { pattern: Pattern::Grid, ..shaded(Gradient::Round, 0x06202B, 0x01060A) };
    design("Orbit", [0x1CC8F0, 0x7DF3FF, 0xE8FBFF], background, elements)
}

/// An old terminal.
fn phosphor() -> Design {
    let mono = |element: Element| Element { typeface: Typeface::Mono, glow: 65, ..element };
    let mut elements = vec![mono(text("> Status_", -150, -158, 20))];
    elements[0].align = Align::Left;
    elements[0].x = -96;
    for (i, (sensor, name)) in
        [(ids::COOLANT, "Coolant"), (ids::CPU_TEMPERATURE, "CPU"), (ids::GPU_TEMPERATURE, "GPU")].into_iter().enumerate()
    {
        let y = -92 + 92 * i as i32;
        elements.push(mono(Element { align: Align::Left, ..text(name, -156, y + 6, 22) }));
        let nameless = Element { text: Some(String::new()), align: Align::Right, ..number(sensor, 156, y, 46) };
        elements.push(mono(nameless));
        elements.push(Element { segments: 26, glow: 25, ..bar(sensor, y + 40, 312, 9) });
    }
    let background = Background { pattern: Pattern::Lines, ..shaded(Gradient::Round, 0x0A2A17, 0x020A05) };
    design("Phosphor", [0x2FE46F, 0x9BFFB8, 0x7CFFA6], background, elements)
}

/// How busy the PC is, one inside the other.
fn rings() -> Design {
    let all = [
        (ids::CPU_LOAD, "CPU", 460, [0xFF3B6B, 0xFF8A5C]),
        (ids::GPU_LOAD, "GPU", 388, [0x35D07F, 0xB8F25A]),
        (ids::MEMORY_LOAD, "RAM", 316, [0x3E8BFF, 0x4FE3F5]),
    ];
    let mut elements = Vec::new();
    for (i, (sensor, name, width, shades)) in all.into_iter().enumerate() {
        elements.push(Element { colors: colors(shades), ..arc(sensor, width, 30, [0, 360]) });
        let y = -50 + 50 * i as i32;
        let own = colors([shades[1]]);
        elements.push(Element { align: Align::Right, colors: own.clone(), ..text(name, -14, y, 22) });
        let nameless = Element { text: Some(String::new()), align: Align::Left, ..number(sensor, 6, y, 34) };
        elements.push(Element { colors: own, ..nameless });
    }
    design("Rings", [0xFF3B6B, 0x4FE3F5, 0xFFFFFF], shaded(Gradient::None, 0x000000, 0x000000), elements)
}

/// The last minute.
fn pulse() -> Design {
    let graph = Element {
        kind: ElementKind::Graph,
        sensor_id: ids::CPU_TEMPERATURE.into(),
        y: 62,
        width: 384,
        height: 128,
        thickness: 5,
        seconds: 60,
        colors: colors([0x23C48E, 0xF2D13C, 0xFF4F3A]),
        glow: 60,
        ..Element::default()
    };
    let elements = vec![
        graph,
        Element { is_name_above: true, coloring: Coloring::Heat, ..number(ids::CPU_TEMPERATURE, 0, -96, 96) },
        Element { typeface: Typeface::Narrow, ..number(ids::COOLANT, 0, 164, 32) },
    ];
    let background = Background { pattern: Pattern::Dots, ..shaded(Gradient::Down, 0x12141F, 0x05060A) };
    design("Pulse", [0x23C48E, 0xFF4F3A, 0xFFFFFF], background, elements)
}

/// Four readings to compare at a glance.
fn levels() -> Design {
    let all = [(ids::CPU_TEMPERATURE, "CPU"), (ids::GPU_TEMPERATURE, "GPU"), (ids::COOLANT, "Coolant"), (ids::CPU_LOAD, "Load")];
    let mut elements = Vec::new();
    for (i, (sensor, name)) in all.into_iter().enumerate() {
        let y = -126 + 80 * i as i32;
        elements.push(Element { align: Align::Left, ..text(name, -150, y + 6, 21) });
        elements.push(Element { text: Some(String::new()), align: Align::Right, ..number(sensor, 150, y, 38) });
        elements.push(Element { coloring: Coloring::Heat, glow: 30, ..bar(sensor, y + 38, 300, 12) });
    }
    design("Levels", [0x5AA9FF, 0x9B6BFF, 0xFFFFFF], shaded(Gradient::Down, 0x101A33, 0x05070F), elements)
}

/// Thick pieces, to be read across the room.
fn blocks() -> Design {
    let elements = vec![
        Element { segments: 20, colors: colors([0xFFD23E, 0xFF8A1F, 0xFF3B2E]), ..arc(ids::GPU_TEMPERATURE, 464, 62, [220, 280]) },
        number(ids::GPU_TEMPERATURE, 0, -8, 116),
        Element { typeface: Typeface::Narrow, text: Some("Load".into()), ..number(ids::GPU_LOAD, 0, 158, 34) },
    ];
    design("Blocks", [0xFF8A1F, 0xFF3B2E, 0xFFFFFF], shaded(Gradient::Round, 0x241408, 0x060302), elements)
}

/// Hardly more than a number.
fn whisper() -> Design {
    let light = |element: Element| Element { typeface: Typeface::Light, ..element };
    let elements = vec![
        Element { colors: colors([0xF4C9A8, 0xE88F8F]), ..arc(ids::COOLANT, 420, 5, [215, 290]) },
        light(number(ids::COOLANT, 0, -14, 146)),
        light(Element { kind: ElementKind::Clock, y: 176, height: 30, ..Element::default() }),
    ];
    design("Whisper", [0xF4C9A8, 0xE88F8F, 0xFFF6EE], shaded(Gradient::Round, 0x221C22, 0x0B090C), elements)
}

fn station_clock() -> Design {
    let hands = Element { kind: ElementKind::Clock, clock: ClockStyle::Hands, width: 448, thickness: 16, ..Element::default() };
    let date = Element { kind: ElementKind::Clock, clock: ClockStyle::Date, y: 92, height: 20, ..Element::default() };
    let elements = vec![
        Element { typeface: Typeface::Narrow, ..number(ids::COOLANT, 0, -96, 34) },
        date,
        Element { colors: colors([0xF5F5F0, 0xFF4B3A]), ..hands },
    ];
    design("Station clock", [0xFF4B3A, 0xF5F5F0, 0xF5F5F0], shaded(Gradient::Round, 0x1E2126, 0x0C0D10), elements)
}
