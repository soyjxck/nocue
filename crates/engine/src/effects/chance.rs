// SPDX-License-Identifier: GPL-3.0-or-later
//! Random numbers that depend on nothing but where and when, so the same moment always looks the same, on every device and after every start.

/// SplitMix64 by Sebastiano Vigna (public domain).
pub(super) fn hash(drop: u64, lane: u64, offset: usize) -> u64 {
    scramble(drop.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add((offset as u64) << 8 | lane))
}

fn scramble(x: u64) -> u64 {
    let x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Five independent numbers from 0 up to 1.
pub(super) fn parts(hash: u64) -> [f64; 5] {
    [0, 12, 24, 36, 48].map(|bits| (hash.wrapping_shr(bits) & 0xFFF) as f64 / 4096.0)
}

/// From 0 up to 1.
pub(super) fn part(hash: u64) -> f64 {
    (hash >> 11) as f64 / (1_u64 << 53) as f64
}

/// A number that wanders between 0 and 1. `time` is the number of a step and how much of it has passed. Another `seed` wanders elsewhere.
pub(super) fn drift(seed: u64, (step, passed): (u64, f64)) -> f64 {
    let at = |step: u64| part(scramble(seed.wrapping_mul(0xA076_1D64_78BD_642F).wrapping_add(step.wrapping_mul(0x9E37_79B9_7F4A_7C15))));
    blend(at(step), at(step.wrapping_add(1)), passed)
}

/// The same for every point of a plane, and close ones are alike: clouds, about one unit in size, that change into each other. They mostly
/// stay around the middle, so this is stretched a little.
pub(super) fn clouds(x: f64, y: f64, time: (u64, f64), layer: u64) -> f64 {
    let (column, row) = (x.floor(), y.floor());
    let corner = |right: i64, down: i64| {
        let column = (column as i64).wrapping_add(right).cast_unsigned();
        let row = (row as i64).wrapping_add(down).cast_unsigned();
        drift(scramble(column.wrapping_mul(0xD6E8_FEB8_6659_FD93) ^ row.wrapping_mul(0xA24B_AED4_963E_E407) ^ layer), time)
    };
    let (right, down) = (x - column, y - row);
    let above = blend(corner(0, 0), corner(1, 0), right);
    let below = blend(corner(0, 1), corner(1, 1), right);
    ((blend(above, below, down) - 0.5) * 1.5 + 0.5).clamp(0.0, 1.0)
}

/// From one to the other, with a soft start and end.
fn blend(from: f64, to: f64, passed: f64) -> f64 {
    from + (to - from) * passed * passed * (3.0 - 2.0 * passed)
}
