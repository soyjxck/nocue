// SPDX-License-Identifier: GPL-3.0-or-later
//! What the mouse and the keyboard do to a curve on screen. The window only says what happened and where; this decides which
//! point is meant and what the curve becomes. The curve itself belongs to the profile, so it comes in with every call.

use nocue_core::config::CurvePoint;

use super::{
    curve::{self, Range},
    units,
};

/// A place inside the plot, in the same units as its size, counted from the top left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The curve on show and how it is shown.
#[derive(Clone, Copy, Debug)]
pub struct Sheet<'a> {
    pub points: &'a [CurvePoint],
    pub range: Range,
    pub fahrenheit: bool,
    /// Built-in profiles can be looked at but not changed.
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Next,
    Previous,
    First,
    Last,
    Add,
    Remove,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    None,
    /// The user tried to change a curve that is read-only.
    Refused,
    /// The curve is to become this, as one of many steps or as one of its own.
    Points(Vec<CurvePoint>),
}

#[derive(Default)]
pub struct Editor {
    selected: Option<usize>,
    /// The point under the mouse.
    hot: Option<usize>,
    /// Where a click would add a point.
    ghost: Option<CurvePoint>,
    drag: Option<Drag>,
    /// The keyboard is in charge: then the selected point says where it is.
    focused: bool,
}

struct Drag {
    index: usize,
    /// From the mouse to the middle of the point, so that the point doesn't jump when it is grabbed off centre.
    grip: (f32, f32),
    /// The curve before the drag. `None` until the point really moves.
    before: Option<Vec<CurvePoint>>,
}

/// How far from the middle of a point it can still be grabbed.
const REACH: f32 = 14.0;

impl Sheet<'_> {
    /// Where a point is, as parts of the width and the height, counted from the bottom left corner.
    pub fn part(&self, point: CurvePoint) -> (f32, f32) {
        let Range { from, to, .. } = self.range;
        let across = if to > from { (point.temperature - from) / (to - from) } else { 0.0 };
        (across as f32, f32::from(point.percent) / 100.0)
    }

    fn at(&self, point: CurvePoint, plot: Spot) -> (f32, f32) {
        let (x, y) = self.part(point);
        (x * plot.width, (1.0 - y) * plot.height)
    }

    /// The nearest whole degree in the unit shown, and the nearest whole percent.
    fn under(&self, spot: Spot, x: f32, y: f32) -> (f64, i32) {
        let Range { from, to, .. } = self.range;
        let across = f64::from((x / spot.width.max(1.0)).clamp(0.0, 1.0));
        let up = 1.0 - (y / spot.height.max(1.0)).clamp(0.0, 1.0);
        (self.snap(from + across * (to - from)), (up * 100.0).round() as i32)
    }

    fn snap(&self, celsius: f64) -> f64 {
        units::to_celsius(units::from_celsius(celsius, self.fahrenheit).round(), self.fahrenheit)
    }

    fn nearest(&self, spot: Spot) -> Option<usize> {
        let distance = |point: CurvePoint| {
            let (x, y) = self.at(point, spot);
            (x - spot.x).hypot(y - spot.y)
        };
        let (index, distance) = self.points.iter().map(|p| distance(*p)).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))?;
        (distance <= REACH).then_some(index)
    }

    /// The curve's own height at a temperature, so that a point added there changes nothing until it is moved.
    fn height_at(&self, temperature: f64) -> i32 {
        let after = self.points.iter().find(|p| p.temperature >= temperature).or(self.points.last());
        let before = self.points.iter().rfind(|p| p.temperature <= temperature).or(self.points.first());
        let (Some(before), Some(after)) = (before, after) else { return 100 };
        let gap = after.temperature - before.temperature;
        if gap < 0.01 {
            return i32::from(after.percent);
        }
        let rise = f64::from(after.percent) - f64::from(before.percent);
        (f64::from(before.percent) + rise * (temperature - before.temperature) / gap).round() as i32
    }
}

impl Editor {
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn hot(&self) -> Option<usize> {
        self.drag.as_ref().map(|d| d.index).or(self.hot)
    }

    pub fn ghost(&self) -> Option<CurvePoint> {
        self.ghost
    }

    /// The point whose numbers are written next to it: the one being dragged, pointed at or reached with the keyboard.
    pub fn spoken_for(&self) -> Option<usize> {
        self.hot().or(self.selected.filter(|_| self.focused))
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
    }

    pub fn focus(&mut self, on: bool, sheet: Sheet<'_>) {
        self.focused = on;
        if on && self.selected.is_none() && !sheet.points.is_empty() {
            self.selected = Some(0);
        }
    }

    /// Another curve is on show now, or the same one with fewer points.
    pub fn keep_within(&mut self, count: usize) {
        self.selected = self.selected.filter(|i| *i < count);
        self.hot = self.hot.filter(|i| *i < count);
        if self.drag.as_ref().is_some_and(|d| d.index >= count) {
            self.drag = None;
        }
    }

    pub fn forget(&mut self) {
        *self = Self { focused: self.focused, ..Self::default() };
    }

    pub fn press(&mut self, spot: Spot, sheet: Sheet<'_>) -> Edit {
        if let Some(index) = sheet.nearest(spot) {
            self.selected = Some(index);
            self.hold(index, spot, sheet, None);
            return Edit::None;
        }
        // Touch and pen arrive without hovering first.
        self.look(spot, sheet);
        let Some(point) = self.ghost else { return Edit::None };
        if sheet.read_only {
            return Edit::Refused;
        }
        let (points, index) = curve::add(sheet.points, point);
        self.selected = Some(index);
        // Keep hold of the new point: press, and drag straight on.
        self.hold(index, spot, Sheet { points: &points, ..sheet }, Some(points.clone()));
        Edit::Points(points)
    }

    fn hold(&mut self, index: usize, spot: Spot, sheet: Sheet<'_>, before: Option<Vec<CurvePoint>>) {
        let grip = sheet.points.get(index).map_or((0.0, 0.0), |p| {
            let (x, y) = sheet.at(*p, spot);
            (x - spot.x, y - spot.y)
        });
        self.ghost = None;
        self.drag = Some(Drag { index, grip, before });
    }

    pub fn moved(&mut self, spot: Spot, sheet: Sheet<'_>) -> Edit {
        let Some(drag) = &mut self.drag else {
            self.look(spot, sheet);
            return Edit::None;
        };
        let (temperature, percent) = sheet.under(spot, spot.x + drag.grip.0, spot.y + drag.grip.1);
        let Some(now) = sheet.points.get(drag.index) else { return Edit::None };
        if (temperature - now.temperature).abs() < 0.01 && percent == i32::from(now.percent) {
            return Edit::None;
        }
        if sheet.read_only {
            self.drag = None;
            return Edit::Refused;
        }
        let before = drag.before.get_or_insert_with(|| sheet.points.to_vec());
        Edit::Points(curve::move_point(before, drag.index, temperature, percent, sheet.range))
    }

    fn look(&mut self, spot: Spot, sheet: Sheet<'_>) {
        self.hot = sheet.nearest(spot);
        let inside = (0.0..=spot.width).contains(&spot.x) && (0.0..=spot.height).contains(&spot.y);
        self.ghost = (inside && self.hot.is_none())
            .then(|| sheet.under(spot, spot.x, spot.y))
            .and_then(|(temperature, percent)| curve::place(sheet.points, temperature, percent, sheet.range));
    }

    pub fn release(&mut self) {
        if let Some(drag) = self.drag.take() {
            self.hot = Some(drag.index);
        }
    }

    pub fn leave(&mut self) {
        self.hot = None;
        self.ghost = None;
    }

    /// True when there is a point here that can be removed.
    pub fn right_press(&mut self, spot: Spot, sheet: Sheet<'_>) -> bool {
        self.drag = None;
        let Some(index) = sheet.nearest(spot) else { return false };
        self.selected = Some(index);
        !sheet.read_only && sheet.points.len() > curve::FEWEST_POINTS
    }

    pub fn key(&mut self, key: Key, big: bool, sheet: Sheet<'_>) -> Edit {
        let last = sheet.points.len().saturating_sub(1);
        let Some(index) = self.selected.filter(|i| *i <= last) else {
            self.selected = (!sheet.points.is_empty()).then_some(0);
            return Edit::None;
        };
        let step = if big { 5 } else { 1 };
        match key {
            Key::Left => self.nudge(index, -step, 0, sheet),
            Key::Right => self.nudge(index, step, 0, sheet),
            Key::Up => self.nudge(index, 0, step, sheet),
            Key::Down => self.nudge(index, 0, -step, sheet),
            Key::Next | Key::Previous | Key::First | Key::Last => {
                self.selected = Some(match key {
                    Key::Next => (index + 1).min(last),
                    Key::Previous => index.saturating_sub(1),
                    Key::First => 0,
                    _ => last,
                });
                Edit::None
            }
            Key::Add => self.add_beside(index, sheet),
            Key::Remove => self.remove(sheet),
        }
    }

    fn nudge(&mut self, index: usize, degrees: i32, percent: i32, sheet: Sheet<'_>) -> Edit {
        let Some(point) = sheet.points.get(index) else { return Edit::None };
        if sheet.read_only {
            return Edit::Refused;
        }
        let shown = units::from_celsius(point.temperature, sheet.fahrenheit) + f64::from(degrees);
        let temperature = if degrees == 0 { point.temperature } else { sheet.snap(units::to_celsius(shown, sheet.fahrenheit)) };
        self.changed(curve::move_point(sheet.points, index, temperature, i32::from(point.percent) + percent, sheet.range), sheet)
    }

    fn add_beside(&mut self, index: usize, sheet: Sheet<'_>) -> Edit {
        let Some(temperature) = curve::beside(sheet.points, index, sheet.range).map(|t| sheet.snap(t)) else { return Edit::None };
        let Some(point) = curve::place(sheet.points, temperature, sheet.height_at(temperature), sheet.range) else { return Edit::None };
        if sheet.read_only {
            return Edit::Refused;
        }
        let (points, index) = curve::add(sheet.points, point);
        self.selected = Some(index);
        Edit::Points(points)
    }

    pub fn remove(&mut self, sheet: Sheet<'_>) -> Edit {
        let Some(index) = self.selected.filter(|i| *i < sheet.points.len() && sheet.points.len() > curve::FEWEST_POINTS) else {
            return Edit::None;
        };
        if sheet.read_only {
            return Edit::Refused;
        }
        let points = curve::remove(sheet.points, index);
        self.selected = Some(index.min(points.len().saturating_sub(1)));
        self.hot = None;
        Edit::Points(points)
    }

    fn changed(&self, points: Vec<CurvePoint>, sheet: Sheet<'_>) -> Edit {
        if points == sheet.points { Edit::None } else { Edit::Points(points) }
    }
}

/// A rectangle in the plot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub fn around(x: f32, y: f32, radius: f32) -> Self {
        Self { x: x - radius, y: y - radius, width: radius * 2.0, height: radius * 2.0 }
    }

    fn overlap(&self, other: &Self) -> f32 {
        let across = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let down = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        across.max(0.0) * down.max(0.0)
    }
}

/// Finds a place for a label of this size near a point, where it hides as little as possible of what is already there.
pub fn place_label(at: (f32, f32), size: (f32, f32), plot: (f32, f32), taken: &[Area]) -> Area {
    let ((x, y), (width, height)) = (at, size);
    // Above left is usually free, because the curve only ever rises to the right.
    let places = [
        (x - width - 6.0, y - height - 10.0),
        (x - width / 2.0, y - height - 18.0),
        (x + 14.0, y + 12.0),
        (x - width / 2.0, y + 18.0),
        (x + 18.0, y - height / 2.0),
        (x - width - 18.0, y - height / 2.0),
    ];
    let inside = |value: f32, most: f32, edge: f32| value.min(most - edge).max(edge);
    let mut best = (f32::INFINITY, Area { x: 0.0, y: 0.0, width, height });
    for (x, y) in places {
        let area = Area { x: inside(x, plot.0 - width, 4.0), y: inside(y, plot.1 - height, 2.0), width, height };
        let hidden: f32 = taken.iter().map(|t| area.overlap(t)).sum();
        if hidden < best.0 {
            best = (hidden, area);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    const RANGE: Range = Range { from: 20.0, to: 60.0, least: 0 };

    fn curve() -> Vec<CurvePoint> {
        vec![CurvePoint::new(30.0, 20), CurvePoint::new(40.0, 50), CurvePoint::new(50.0, 80)]
    }

    fn sheet(points: &[CurvePoint]) -> Sheet<'_> {
        Sheet { points, range: RANGE, fahrenheit: false, read_only: false }
    }

    /// A plot where one degree is ten wide and one percent is two high.
    fn spot(temperature: f32, percent: f32) -> Spot {
        Spot { x: (temperature - 20.0) * 10.0, y: (100.0 - percent) * 2.0, width: 400.0, height: 200.0 }
    }

    fn points(edit: Edit) -> Vec<CurvePoint> {
        match edit {
            Edit::Points(points) => points,
            other => panic!("nothing changed: {other:?}"),
        }
    }

    #[test]
    fn a_point_follows_the_mouse_from_where_it_was_grabbed() {
        let mut editor = Editor::default();
        let start = curve();
        assert_eq!(editor.press(spot(40.4, 52.0), sheet(&start)), Edit::None);
        assert_eq!(editor.selected(), Some(1));
        // Holding still changes nothing, although the grip is off centre.
        assert_eq!(editor.moved(spot(40.4, 52.0), sheet(&start)), Edit::None);
        let moved = points(editor.moved(spot(43.4, 62.0), sheet(&start)));
        assert_eq!(moved[1], CurvePoint::new(43.0, 60));
        editor.release();
        assert_eq!(editor.moved(spot(45.0, 10.0), sheet(&moved)), Edit::None, "let go");
    }

    #[test]
    fn neighbours_come_back_when_the_point_does() {
        let mut editor = Editor::default();
        let start = curve();
        editor.press(spot(40.0, 50.0), sheet(&start));
        let high = points(editor.moved(spot(40.0, 95.0), sheet(&start)));
        assert_eq!(high[2].percent, 95);
        let back = points(editor.moved(spot(40.0, 60.0), sheet(&high)));
        assert_eq!(back[2].percent, 80);
    }

    #[test]
    fn a_click_adds_a_point_that_can_be_dragged_straight_on() {
        let mut editor = Editor::default();
        let start = curve();
        editor.moved(spot(45.2, 65.0), sheet(&start));
        assert_eq!(editor.ghost(), Some(CurvePoint::new(45.0, 65)));
        let added = points(editor.press(spot(45.2, 65.0), sheet(&start)));
        assert_eq!((added.len(), added[2], editor.selected()), (4, CurvePoint::new(45.0, 65), Some(2)));
        assert_eq!(editor.ghost(), None);
        let moved = points(editor.moved(spot(46.2, 70.0), sheet(&added)));
        assert_eq!(moved[2], CurvePoint::new(46.0, 70));
    }

    #[test]
    fn a_built_in_curve_only_says_no() {
        let start = curve();
        let locked = Sheet { read_only: true, ..sheet(&start) };
        let mut editor = Editor::default();
        assert_eq!(editor.press(spot(45.0, 65.0), locked), Edit::Refused);
        assert_eq!(editor.press(spot(40.0, 50.0), locked), Edit::None, "selecting is fine");
        assert_eq!(editor.moved(spot(42.0, 50.0), locked), Edit::Refused);
        assert_eq!(editor.moved(spot(43.0, 50.0), locked), Edit::None, "says so once");
        for key in [Key::Left, Key::Up, Key::Add, Key::Remove] {
            assert_eq!(editor.key(key, false, locked), Edit::Refused, "{key:?}");
        }
        assert_eq!(editor.key(Key::Next, false, locked), Edit::None);
        assert!(!editor.right_press(spot(40.0, 50.0), locked));
    }

    #[test]
    fn everything_works_from_the_keyboard() {
        let mut editor = Editor::default();
        let mut now = curve();
        editor.focus(true, sheet(&now));
        assert_eq!((editor.selected(), editor.spoken_for()), (Some(0), Some(0)));
        editor.key(Key::Next, false, sheet(&now));
        now = points(editor.key(Key::Right, false, sheet(&now)));
        now = points(editor.key(Key::Up, true, sheet(&now)));
        assert_eq!(now[1], CurvePoint::new(41.0, 55));
        editor.key(Key::Last, false, sheet(&now));
        now = points(editor.key(Key::Add, false, sheet(&now)));
        // In the wider gap beside it, on the curve itself.
        assert_eq!((now.len(), now[3]), (4, CurvePoint::new(55.0, 80)));
        now = points(editor.key(Key::Remove, false, sheet(&now)));
        assert_eq!((now.len(), editor.selected()), (3, Some(2)));
        editor.key(Key::First, false, sheet(&now));
        assert_eq!(editor.selected(), Some(0));
        editor.key(Key::Previous, false, sheet(&now));
        assert_eq!(editor.selected(), Some(0));
    }

    #[test]
    fn the_last_two_points_stay() {
        let two = &curve()[..2];
        let mut editor = Editor::default();
        editor.select(Some(1));
        assert_eq!(editor.key(Key::Remove, false, sheet(two)), Edit::None);
        assert!(!editor.right_press(spot(30.0, 20.0), sheet(two)));
    }

    #[test]
    fn steps_are_whole_degrees_in_the_unit_shown() {
        let start = [CurvePoint::new(30.0, 20), CurvePoint::new(units::to_celsius(104.0, true), 50)];
        let mut editor = Editor::default();
        editor.select(Some(1));
        let moved = points(editor.key(Key::Right, false, Sheet { fahrenheit: true, ..sheet(&start) }));
        assert!((units::from_celsius(moved[1].temperature, true) - 105.0).abs() < 1e-9);
    }

    #[test]
    fn nothing_breaks_without_points_or_size() {
        let mut editor = Editor::default();
        let nowhere = Spot { x: 5.0, y: 5.0, width: 0.0, height: 0.0 };
        assert_eq!(editor.press(nowhere, sheet(&[])), Edit::None);
        for key in [Key::Left, Key::Next, Key::Last, Key::Add, Key::Remove] {
            assert_eq!(editor.key(key, false, sheet(&[])), Edit::None);
        }
        editor.select(Some(7));
        editor.keep_within(3);
        assert_eq!(editor.selected(), None);
    }

    #[test]
    fn labels_avoid_points_and_each_other() {
        let plot = (400.0, 200.0);
        let first = place_label((200.0, 100.0), (80.0, 24.0), plot, &[]);
        assert!(first.x + first.width <= 200.0 && first.y + first.height <= 100.0, "above left when it is free: {first:?}");
        let second = place_label((210.0, 100.0), (80.0, 24.0), plot, &[first, Area::around(210.0, 100.0, 9.0)]);
        assert_eq!(second.overlap(&first), 0.0);
        let corner = place_label((398.0, 2.0), (80.0, 24.0), plot, &[]);
        assert!(corner.x >= 0.0 && corner.x + corner.width <= 400.0 && corner.y >= 0.0);
    }
}
