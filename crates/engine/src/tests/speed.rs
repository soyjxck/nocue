// SPDX-License-Identifier: GPL-3.0-or-later
//! Not a test but a measurement: cargo test -p nocue-engine --release -- --ignored --nocapture speed
use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use nocue_core::{
    color::Rgb,
    config::{EffectKind, EffectSettings, LightingConfig},
    cooling::CoolingController,
    device::Abilities,
    lighting::LightingEngine,
    sensor::{SensorSnapshot, ids},
};

use super::{
    Rig, controlled, coolant, cooler, curve,
    effects::{cooler as rings, keyboard, memory},
    fixed, with,
};
use crate::{Controller, Effects};

/// The best of several rounds, because everything else on the PC only ever adds time.
fn microseconds(rounds: u32, mut work: impl FnMut(u32)) -> f64 {
    let round = |work: &mut dyn FnMut(u32)| {
        let start = Instant::now();
        (0..rounds).for_each(&mut *work);
        start.elapsed().as_secs_f64() * 1e6 / f64::from(rounds)
    };
    (0..7).map(|_| round(&mut work)).fold(f64::MAX, f64::min)
}

#[test]
#[ignore = "only prints how long things take"]
fn speed_of_a_frame_and_of_a_decision() {
    let (rings, memory, keyboard, sensors) = (rings(), memory(2), keyboard(), coolant(40.0).snapshot(Duration::ZERO));
    let keys = keyboard.iter().map(|zone| zone.count).sum();
    let mut frame = [Rgb::BLACK; 100];
    for kind in EffectKind::ALL {
        let effect = EffectSettings { kind, colors: vec![Rgb::new(255, 60, 0), Rgb::new(0, 200, 255)], ..Default::default() };
        let config = LightingConfig { brightness: 80, effect, ..Default::default() };
        let time = microseconds(2000, |i| {
            let now = Duration::from_millis(u64::from(i) * 33);
            Effects.render(black_box(&config), "device", &rings, &sensors, now, &mut frame[..72]);
            Effects.render(black_box(&config), "device", &memory, &sensors, now, &mut frame[..20]);
            black_box(&frame);
        });
        let board = microseconds(2000, |i| {
            let now = Duration::from_millis(u64::from(i) * 33);
            Effects.render(black_box(&config), "device", &keyboard, &sensors, now, &mut frame[..keys]);
            black_box(&frame);
        });
        println!("{:14} {time:6.2} µs for a frame of 92 LEDs, {board:6.2} for a keyboard with {keys}", format!("{kind:?}"));
    }
    let own = [(3, curve(ids::CPU_TEMPERATURE, &[(40.0, 20), (90.0, 100)])), (5, fixed(35))];
    let profiles = [
        ("balanced", Rig::profile("balanced").config),
        ("own curves", with(curve(ids::GPU_TEMPERATURE, &[(40.0, 20), (80.0, 100)]), fixed(70), &own)),
    ];
    let channels = cooler();
    for (name, config) in profiles {
        let mut controller = Controller::new();
        let time = microseconds(20_000, |i| {
            let readings =
                coolant(30.0 + f64::from(i % 200) / 10.0).cpu(40.0 + f64::from(i % 50)).snapshot(Duration::from_secs(u64::from(i)));
            black_box(controller.decide(black_box(&config), controlled(&channels), &readings));
        });
        println!("{name:12} {time:6.2} µs for a decision, with making the snapshot");
    }
    // As many points as there can be, for every channel.
    let long: Vec<_> = (0..16_u8).map(|i| (20.0 + 2.0 * f64::from(i), 20 + 3 * i + i % 3)).collect();
    let config = with(curve(ids::COOLANT, &long), curve(ids::COOLANT, &long), &[]);
    let mut controller = Controller::new();
    let time = microseconds(500, |_| {
        drop(black_box(controller.rules(
            black_box(&config),
            controlled(&channels),
            &SensorSnapshot::default(),
            &Abilities { most_points: 7, ..Default::default() },
        )))
    });
    println!("own rules    {time:6.2} µs for the rules of a cooler that goes on by itself");
}
