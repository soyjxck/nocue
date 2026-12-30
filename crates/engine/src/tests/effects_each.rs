// SPDX-License-Identifier: GPL-3.0-or-later
//! What makes each of the newer effects what it is.
use nocue_core::{
    color::Rgb,
    config::{EffectKind, EffectSettings},
    device::{LedShape, LedZone},
};

use super::effects::{BLUE, GREEN, RED, all, cooler, distance, effect, field, frame, keyboard, memory};
use crate::effects::seconds;

/// The light of these LEDs together.
fn light(leds: &[Rgb]) -> u32 {
    leds.iter().map(|c| u32::from(c.r.max(c.g).max(c.b))).sum()
}

/// Frames over so many rounds of the effect, and how far into them each one is.
fn rounds(effect: &EffectSettings, zones: &[LedZone], rounds: f64, count: u32) -> Vec<(f64, Vec<Rgb>)> {
    let (config, length) = (all(effect.clone()), seconds(effect));
    (0..count)
        .map(|i| {
            let passed = rounds * f64::from(i) / f64::from(count);
            (passed, frame(&config, zones, passed * length))
        })
        .collect()
}

fn strip(count: usize) -> Vec<LedZone> {
    vec![super::effects::zone("strip".into(), LedShape::Strip, 0, count)]
}

#[test]
fn a_gradient_goes_from_the_first_colour_to_the_last_and_closes_on_a_ring() {
    let config = all(effect(EffectKind::Gradient, &[RED, GREEN, BLUE]));
    let leds = frame(&config, &strip(11), 0.0);
    assert_eq!((leds[0], leds[5], leds[10]), (RED, GREEN, BLUE));
    let ring = frame(&config, &cooler(), 0.0);
    assert_eq!((ring[0], ring[8], ring[16]), (RED, GREEN, BLUE));
    // Nowhere on a ring do two very different colours lie side by side.
    assert!((0..24).all(|i| distance(ring[i], ring[(i + 1) % 24]) < 150), "{ring:?}");
    // One colour goes over into darkness.
    let one = frame(&all(effect(EffectKind::Gradient, &[RED])), &strip(11), 0.0);
    assert!(one[0] == RED && one[10] == Rgb::BLACK && one.windows(2).all(|pair| pair[0].r > pair[1].r), "{one:?}");
}

#[test]
fn a_heart_beats_twice_and_rests() {
    let film = rounds(&effect(EffectKind::Heartbeat, &[RED]), &strip(1), 1.0, 400);
    let mut level: Vec<_> = film.iter().map(|(_, leds)| leds[0].r).collect();
    assert!(level[260..].iter().all(|level| *level == 0));
    level.dedup();
    let peaks: Vec<_> = level.windows(3).filter(|now| now[0] < now[1] && now[1] > now[2]).map(|now| now[1]).collect();
    assert_eq!(peaks, [255, 140]);
}

#[test]
fn a_strobe_is_dark_for_most_of_the_time_and_takes_turns_with_its_colours() {
    let film = rounds(&effect(EffectKind::Strobe, &[RED, BLUE]), &strip(1), 2.0, 800);
    let lit = film.iter().filter(|(_, leds)| light(leds) > 0).count();
    assert!((40..=240).contains(&lit), "{lit}");
    assert!(film.iter().all(|(passed, leds)| if *passed < 1.0 { leds[0].b == 0 } else { leds[0].r == 0 }));
}

#[test]
fn random_colours_differ_from_zone_to_zone_and_never_come_twice_in_a_row() {
    for colors in [&[RED, GREEN][..], &[RED, GREEN, BLUE], &[RED, GREEN, BLUE, Rgb::WHITE, Rgb::new(255, 255, 0)]] {
        let film = rounds(&effect(EffectKind::RandomColors, colors), &cooler(), 40.0, 4000);
        for zone in 0..6 {
            // What a zone rests on, one after the other.
            let mut rests: Vec<Rgb> = Vec::new();
            for (_, leds) in &film {
                let led = leds[24 + 8 * zone];
                assert!(leds[24 + 8 * zone..32 + 8 * zone].iter().all(|other| *other == led), "a fan has one colour");
                if colors.contains(&led) && rests.last() != Some(&led) {
                    rests.push(led);
                }
            }
            assert!((38..=42).contains(&rests.len()), "zone {zone}, {} colours: {}", colors.len(), rests.len());
            assert!(colors.iter().all(|color| rests.contains(color)));
        }
        // Mostly not all fans have the same.
        let alike = film.iter().filter(|(_, leds)| (1..6).all(|zone| leds[24 + 8 * zone] == leds[24])).count();
        assert!(alike < 400, "{alike}");
        // And they change one by one. All of them at the same moment would look like another effect.
        let changes = |pair: &[(f64, Vec<Rgb>)], zone: usize| pair[0].1[24 + 8 * zone] != pair[1].1[24 + 8 * zone];
        let together = film.windows(2).filter(|pair| (0..6).all(|zone| changes(pair, zone))).count();
        assert!(together < 200, "{together}");
    }
    // On a keyboard every key is on its own. With one colour it is any there is.
    let keys = frame(&all(effect(EffectKind::RandomColors, &[RED])), &keyboard(), 5.0);
    let mut seen: Vec<Rgb> = Vec::new();
    keys.iter().for_each(|key| {
        if seen.iter().all(|other| distance(*key, *other) > 40) {
            seen.push(*key)
        }
    });
    assert!(seen.len() > 12, "{}", seen.len());
}

/// What the first zone has now, the next one has a little later.
#[test]
fn a_relay_hands_every_colour_on_to_the_next_zone() {
    let effect = effect(EffectKind::Relay, &[RED, GREEN, BLUE]);
    let (config, length, zones) = (all(effect.clone()), seconds(&effect), cooler());
    let reversed = all(EffectSettings { reverse: true, ..effect });
    for i in 0..50 {
        let time = f64::from(i) * 0.31;
        let (now, later, back) =
            (frame(&config, &zones, time), frame(&config, &zones, time + length / 7.0), frame(&reversed, &zones, time));
        for zone in 0..5 {
            assert!(distance(now[24 + 8 * zone], later[32 + 8 * zone]) <= 1, "{time}");
        }
        // The other way round it starts at the last fan.
        assert!(now != back);
    }
    // From row to row on a keyboard.
    let keys = frame(&config, &[field(0, &[&[100; 5], &[100; 5], &[100; 5]])], 1.0);
    assert!(keys.chunks(5).all(|row| row.iter().all(|key| *key == row[0])) && keys[0] != keys[5] && keys[5] != keys[10], "{keys:?}");
}

#[test]
fn a_spiral_winds_around_the_middle_of_a_keyboard() {
    let config = all(effect(EffectKind::Spiral, &[RED, GREEN, BLUE]));
    let zones = [field(0, &[&[100; 9][..]; 9])];
    let keys = frame(&config, &zones, 1.0);
    let around: Vec<_> = [(2, 4), (4, 6), (6, 4), (4, 2)].map(|(row, column)| keys[9 * row + column]).into();
    // As far from the middle in four directions, and none like the one opposite.
    assert!(distance(around[0], around[2]) > 60 && distance(around[1], around[3]) > 60, "{around:?}");
    // A quarter of a turn later each has the colour of the one before it.
    let later = frame(&config, &zones, 1.0 + seconds(&config.effect) / 4.0);
    assert!(distance(later[9 * 4 + 6], around[0]) <= 2 && distance(later[9 * 6 + 4], around[1]) <= 2, "{around:?}");
    // It winds, so on the way out from the middle the colour changes too.
    let film = rounds(&config.effect, &zones, 1.0, 30);
    let change = film.iter().map(|(_, keys)| u32::from(distance(keys[9 * 4 + 5], keys[9 * 4 + 8]))).sum::<u32>() / 30;
    assert!(change > 60, "{change}");
}

/// Blocks with a gap of the same length, which move on and on.
#[test]
fn half_of_the_theatre_lights_are_lit_at_any_time() {
    for (zones, count) in [(cooler(), 24), (strip(8), 8), (strip(40), 40)] {
        for (_, leds) in rounds(&effect(EffectKind::Marquee, &[RED]), &zones, 3.0, 200) {
            let lit = light(&leds[..count]) as f64 / (255.0 * count as f64);
            assert!((0.45..=0.55).contains(&lit), "{count}: {lit}");
        }
    }
    // On a ring all colours have equally many blocks if there is room for that: 24 LEDs are six blocks, or eight for four colours.
    for colors in [&[RED, BLUE][..], &[RED, GREEN, BLUE], &[RED, GREEN, BLUE, RED]] {
        let ring = &frame(&all(effect(EffectKind::Marquee, colors)), &cooler(), 0.0)[..24];
        let part = |pick: fn(&Rgb) -> u8| ring.iter().map(pick).map(u32::from).sum::<u32>();
        let (red, blue) = (part(|c| c.r), part(|c| c.b));
        let times = colors.iter().filter(|c| **c == RED).count() as u32;
        assert!(red.abs_diff(blue * times) <= 30, "{red} and {blue}: {ring:?}");
    }
}

/// They breathe: a short bow and a long one within two turns.
#[test]
fn bows_get_longer_and_shorter() {
    let film = rounds(&effect(EffectKind::Arc, &[RED]), &cooler(), 2.0, 400);
    let lit: Vec<_> = film.iter().map(|(_, leds)| light(&leds[..24]) / 255).collect();
    let (short, long) = (*lit.iter().min().unwrap(), *lit.iter().max().unwrap());
    assert!((3..=5).contains(&short) && (15..=17).contains(&long), "{short} to {long}");
    // Whatever is lit hangs together.
    for (_, leds) in &film {
        let edges = (0..24).filter(|&i| (leds[i].r == 0) != (leds[(i + 1) % 24].r == 0)).count();
        assert_eq!(edges, 2, "{leds:?}");
    }
}

/// Behind the light there is a trail in both directions.
#[test]
fn the_scanner_looks_the_same_on_its_way_back() {
    let film = rounds(&effect(EffectKind::Visor, &[RED]), &strip(11), 1.0, 400);
    let (out, back) = film.split_at(200);
    for ((passed, out), (_, back)) in out.iter().zip(back) {
        assert!(out.iter().zip(back.iter().rev()).all(|(a, b)| distance(*a, *b) <= 1), "{passed}: {out:?}\n{back:?}");
    }
}

#[test]
fn one_light_goes_through_all_fans_and_back() {
    let film = |reverse| rounds(&EffectSettings { reverse, ..effect(EffectKind::PingPong, &[RED]) }, &cooler(), 1.0, 700);
    assert_eq!(visited(&film(false)), [0, 1, 2, 3, 4, 5, 6, 5, 4, 3, 2, 1, 0]);
    assert_eq!(visited(&film(true)), [6, 5, 4, 3, 2, 1, 0, 1, 2, 3, 4, 5, 6]);
}

/// The zones of the cooler in which the light is, one after the other.
fn visited(film: &[(f64, Vec<Rgb>)]) -> Vec<usize> {
    let mut visits: Vec<usize> = Vec::new();
    for (_, leds) in film {
        let zones: Vec<_> =
            std::iter::once(&leds[..24]).chain(leds[24..].chunks(8)).map(|zone| zone.iter().map(|c| c.r).max().unwrap()).collect();
        let brightest = (0..7).max_by_key(|&zone| (zones[zone], 7 - zone)).unwrap();
        assert!(zones.iter().filter(|level| **level > 128).count() <= 2, "one light, and not one in each fan: {zones:?}");
        if visits.last() != Some(&brightest) {
            visits.push(brightest);
        }
    }
    visits
}

/// On a keyboard it is a ball, and it gets everywhere in time.
#[test]
fn a_ball_bounces_off_the_edges_of_a_keyboard() {
    let zones = [field(0, &[&[100; 15][..]; 5])];
    let film = rounds(&effect(EffectKind::PingPong, &[RED]), &zones, 3.0, 900);
    let mut reached = [false; 75];
    for (_, leds) in &film {
        let brightest = (0..75).max_by_key(|&key| leds[key].r).unwrap();
        assert!(leds[brightest].r > 120 && leds.iter().filter(|key| key.r > 40).count() < 25);
        leds.iter().zip(&mut reached).for_each(|(led, reached)| *reached |= led.r > 60);
    }
    let missed = reached.iter().filter(|reached| !**reached).count();
    assert!(missed <= 8, "{missed} keys never had the ball");
    assert!([0, 14, 60, 74].iter().filter(|corner| film.iter().any(|(_, leds)| leds[**corner].r > 20)).count() >= 2);
}

/// Up the first fan, down the second one, and up the first again, and never out of sight in between.
#[test]
fn an_eight_runs_through_two_fans_in_opposite_directions() {
    let zones = memory(2);
    let film = rounds(&effect(EffectKind::FigureEight, &[RED]), &zones, 1.0, 400);
    let path: Vec<_> = film.iter().map(|(_, leds)| (0..20).max_by_key(|&i| (leds[i].r, 20 - i)).unwrap()).collect();
    let mut places = path.clone();
    places.dedup();
    let expected: Vec<_> = (0..10).chain((10..20).rev()).collect();
    let start = places.iter().position(|place| *place == 0).unwrap();
    places.rotate_left(start);
    places.dedup();
    if places.last() == places.first() {
        places.pop();
    }
    assert_eq!(places, expected);
    let lit: Vec<_> = film.iter().map(|(_, leds)| light(leds)).collect();
    assert!(lit.iter().max().unwrap() - lit.iter().min().unwrap() < 200, "{lit:?}");
    // The pump and six fans are seven. The last one has no partner, so it goes up and down by itself instead of waiting in the dark.
    let film = rounds(&effect(EffectKind::FigureEight, &[RED]), &cooler(), 1.0, 200);
    let darkest =
        |zone: std::ops::Range<usize>| film.iter().map(|(_, leds)| leds[zone.clone()].iter().map(|led| led.r).max()).min().flatten();
    assert!(darkest(64..72) > Some(150) && darkest(56..64) < Some(20), "{:?} and {:?}", darkest(64..72), darkest(56..64));
}

#[test]
fn a_wipe_fills_from_one_end_and_waits_a_little() {
    for reverse in [false, true] {
        let effect = EffectSettings { reverse, ..effect(EffectKind::Wipe, &[RED, BLUE]) };
        let film = rounds(&effect, &strip(20), 2.0, 400);
        for (passed, leds) in &film {
            let mut leds = leds.clone();
            if reverse {
                leds.reverse();
            }
            // Red has come over blue in the first round, and the other way round in the second.
            let new: Vec<_> = leds.iter().map(|c| if *passed < 1.0 { c.r } else { c.b }).collect();
            assert!(new.windows(2).all(|pair| pair[0] >= pair[1]), "{passed}: {leds:?}");
            assert!((*passed % 1.0) < 0.86 || new.iter().all(|level| *level == 255), "{passed}: {leds:?}");
        }
    }
}

#[test]
fn a_gate_shuts_from_both_sides() {
    for reverse in [false, true] {
        let effect = EffectSettings { reverse, ..effect(EffectKind::Gate, &[RED, BLUE]) };
        for (passed, leds) in rounds(&effect, &cooler(), 1.0, 200) {
            assert!((1..24).all(|i| leds[i] == leds[24 - i]), "{leds:?}");
            let (top, bottom) = (leds[0].r, leds[12].r);
            assert!(if reverse { top >= bottom } else { bottom >= top }, "{passed}: {leds:?}");
        }
        let film = rounds(&effect, &strip(12), 1.0, 200);
        assert!(film.iter().all(|(_, leds)| (0..12).all(|i| leds[i] == leds[11 - i])));
        assert!(film[0].1.iter().all(|led| *led == Rgb::BLACK) && film[100].1.iter().all(|led| *led == RED));
    }
}

/// One piece after the other arrives, and what has arrived stays, until all of it fades.
#[test]
fn pieces_pile_up_until_everything_is_full() {
    let film = rounds(&effect(EffectKind::Stack, &[RED]), &cooler(), 1.0, 2000);
    // From the end of the ring, how many LEDs are fully lit without a gap.
    let piled: Vec<_> = film.iter().map(|(_, leds)| leds[..24].iter().rev().take_while(|led| led.r == 255).count()).collect();
    let full = piled.iter().position(|count| *count == 24).expect("it gets full");
    let mut heights = piled[..full].to_vec();
    heights.dedup();
    for step in [3, 6, 9, 12, 15, 18, 21] {
        assert!(heights.contains(&step), "{heights:?}");
    }
    assert!((0.5..0.9).contains(&film[full].0), "{}", film[full].0);
    assert!(light(&film[1999].1[..24]) / 24 <= 3, "it has faded");
    // A single light fills up step by step instead of letting every piece run past it.
    let logo = [super::effects::zone("logo".into(), LedShape::Dot, 0, 1)];
    let level: Vec<_> = rounds(&effect(EffectKind::Stack, &[RED]), &logo, 1.0, 500).iter().map(|(_, leds)| leds[0].r).collect();
    let rises = level.windows(2).filter(|pair| pair[0] < 100 && pair[1] >= 100).count();
    assert!(rises == 1 && level.contains(&255), "{level:?}");
}

/// One drop in four stays away, or it would drum.
#[test]
fn rain_has_pauses() {
    let film = rounds(&effect(EffectKind::Rain, &[RED]), &strip(10), 500.0, 5000);
    let dark = film.iter().filter(|(_, leds)| light(leds) == 0).count();
    assert!((900..1500).contains(&dark), "{dark} of 5000");
}

/// A drop has a head and a tail above it, and moves down. In reverse it is a bubble.
#[test]
fn rain_falls_down_a_keyboard() {
    let rows = 8;
    let zones = [field(0, &[&[100; 12][..]; 8])];
    for reverse in [false, true] {
        let effect = EffectSettings { reverse, ..effect(EffectKind::Rain, &[RED]) };
        let (config, step) = (all(effect), 0.02);
        let (mut down, mut up) = (0, 0);
        let mut last = frame(&config, &zones, 0.0);
        for i in 1..1500 {
            let now = frame(&config, &zones, f64::from(i) * step);
            for column in 0..12 {
                let head =
                    |leds: &[Rgb]| (0..rows).max_by_key(|row| leds[12 * row + column].r).filter(|row| leds[12 * row + column].r > 100);
                if let (Some(before), Some(after)) = (head(&last), head(&now)) {
                    down += i32::from(after == before + 1);
                    up += i32::from(before == after + 1);
                }
            }
            last = now;
        }
        let (with, against) = if reverse { (up, down) } else { (down, up) };
        // Now and then a second drop begins where the first has not ended yet.
        assert!(with > 200 && against * 8 < with, "{with} with it and {against} against it");
    }
}

/// The crest runs both ways around a ring, from wherever it began.
#[test]
fn a_ripple_spreads_evenly_to_both_sides() {
    let zones = [super::effects::zone("ring".into(), LedShape::Ring, 0, 60)];
    let film = rounds(&effect(EffectKind::Ripple, &[RED, BLUE]), &zones, 0.45, 200);
    // Within this time red is the only one that begins.
    let start = (0..60).max_by_key(|&i| film[6].1[i].r).unwrap();
    for (passed, leds) in film.iter().skip(20) {
        for i in 1..25 {
            let (right, left) = (leds[(start + i) % 60].r, leds[(start + 60 - i) % 60].r);
            // The point it began at lies between two LEDs.
            assert!(right.abs_diff(left) < 110, "{passed}: {right} and {left}, {i} away from {start}");
        }
    }
    let far = |leds: &[Rgb]| (0..30).filter(|i| leds[(start + i) % 60].r > 60).max().unwrap_or(0);
    let reach: Vec<_> = film.iter().skip(20).step_by(20).map(|(_, leds)| far(leds)).collect();
    assert!(reach.is_sorted() && reach[0] + 8 < *reach.last().unwrap(), "{reach:?}");
}

/// Patches: what lies close together is alike, and what lies far apart is not.
#[test]
fn watercolour_and_nebula_are_made_of_patches() {
    let zones = [field(0, &[&[100; 18][..]; 6])];
    for kind in [EffectKind::Watercolor, EffectKind::Nebula] {
        let config = all(EffectSettings::usual(kind));
        let (mut near, mut far) = (0_u32, 0_u32);
        for i in 0..40 {
            let keys = frame(&config, &zones, f64::from(i) * 7.0);
            for row in 0..6 {
                for column in 0..9 {
                    let key = |column: usize| keys[18 * row + column];
                    near += u32::from(distance(key(column), key(column + 1)));
                    far += u32::from(distance(key(column), key(column + 9)));
                }
            }
        }
        assert!(near * 2 < far, "{kind:?}: {near} and {far}");
        // Every fan has patches of its own.
        let film = rounds(&config.effect, &cooler(), 20.0, 40);
        let apart = |leds: &[Rgb]| (24..32).map(|led| u32::from(distance(leds[led], leds[led + 8]))).sum::<u32>() / 8;
        assert!(film.iter().map(|(_, leds)| apart(leds)).sum::<u32>() / 40 > 40, "{kind:?}");
    }
}

/// A star is white, which none of the clouds is. Each one comes and goes, and there are never many.
#[test]
fn there_are_a_few_stars_in_a_nebula() {
    let film = rounds(&EffectSettings::usual(EffectKind::Nebula), &cooler(), 30.0, 1000);
    let stars = film.iter().flat_map(|(_, leds)| leds).filter(|led| led.r.min(led.g).min(led.b) > 120).count();
    assert!((100..2000).contains(&stars), "{stars} of 72000");
}

/// Every light on its own. If they all went dark together it would be a strobe.
#[test]
fn candles_tremble_one_by_one() {
    let film = rounds(&effect(EffectKind::Flicker, &[RED]), &cooler(), 30.0, 3000);
    for led in 0..24 {
        let level: Vec<_> = film.iter().map(|(_, leds)| leds[led].r).collect();
        assert!(*level.iter().min().unwrap() < 60 && *level.iter().max().unwrap() > 200, "LED {led}");
    }
    let all: Vec<_> = film.iter().map(|(_, leds)| light(leds) / 72).collect();
    let (low, high) = (all.iter().min().unwrap(), all.iter().max().unwrap());
    assert!(*low > 80 && *high < 230, "{low} to {high}");
}

/// Dark for most of the time, and then the second colour everywhere at once.
#[test]
fn lightning_is_rare_and_seen_by_all_fans() {
    let film = rounds(&effect(EffectKind::Storm, &[BLUE, RED]), &cooler(), 30.0, 6000);
    let bright: Vec<_> = film.iter().filter(|(_, leds)| leds.iter().any(|led| led.r > 100)).collect();
    assert!((100..900).contains(&bright.len()), "{}", bright.len());
    assert!(bright.iter().all(|(_, leds)| leds.chunks(8).all(|fan| fan.iter().all(|led| led.r > 25))));
    // The clouds stay blue the whole time.
    assert!(film.iter().all(|(_, leds)| leds.iter().any(|led| led.b > 30)));
}
