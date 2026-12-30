// SPDX-License-Identifier: GPL-3.0-or-later
//! Lighting effects. Every picture is worked out from the time alone and nothing is remembered between frames, so one `Effects` can serve
//! several threads, and drawing never allocates.
//!
//! Everything that OpenLinkHub can show (src/rgb, by Nikola Jurkovic, GPL-3.0-or-later) is here too, under names that say what one sees. Its
//! pictures were the model. The code is not: it draws whole LEDs from one frame to the next, and here nothing ever jumps.
//!
//! | Here | OpenLinkHub, src/rgb | iCUE |
//! |---|---|---|
//! | `Static` | static.go | Static Color, Custom Solid |
//! | `Gradient` | | Custom Gradient |
//! | `Breathing` | colorpulse.go | Color Pulse |
//! | `Heartbeat` | | Heartbeat |
//! | `Strobe` | | Strobing |
//! | `ColorCycle` | colorshift.go, gradient.go | Color Shift, Rainbow |
//! | `RandomColors` | colorwarp.go | Color Warp |
//! | `Relay` | | Rainbow Channel |
//! | `RainbowWave` | rainbow.go, rotator.go | Rainbow Wave |
//! | `PastelRainbow` | pastelrainbow.go | |
//! | `ColorWave` | wave.go | Color Wave, Custom Wave |
//! | `Spiral` | the spirals in rainbow.go and pastelrainbow.go | Spiral Rainbow |
//! | `Marquee` | marquee.go | Marquee |
//! | `Spinner` | spinner.go, circle.go | |
//! | `Arc` | arc.go | Arc |
//! | `Visor` | visor.go | Visor |
//! | `PingPong` | | Ping, Pong |
//! | `FigureEight` | | Infinity |
//! | `Wipe` | sequential.go | Sequential |
//! | `Gate` | | Gate |
//! | `Stack` | rotarystack.go | Rotary Stack |
//! | `Rain` | rain.go | Rain |
//! | `Ripple` | | Custom Ripple |
//! | `Watercolor` | watercolor.go | Watercolor Spectrum |
//! | `Nebula` | nebula.go | |
//! | `Flicker` | flickering.go | |
//! | `Storm` | storm.go | |
//! | `Temperature` | temperature.go | Temperature |
mod chance;
mod nature;
mod places;
mod travel;
mod whole;

use std::{num::NonZeroU64, ops::Bound, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{EffectKind, EffectSettings, LightingConfig},
    device::LedZone,
    lighting::LightingEngine,
    sensor::SensorSnapshot,
};

use crate::blend::dim;
#[cfg(test)]
pub(crate) use travel::passing;

/// How many colours an effect uses is in `EffectKind::colors`. Any other number works as well.
#[derive(Clone, Copy, Debug, Default)]
pub struct Effects;

impl Effects {
    pub fn new() -> Self {
        Self
    }
}

impl LightingEngine for Effects {
    fn render(
        &self,
        config: &LightingConfig,
        device_id: &str,
        zones: &[LedZone],
        sensors: &SensorSnapshot,
        time: Duration,
        frame: &mut [Rgb],
    ) {
        frame.fill(Rgb::BLACK);
        if !config.enabled || config.brightness == 0 {
            return;
        }
        let ticks = ticks(time);
        let lit = || zones.iter().filter(|zone| zone.count > 0);
        let parts = lit().count();
        for (part, zone) in lit().enumerate() {
            let effect = effect_for(config, device_id, zone);
            let colors = if effect.colors.is_empty() { &[Rgb::WHITE] } else { effect.colors.as_slice() };
            let rest = frame.get_mut(zone.offset..).unwrap_or_default();
            let count = zone.count.min(rest.len());
            draw(&Scene { effect, colors, zone, part, parts, ticks, sensors }, rest.get_mut(..count).unwrap_or_default());
        }
        if config.brightness < 100 {
            let level = f64::from(config.brightness) / 100.0;
            for led in frame {
                *led = dim(*led, level);
            }
        }
    }

    fn is_still(&self, config: &LightingConfig, device_id: &str, zones: &[LedZone]) -> bool {
        // Temperature changes too, but only with the sensor.
        let still = |zone: &LedZone| !effect_for(config, device_id, zone).kind.has_speed();
        !config.enabled || config.brightness == 0 || zones.iter().all(|zone| zone.count == 0 || still(zone))
    }
}

/// The zone's own effect, that of its device, or the general one. The key is "deviceId/zoneId", but joining the two would allocate for every
/// zone of every frame.
fn effect_for<'a>(config: &'a LightingConfig, device_id: &str, zone: &LedZone) -> &'a EffectSettings {
    config
        .zone_overrides
        .range::<str, _>((Bound::Included(device_id), Bound::Unbounded))
        .map_while(|(key, own)| Some((key.strip_prefix(device_id)?, own)))
        .find(|(key, _)| key.strip_prefix('/') == Some(&zone.id))
        .map(|(_, own)| own)
        .or_else(|| config.zone_overrides.get(device_id))
        .unwrap_or(&config.effect)
}

/// Everything that decides what one zone looks like.
#[derive(Clone, Copy)]
struct Scene<'a> {
    effect: &'a EffectSettings,
    /// At least one.
    colors: &'a [Rgb],
    zone: &'a LedZone,
    /// The number of this zone among those of its device that have any LEDs, and how many of those there are.
    part: usize,
    parts: usize,
    ticks: u64,
    sensors: &'a SensorSnapshot,
}

impl Scene<'_> {
    /// One colour after the other, again and again.
    fn color(&self, number: u64) -> Rgb {
        nth(self.colors, (number % self.color_count()) as usize)
    }

    fn color_count(&self) -> NonZeroU64 {
        NonZeroU64::new(self.colors.len() as u64).unwrap_or(NonZeroU64::MIN)
    }

    /// For effects that take one colour after the other: the colour of this round, how much of the round has passed, and how many seconds
    /// it has.
    fn color_in_turn(&self) -> (Rgb, f64, f64) {
        let seconds = seconds(self.effect);
        let place = turn(self.ticks, seconds * self.colors.len() as f64) * self.colors.len() as f64;
        (nth(self.colors, place as usize), place - place.floor(), seconds)
    }

    /// The colour of the round before this one.
    fn color_before(&self) -> Rgb {
        let count = self.colors.len();
        let place = turn(self.ticks, seconds(self.effect) * count as f64) * count as f64;
        let before = (place as usize).checked_sub(1).unwrap_or(count.saturating_sub(1));
        nth(self.colors, before)
    }

    /// For effects that need two colours when there is only one.
    fn fade(&self) -> [Rgb; 2] {
        [first(self.colors), Rgb::BLACK]
    }
}

fn draw(scene: &Scene<'_>, leds: &mut [Rgb]) {
    match scene.effect.kind {
        EffectKind::Off => {}
        EffectKind::Static => leds.fill(first(scene.colors)),
        EffectKind::Gradient => travel::gradient(scene, leds),
        EffectKind::Breathing => leds.fill(whole::breathing(scene)),
        EffectKind::Heartbeat => leds.fill(whole::heartbeat(scene)),
        EffectKind::Strobe => leds.fill(whole::strobe(scene)),
        EffectKind::ColorCycle => leds.fill(whole::color_cycle(scene)),
        EffectKind::RandomColors => whole::random_colors(scene, leds),
        EffectKind::Relay => whole::relay(scene, leds),
        EffectKind::Temperature => leds.fill(whole::temperature(scene.effect, scene.colors, scene.sensors)),
        EffectKind::RainbowWave => travel::rainbow(scene, leds),
        EffectKind::PastelRainbow => travel::pastel_rainbow(scene, leds),
        EffectKind::ColorWave => travel::color_wave(scene, leds),
        EffectKind::Spiral => travel::spiral(scene, leds),
        EffectKind::Marquee => travel::marquee(scene, leds),
        EffectKind::Spinner => travel::spinner(scene, leds),
        EffectKind::Arc => travel::arc(scene, leds),
        EffectKind::Visor => travel::visor(scene, leds),
        EffectKind::PingPong => travel::ping_pong(scene, leds),
        EffectKind::FigureEight => travel::figure_eight(scene, leds),
        EffectKind::Wipe => travel::wipe(scene, leds),
        EffectKind::Gate => travel::gate(scene, leds),
        EffectKind::Stack => travel::stack(scene, leds),
        EffectKind::Rain => nature::rain(scene, leds),
        EffectKind::Ripple => nature::ripple(scene, leds),
        EffectKind::Watercolor => nature::watercolor(scene, leds),
        EffectKind::Nebula => nature::nebula(scene, leds),
        EffectKind::Flicker => nature::flicker(scene, leds),
        EffectKind::Storm => nature::storm(scene, leds),
    }
}

fn first(colors: &[Rgb]) -> Rgb {
    nth(colors, 0)
}

fn nth(colors: &[Rgb], i: usize) -> Rgb {
    colors.get(i).copied().unwrap_or_default()
}

/// Seconds for one round of the effect at its chosen speed: a turn, a colour, a beat, or the time in which clouds have changed into others.
/// Equal steps of the slider feel like equal steps in speed.
///
/// No light may go on and off more than three times in a second, because that can trigger seizures. Where several colours pass a light in one
/// round, the fastest round depends on how many there are. Those numbers are measured, and a test keeps watch over all effects. Only rain is
/// random, and there a fourth drop can follow closely.
pub(crate) fn seconds(effect: &EffectSettings) -> f64 {
    let each = |seconds: f64| seconds * effect.colors.len() as f64;
    let (slowest, fastest): (f64, f64) = match effect.kind {
        EffectKind::Breathing => (10.0, 1.6),
        // Two beats each.
        EffectKind::Heartbeat => (2.4, 0.82),
        EffectKind::Strobe => (2.4, 0.36),
        EffectKind::ColorCycle => (12.0, 0.8),
        EffectKind::RandomColors => (12.0, 1.0),
        // For two LEDs of light and two of darkness.
        EffectKind::Marquee => (2.4, 0.34),
        EffectKind::Spinner => (6.0, each(0.34).max(0.6)),
        // As they breathe, some follow each other more closely than others.
        EffectKind::Arc => (7.0, each(0.37).max(0.9)),
        EffectKind::Visor => (8.0, 1.0),
        EffectKind::PingPong => (10.0, 1.6),
        EffectKind::FigureEight => (8.0, each(0.95)),
        EffectKind::Wipe => (6.0, 0.7),
        EffectKind::Gate => (8.0, 1.0),
        EffectKind::Stack => (24.0, 5.5),
        EffectKind::Rain => (6.0, 1.5),
        EffectKind::Ripple => (7.0, 1.4),
        EffectKind::Watercolor => (14.0, each(0.8).max(1.8)),
        EffectKind::Nebula => (18.0, each(0.8).max(2.4)),
        EffectKind::Flicker => (3.0, 1.2),
        EffectKind::Storm => (10.0, 2.2),
        EffectKind::Spiral | EffectKind::Relay => (20.0, 1.6),
        EffectKind::RainbowWave | EffectKind::PastelRainbow => (16.0, 1.0),
        EffectKind::ColorWave => (16.0, each(0.17).max(1.0)),
        EffectKind::Off | EffectKind::Static | EffectKind::Gradient | EffectKind::Temperature => (1.0, 1.0),
    };
    // With many colours the slider begins later, but it always has a way to go.
    let slowest = slowest.max(2.5 * fastest);
    slowest * (fastest / slowest).powf(f64::from(effect.speed.min(100)) / 100.0)
}

/// How far into the current round, 0 up to 1.
fn turn(ticks: u64, seconds: f64) -> f64 {
    step(ticks, seconds).1
}

/// The number of the current round, and how far into it.
fn step(ticks: u64, seconds: f64) -> (u64, f64) {
    let round = whole_ticks(seconds);
    (ticks / round, (ticks % round) as f64 / round.get() as f64)
}

/// Time is counted in whole steps of 100 ns, so a round is as exact after a year as after a second.
fn ticks(time: Duration) -> u64 {
    time.as_secs().wrapping_mul(10_000_000).wrapping_add(u64::from(time.subsec_nanos() / 100))
}

fn whole_ticks(seconds: f64) -> NonZeroU64 {
    NonZeroU64::new((seconds * 1e7) as u64).unwrap_or(NonZeroU64::MIN)
}

/// Back to 0 up to 1, from less than one round outside it.
pub(crate) fn wrap(turns: f64) -> f64 {
    let turns = if turns < 0.0 {
        turns + 1.0
    } else if turns >= 1.0 {
        turns - 1.0
    } else {
        turns
    };
    // A tiny negative number rounds up to exactly 1.
    if turns < 1.0 { turns } else { 0.0 }
}
