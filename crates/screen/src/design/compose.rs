// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use nocue_core::{
    color::Rgb,
    screen::{ClockStyle, Coloring, Element, ElementKind, ScreenInput},
};

use super::{Bar, Graph, Hands, LOOP, Liquid, Number, Part, Ramp, Ring, Style, Words};
use crate::{
    clock::{Clock, until_next_minute, until_next_second},
    dial::{Dial, HEAT_STEPS, STEPS, Scale},
    glide::{Glide, Pace},
    palette::Palette,
};

/// One frame of something that moves.
pub const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// More points than this do not make a graph any finer.
const MAX_POINTS: u32 = 120;

/// What has to be known about earlier moments: where a reading glides from, and what the graphs show.
#[derive(Default)]
pub struct Memory {
    glides: HashMap<String, Glide>,
    histories: HashMap<String, History>,
}

/// The readings of one sensor and when they were taken, oldest first.
#[derive(Default)]
struct History(VecDeque<(Duration, Option<f64>)>);

impl Memory {
    /// Takes note of a reading and returns what to show at this moment.
    pub fn update(&mut self, id: &str, reading: Option<f64>, now: Duration, pace: Pace) -> Option<f64> {
        if !self.glides.contains_key(id) {
            self.glides.insert(id.into(), Glide::default());
        }
        self.glides.get_mut(id)?.update(id, reading, now, pace)
    }

    pub fn glide(&self, id: &str) -> Option<&Glide> {
        self.glides.get(id)
    }

    /// An old reading is nothing to glide from when its sensor comes back.
    pub fn forget_glides_but(&mut self, is_used: impl Fn(&str) -> bool) {
        self.glides.retain(|id, _| is_used(id));
    }

    /// Takes note of the readings for these graphs, and forgets those for all others.
    pub fn keep_histories<'a>(&mut self, graphs: impl Iterator<Item = &'a Element>, input: &ScreenInput<'_>) {
        // The longest graph of a sensor decides how much is kept.
        let mut wanted: HashMap<&str, u32> = HashMap::new();
        for graph in graphs {
            let longest = wanted.entry(&graph.sensor_id).or_default();
            *longest = or_usual(graph.seconds, 60).min(600).max(*longest);
        }
        self.histories.retain(|id, _| wanted.contains_key(id.as_str()));
        for (id, seconds) in wanted {
            let reading = input.sensors.get(id).filter(|value| value.is_finite());
            self.record(id, input.sensors.at, reading, seconds);
        }
    }

    fn record(&mut self, id: &str, at: Duration, reading: Option<f64>, seconds: u32) {
        if !self.histories.contains_key(id) {
            self.histories.insert(id.into(), History::default());
        }
        let Some(History(all)) = self.histories.get_mut(id) else { return };
        match all.back() {
            Some((last, _)) if at == *last => return,
            // A caller whose time has begun again.
            Some((last, _)) if at < *last => all.clear(),
            _ => {}
        }
        all.push_back((at, reading));
        let oldest = at.saturating_sub(Duration::from_secs(u64::from(seconds) + 5));
        while all.front().is_some_and(|(at, _)| *at < oldest) || all.len() > 2000 {
            all.pop_front();
        }
    }

    /// Readings at even distances up to the newest one.
    fn points(&self, id: &str, seconds: u32) -> Vec<Option<f64>> {
        let count = (seconds + 1).clamp(2, MAX_POINTS + 1);
        let step = Duration::from_secs(seconds.into()) / (count - 1);
        let Some(History(all)) = self.histories.get(id) else { return vec![None; count as usize] };
        let Some((newest, _)) = all.back() else { return vec![None; count as usize] };
        let reading = |i: u32| {
            let at = newest.checked_sub(step * (count - 1 - i))?;
            let end = all.partition_point(|(taken, _)| *taken <= at);
            // It takes a gap of several readings to be one.
            all.get(end.checked_sub(1)?).filter(|(taken, _)| at - *taken < step + Duration::from_secs(3))?.1
        };
        (0..count).map(reading).collect()
    }
}

/// Turns the elements of a design, or those over a picture, into parts.
pub struct Composer<'a> {
    pub input: &'a ScreenInput<'a>,
    pub is_24_hour: bool,
    pub palette: Palette,
    /// What elements without colours of their own have.
    pub shapes: [Rgb; 2],
    /// Behind anything written, if there is a picture.
    pub shadow: Option<Rgb>,
}

impl Composer<'_> {
    /// Takes note of all readings that these need, before `parts`.
    pub fn update(&self, elements: &[Element], memory: &mut Memory, pace: Pace) {
        for element in elements.iter().filter(|element| !element.sensor_id.is_empty()) {
            let id = &element.sensor_id;
            let reading = self.input.sensors.get(id).filter(|value| value.is_finite());
            memory.update(id, reading, self.input.time, pace);
        }
    }

    pub fn parts(&self, elements: &[Element], memory: &Memory) -> Vec<Part> {
        let part = |(i, element): (usize, &Element)| {
            // Liquid is as good as a picture, but one whose colours belong to the design.
            let is_wet = elements[..i].iter().any(|below| below.kind == ElementKind::Liquid);
            let shadow = self.shadow.or_else(|| is_wet.then_some(self.palette.back));
            self.part(element, memory, self.input.time, shadow)
        };
        elements.iter().enumerate().map(part).collect()
    }

    /// Which frame of `LOOP` whatever moves is in.
    pub fn phase(&self) -> u16 {
        (self.input.time.as_nanos() / FRAME.as_nanos() % u128::from(LOOP)) as u16
    }

    /// How soon any of this looks different.
    pub fn next_change(&self, elements: &[Element], memory: &Memory) -> Duration {
        let now = self.input.time;
        let next = |element: &Element| {
            let part = self.part(element, memory, now, None);
            if part.is_moving() {
                return FRAME - Duration::from_nanos((now.as_nanos() % FRAME.as_nanos()) as u64);
            }
            let tick = match element.kind {
                ElementKind::Clock if matches!(element.clock, ClockStyle::Seconds | ClockStyle::Hands) => {
                    until_next_second(self.input.clock)
                }
                ElementKind::Clock => until_next_minute(self.input.clock),
                _ => Duration::MAX,
            };
            if element.sensor_id.is_empty() {
                return tick;
            }
            // Also for a clock or a text, which can have a colour that depends on a reading.
            let looks = |time: Duration| self.part(element, memory, time, None) == part;
            tick.min(memory.glide(&element.sensor_id).map_or(FRAME, |glide| glide.next_change(&element.sensor_id, self.input, looks)))
        };
        elements.iter().map(next).min().unwrap_or(Duration::MAX)
    }

    fn part(&self, element: &Element, memory: &Memory, time: Duration, shadow: Option<Rgb>) -> Part {
        let [x, y] = [element.x as f32, element.y as f32];
        let sensor = (!element.sensor_id.is_empty()).then(|| {
            let scale = Scale::of(&element.sensor_id, self.input.sensor_info).between(element.low, element.high);
            let reading = memory.glide(&element.sensor_id).and_then(|glide| glide.at(time));
            (scale.read(reading, self.input.fahrenheit), scale)
        });
        let dial = sensor.as_ref().map(|(dial, _)| dial);
        // Without a sensor it is a decoration, and full.
        let fill = match dial {
            Some(dial) => dial.value.is_some().then(|| f32::from(dial.fill) / f32::from(STEPS)),
            None => Some(1.0),
        };
        let shapes = || self.colors(element, &self.shapes, dial);
        let written = || self.colors(element, &[self.palette.text], dial).first().copied().unwrap_or_default();
        let glow = f32::from(element.glow) / 100.0;
        let size = |own: u32, usual: u32| or_usual(own, usual) as f32;
        let style = || Style {
            typeface: element.typeface,
            align: element.align,
            color: written(),
            muted: if shadow.is_some() { self.palette.text } else { self.palette.muted },
            glow,
            shadow,
        };
        match element.kind {
            ElementKind::Number => {
                let Dial { label, value, unit, .. } = dial.cloned().unwrap_or_default();
                Part::Number(Number {
                    x,
                    y,
                    height: size(element.height, 90),
                    room: size(element.width, 400),
                    style: style(),
                    value,
                    unit: if element.hides_unit { "" } else { unit },
                    name: element.text.clone().unwrap_or(label),
                    is_name_above: element.is_name_above,
                })
            }
            ElementKind::Text => Part::Words(Words {
                x,
                y,
                height: size(element.height, 24),
                room: size(element.width, 400),
                style: style(),
                text: element.text.clone().unwrap_or_default(),
            }),
            ElementKind::Clock => {
                let clock = Clock::new(self.input.clock, self.is_24_hour);
                let (value, unit) = match element.clock {
                    ClockStyle::Hands => {
                        let shape = self.colors(element, &[self.palette.text, self.shapes[0]], None);
                        return Part::Hands(Hands {
                            x,
                            y,
                            radius: size(element.width, 400) / 2.0,
                            thickness: size(element.thickness, 14),
                            color: shape[0],
                            second_color: shape[shape.len() - 1],
                            mark_color: self.palette.muted,
                            hour: self.input.clock.hour,
                            minute: self.input.clock.minute,
                            second: clock.second,
                        });
                    }
                    ClockStyle::Date => {
                        let (height, room) = (size(element.height, 24), size(element.width, 400));
                        return Part::Words(Words { x, y, height, room, style: style(), text: clock.date });
                    }
                    ClockStyle::Time => (clock.time, clock.half_day),
                    ClockStyle::Seconds => (format!("{}:{:02}", clock.time, clock.second), clock.half_day),
                };
                Part::Number(Number {
                    x,
                    y,
                    height: size(element.height, 90),
                    room: size(element.width, 400),
                    style: style(),
                    value: Some(value),
                    unit: if element.hides_unit { "" } else { unit },
                    name: element.text.clone().unwrap_or_default(),
                    is_name_above: element.is_name_above,
                })
            }
            ElementKind::Arc => {
                let radius = size(element.width, 440) / 2.0;
                let thickness = size(element.thickness, 24).min(radius);
                Part::Ring(Ring {
                    x,
                    y,
                    radius: radius - thickness / 2.0,
                    thickness,
                    from: element.from as f32,
                    sweep: if element.sweep == 0 { 360.0 } else { element.sweep as f32 },
                    segments: element.segments,
                    colors: shapes(),
                    track: element.track.unwrap_or(self.palette.track),
                    glow: glow * 2.0,
                    fill,
                    motion: if dial.is_none() { element.motion } else { 0 },
                })
            }
            ElementKind::Bar => Part::Bar(Bar {
                x,
                y,
                width: size(element.width, 300),
                height: size(element.height, 16),
                segments: element.segments,
                colors: shapes(),
                track: element.track.unwrap_or(self.palette.track),
                glow: glow * 2.0,
                fill,
            }),
            ElementKind::Liquid => {
                let width = size(element.width, 480);
                Part::Liquid(Liquid {
                    x,
                    y,
                    radius: width / 2.0,
                    colors: shapes(),
                    track: element.track,
                    level: fill.map(|fill| (fill * width + 0.5) as u16),
                    motion: element.motion,
                })
            }
            ElementKind::Graph => {
                let place = |value: f64| sensor.as_ref().map(|(_, scale)| (scale.part(value) as f32 * Graph::STEPS) as u16);
                let points = memory.points(&element.sensor_id, or_usual(element.seconds, 60));
                Part::Graph(Graph {
                    x,
                    y,
                    width: size(element.width, 380),
                    height: size(element.height, 130),
                    thickness: size(element.thickness, 4),
                    colors: shapes(),
                    glow,
                    points: points.into_iter().map(|point| place(point?)).collect(),
                })
            }
        }
    }

    /// Never empty.
    fn colors(&self, element: &Element, usual: &[Rgb], dial: Option<&Dial>) -> Vec<Rgb> {
        let own = if element.colors.is_empty() { usual.to_vec() } else { element.colors.clone() };
        match (element.coloring, dial) {
            (Coloring::Reading, Some(dial)) => vec![Ramp::new(&own).at(f32::from(dial.fill) / f32::from(STEPS))],
            (Coloring::Heat, Some(dial)) => vec![self.palette.heated(own[0], f64::from(dial.heat) / f64::from(HEAT_STEPS))],
            _ => own,
        }
    }
}

fn or_usual(own: u32, usual: u32) -> u32 {
    if own == 0 { usual } else { own }
}
