// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing a curve so that it always stays valid: ordered by temperature, never falling, and never below the least allowed.

use nocue_core::config::{CurvePoint, MAX_POINTS};

pub const FEWEST_POINTS: usize = 2;

/// Two points closer than this would be a step, not a slope, and couldn't be told apart on screen.
pub const GAP: f64 = 1.0;

/// The part of the temperature axis that is shown, and the lowest speed that is allowed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub from: f64,
    pub to: f64,
    pub least: u8,
}

/// Moves one point. It can't pass its neighbours sideways, but it pushes them up or down. Always start from the curve as it was
/// when the drag began, so that they come back when the point does.
pub fn move_point(points: &[CurvePoint], index: usize, temperature: f64, percent: i32, range: Range) -> Vec<CurvePoint> {
    let Some(moved) = points.get(index) else { return points.to_vec() };
    let low = index.checked_sub(1).and_then(|i| points.get(i)).map_or(range.from, |p| p.temperature + GAP);
    let high = points.get(index + 1).map_or(range.to, |p| p.temperature - GAP);
    // Neighbours that are already closer than the gap leave no room: stay put.
    let temperature = if low > high { moved.temperature } else { temperature.clamp(low, high) };
    let percent = clamp_percent(percent, range.least, 100);
    points
        .iter()
        .enumerate()
        .map(|(i, p)| match i.cmp(&index) {
            std::cmp::Ordering::Less => CurvePoint { percent: p.percent.min(percent), ..*p },
            std::cmp::Ordering::Equal => CurvePoint::new(temperature, percent),
            std::cmp::Ordering::Greater => CurvePoint { percent: p.percent.max(percent), ..*p },
        })
        .collect()
}

/// Where a new point may go: `None` when the curve is full or another point is too close.
pub fn place(points: &[CurvePoint], temperature: f64, percent: i32, range: Range) -> Option<CurvePoint> {
    if points.len() >= MAX_POINTS || points.iter().any(|p| (p.temperature - temperature).abs() < GAP) {
        return None;
    }
    let below = points.iter().rev().find(|p| p.temperature < temperature).map_or(range.least, |p| p.percent);
    let above = points.iter().find(|p| p.temperature > temperature).map_or(100, |p| p.percent);
    let below = below.max(range.least);
    Some(CurvePoint::new(temperature, clamp_percent(percent, below, above.max(below))))
}

/// The curve with one more point, and where that point ended up.
pub fn add(points: &[CurvePoint], point: CurvePoint) -> (Vec<CurvePoint>, usize) {
    let index = points.iter().filter(|p| p.temperature < point.temperature).count();
    let mut points = points.to_vec();
    points.insert(index, point);
    (points, index)
}

pub fn remove(points: &[CurvePoint], index: usize) -> Vec<CurvePoint> {
    let mut points = points.to_vec();
    if points.len() > FEWEST_POINTS && index < points.len() {
        points.remove(index);
    }
    points
}

/// The middle of the wider gap beside a point, for adding one with the keyboard.
pub fn beside(points: &[CurvePoint], index: usize, range: Range) -> Option<f64> {
    let here = points.get(index)?.temperature;
    let before = index.checked_sub(1).and_then(|i| points.get(i)).map_or(range.from, |p| p.temperature);
    let after = points.get(index + 1).map_or(range.to, |p| p.temperature);
    let middle = if after - here >= here - before { (here + after) / 2.0 } else { (before + here) / 2.0 };
    ((middle - here).abs() >= GAP).then_some(middle)
}

/// Round steps for the temperature axis, in the unit shown, with room for a label at each.
pub fn ticks(from: f64, to: f64, width: f32) -> Vec<f64> {
    const LABEL: f64 = 44.0;
    let step = [5.0, 10.0, 20.0, 25.0, 50.0].into_iter().find(|s| (to - from) / s * LABEL <= f64::from(width)).unwrap_or(100.0);
    let first = (from / step - 1e-9).ceil() as i64;
    let last = (to / step + 1e-9).floor() as i64;
    (first..=last).map(|i| i as f64 * step).collect()
}

fn clamp_percent(percent: i32, least: u8, most: u8) -> u8 {
    u8::try_from(percent.clamp(i32::from(least), i32::from(most))).unwrap_or(most)
}

#[cfg(test)]
mod tests {
    use nocue_core::device::MIN_PUMP_PERCENT;

    use super::*;

    const ANY: Range = Range { from: 20.0, to: 60.0, least: 0 };

    fn curve() -> Vec<CurvePoint> {
        vec![CurvePoint::new(30.0, 20), CurvePoint::new(40.0, 50), CurvePoint::new(50.0, 80)]
    }

    fn percents(points: &[CurvePoint]) -> Vec<u8> {
        points.iter().map(|p| p.percent).collect()
    }

    #[test]
    fn a_point_cannot_pass_its_neighbours() {
        assert_eq!(move_point(&curve(), 1, 90.0, 50, ANY)[1].temperature, 49.0);
        assert_eq!(move_point(&curve(), 1, -5.0, 50, ANY)[1].temperature, 31.0);
        assert_eq!(move_point(&curve(), 0, 0.0, 20, ANY)[0].temperature, 20.0);
        assert_eq!(move_point(&curve(), 2, 99.0, 80, ANY)[2].temperature, 60.0);
        assert_eq!(move_point(&curve(), 7, 40.0, 50, ANY), curve());
    }

    #[test]
    fn moving_up_or_down_pushes_the_neighbours() {
        assert_eq!(percents(&move_point(&curve(), 1, 40.0, 90, ANY)), [20, 90, 90]);
        assert_eq!(percents(&move_point(&curve(), 1, 40.0, 5, ANY)), [5, 5, 80]);
        assert_eq!(percents(&move_point(&curve(), 1, 40.0, 5, Range { least: 50, ..ANY })), [20, 50, 80]);
    }

    #[test]
    fn a_new_point_fits_between_its_neighbours() {
        assert_eq!(place(&curve(), 45.0, 100, ANY), Some(CurvePoint::new(45.0, 80)));
        assert_eq!(place(&curve(), 45.0, 0, ANY), Some(CurvePoint::new(45.0, 50)));
        assert_eq!(place(&curve(), 40.5, 50, ANY), None);
        let full: Vec<_> = (0..MAX_POINTS).map(|i| CurvePoint::new(20.0 + i as f64 * 2.0, 50)).collect();
        assert_eq!(place(&full, 58.5, 50, ANY), None);
    }

    #[test]
    fn two_points_always_stay() {
        assert_eq!(remove(&remove(&curve(), 1), 0).len(), 2);
    }

    #[test]
    fn the_wider_side_gets_the_new_point() {
        assert_eq!(beside(&curve(), 1, ANY), Some(45.0));
        assert_eq!(beside(&curve(), 0, Range { from: 0.0, ..ANY }), Some(15.0));
        assert_eq!(beside(&[CurvePoint::new(30.0, 1), CurvePoint::new(31.0, 2)], 1, Range { from: 0.0, to: 31.0, least: 0 }), None);
    }

    /// A small generator is enough here and keeps the test the same on every run.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, below: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) % below
        }
    }

    #[test]
    fn any_mix_of_edits_leaves_a_valid_curve() {
        let mut dice = Dice(7);
        for least in [0, MIN_PUMP_PERCENT] {
            let range = Range { least, ..ANY };
            let mut points = vec![CurvePoint::new(30.0, least.max(20)), CurvePoint::new(50.0, 100)];
            for _ in 0..20_000 {
                let (t, p) = (10.0 + dice.roll(6000) as f64 / 100.0, dice.roll(150) as i32 - 20);
                let index = dice.roll(points.len() as u64) as usize;
                points = match (dice.roll(4), place(&points, t.clamp(20.0, 60.0), p, range)) {
                    (0, Some(point)) => add(&points, point).0,
                    (1, _) => remove(&points, index),
                    _ => move_point(&points, index, t, p, range),
                };
                assert!((FEWEST_POINTS..=MAX_POINTS).contains(&points.len()));
                assert!(points.iter().all(|q| (least..=100).contains(&q.percent) && (20.0..=60.0).contains(&q.temperature)));
                assert!(points.windows(2).all(|w| w[1].temperature > w[0].temperature && w[1].percent >= w[0].percent), "{points:?}");
            }
        }
    }

    #[test]
    fn axis_labels_are_round_and_fit() {
        for (from, to, width, most) in
            [(20.0, 60.0, 900.0, 9), (20.0, 60.0, 200.0, 5), (20.0, 100.0, 700.0, 9), (68.0, 140.0, 900.0, 15), (68.0, 212.0, 700.0, 15)]
        {
            let ticks = ticks(from, to, width);
            assert!((3..=most).contains(&ticks.len()), "{ticks:?}");
            assert!(ticks.iter().all(|t| t % 5.0 == 0.0 && (from..=to).contains(t)));
            assert!((ticks.len() - 1) as f32 * 44.0 <= width + 1.0);
        }
    }
}
