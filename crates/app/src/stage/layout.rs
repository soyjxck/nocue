// SPDX-License-Identifier: GPL-3.0-or-later
//! Where everything stands. What belongs together is one block, and the blocks stand in as many rows as make all of it largest.

use super::Kind;

// Natural sizes, in logical pixels. All of it is scaled together to fit.
const FAN: f32 = 108.0;
const FAN_GAP: f32 = 6.0;
/// What fans are mounted on reaches this far past them.
const RIM: f32 = 9.0;
// Give the display two fan widths even with the wider navigation rail.
// Keep the combined span unchanged so the fan banks still line up.
const PUMP: f32 = FAN * 2.0;
const HOSE: f32 = 76.0;
/// From one radiator of a loop to the next.
const BETWEEN: f32 = 40.0;
const STRIP: (f32, f32) = (22.0, 222.0);
const STRIP_GAP: f32 = 18.0;
const DOT: f32 = 40.0;
const DOT_GAP: f32 = 12.0;
/// A keyboard beside a fan is about this high.
const FIELD: f32 = 132.0;
/// Between the pump, the fans and the strips of one device.
const GAP: f32 = 34.0;
const GROUP_GAP: f32 = 56.0;
const ROW_GAP: f32 = 18.0;
/// Nothing touches the ends of the stage.
const EDGE: f32 = 14.0;
/// The words below a device keep their size, whatever happens to the picture.
pub const WORDS: f32 = 26.0;
/// Larger than this a picture shows nothing more.
const LARGEST: f32 = 2.5;

// On the shelf, where every device has a tile of its own.
const TILE: f32 = 248.0;
const LARGEST_TILE: f32 = 560.0;
const MOST_TILES: usize = 6;
const TILE_GAP: f32 = 12.0;
const TILE_EDGE: f32 = 16.0;
/// How high the picture is, by the width of the tile, and the room for the words below it.
const PICTURE: f32 = 0.46;
const TILE_WORDS: f32 = 78.0;

// On the grid, where all devices are in sight at once.
const LEAST_CELL: f32 = 112.0;
const CELL_EDGE: (f32, f32) = (10.0, 6.0);
const CELL_WORDS: f32 = 24.0;

/// A place on the stage, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Place {
    fn moved(self, scale: f32, x: f32, y: f32) -> Self {
        Self { x: x + self.x * scale, y: y + self.y * scale, width: self.width * scale, height: self.height * scale }
    }

    fn middle(self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// What stands together: the parts of one device, or of one group of fans.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub kinds: Vec<Kind>,
    /// The first of its fans are on these radiators. All others stand by themselves.
    pub radiators: Vec<Radiator>,
}

/// How many fans are on it, and how many of them beside each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Radiator {
    pub fans: usize,
    pub columns: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    /// All of a block, without the words below it.
    pub place: Place,
    /// Where words below it would stand best: the middle of its fans, or of all of it.
    pub middle: f32,
    /// Where they can start, and how long they can be without touching those of its neighbours.
    pub words: (f32, f32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// In the order in which the parts were given.
    pub parts: Vec<Place>,
    /// One for each block.
    pub groups: Vec<Group>,
    /// The radiators.
    pub bodies: Vec<Place>,
    /// From the pumps to the radiators and back, as path commands in logical pixels, and how thick they are.
    pub hoses: Vec<(String, f32)>,
}

/// A block on its own, at its natural size.
struct Natural {
    size: (f32, f32),
    parts: Vec<Place>,
    bodies: Vec<Place>,
    /// The pump that the hoses start from.
    pump: Option<Place>,
    /// The part of it that words stand below.
    words: (f32, f32),
}

/// How many beside each other when nothing says how they are mounted.
fn columns(count: usize) -> usize {
    let rows = match count {
        0..=3 => 1,
        4..=10 => 2,
        _ => 3,
    };
    count.div_ceil(rows).max(1)
}

fn field_width(kind: &Kind) -> f32 {
    match kind {
        Kind::Field { across, down } => FIELD * (f32::from(*across) / f32::from((*down).max(1))).clamp(0.2, 12.0),
        _ => 0.0,
    }
}

impl Natural {
    fn new(block: &Block) -> Self {
        let kinds = &block.kinds;
        let count = |kind: Kind| kinds.iter().filter(|k| **k == kind).count();
        let (pumps, fans, strips, dots) = (count(Kind::Pump), count(Kind::Fan), count(Kind::Strip), count(Kind::Dot));
        let field = |count: usize, columns: usize, size: f32, gap: f32| {
            let (columns, rows) = (columns.clamp(1, count.max(1)), count.div_ceil(columns.max(1)));
            (columns as f32 * (size + gap) - gap, rows as f32 * (size + gap) - gap)
        };
        // Never more fans on radiators than there are.
        let mut left = fans;
        let radiators: Vec<Radiator> = block
            .radiators
            .iter()
            .map(|radiator| {
                let fans = radiator.fans.min(left);
                left -= fans;
                Radiator { fans, columns: radiator.columns.max(1) }
            })
            .filter(|radiator| radiator.fans > 0)
            .collect();
        let loose = Radiator { fans: left, columns: columns(left) };
        let size_of = |r: &Radiator, rim: f32| {
            let (width, height) = field(r.fans, r.columns, FAN, FAN_GAP);
            (width + 2.0 * rim, height + 2.0 * rim)
        };
        let dot_block = field(dots, columns(dots), DOT, DOT_GAP);
        let has_field = kinds.iter().any(|k| matches!(k, Kind::Field { .. }));

        let mut height = 0.0f32;
        let highest = radiators.iter().map(|r| size_of(r, RIM).1).fold(0.0, f32::max);
        for (is_there, high) in [
            (pumps > 0, PUMP),
            (!radiators.is_empty(), highest),
            (loose.fans > 0, size_of(&loose, 0.0).1),
            (strips > 0, STRIP.1),
            (dots > 0, dot_block.1),
            (has_field, FIELD),
        ] {
            if is_there {
                height = height.max(high);
            }
        }

        // From left to right: pumps, radiators, other fans, strips, keyboards, single lights.
        let mut x = 0.0;
        let mut start = |width: f32, gap: f32| {
            let at = if x > 0.0 { x + gap } else { x };
            x = at + width;
            at
        };
        let pumps_at = if pumps > 0 { start(pumps as f32 * (PUMP + GAP) - GAP, GAP) } else { 0.0 };
        let mut fan_places: Vec<Place> = Vec::with_capacity(fans);
        let mut mount = |at: f32, radiator: &Radiator, rim: f32| {
            let (width, high) = size_of(radiator, rim);
            let top = (height - high) / 2.0;
            fan_places.extend((0..radiator.fans).map(|i| {
                let (column, row) = (i % radiator.columns, i / radiator.columns);
                // A last row that isn't full stands in the middle.
                let in_row = (radiator.fans - row * radiator.columns).min(radiator.columns);
                let indent = (radiator.columns.min(radiator.fans) - in_row) as f32 * (FAN + FAN_GAP) / 2.0;
                Place {
                    x: at + rim + indent + column as f32 * (FAN + FAN_GAP),
                    y: top + rim + row as f32 * (FAN + FAN_GAP),
                    width: FAN,
                    height: FAN,
                }
            }));
            Place { x: at, y: top, width, height: high }
        };
        let mut bodies: Vec<Place> = Vec::with_capacity(radiators.len());
        for radiator in &radiators {
            let gap = if bodies.is_empty() { HOSE } else { BETWEEN };
            bodies.push(mount(start(size_of(radiator, RIM).0, gap), radiator, RIM));
        }
        let loose = (loose.fans > 0).then(|| mount(start(size_of(&loose, 0.0).0, GAP), &loose, 0.0));
        let strips_at = if strips > 0 { start(strips as f32 * (STRIP.0 + STRIP_GAP) - STRIP_GAP, GAP) } else { 0.0 };
        let mut fields: Vec<f32> = kinds.iter().filter(|k| matches!(k, Kind::Field { .. })).map(|k| start(field_width(k), GAP)).collect();
        fields.reverse();
        let dots_at = if dots > 0 { start(dot_block.0, GAP) } else { 0.0 };

        let mut seen = [0usize; 4];
        let mut next = |i: usize| {
            seen[i] += 1;
            seen[i] - 1
        };
        let parts = kinds
            .iter()
            .map(|kind| match kind {
                Kind::Pump => Place { x: pumps_at + next(0) as f32 * (PUMP + GAP), y: (height - PUMP) / 2.0, width: PUMP, height: PUMP },
                Kind::Fan => fan_places[next(1)],
                Kind::Strip => Place {
                    x: strips_at + next(2) as f32 * (STRIP.0 + STRIP_GAP),
                    y: (height - STRIP.1) / 2.0,
                    width: STRIP.0,
                    height: STRIP.1,
                },
                Kind::Dot => {
                    let i = next(3);
                    let (column, row) = (i % columns(dots), i / columns(dots));
                    Place {
                        x: dots_at + column as f32 * (DOT + DOT_GAP),
                        y: (height - dot_block.1) / 2.0 + row as f32 * (DOT + DOT_GAP),
                        width: DOT,
                        height: DOT,
                    }
                }
                Kind::Field { .. } => {
                    Place { x: fields.pop().unwrap_or(0.0), y: (height - FIELD) / 2.0, width: field_width(kind), height: FIELD }
                }
            })
            .collect();
        let words = match (bodies.first(), bodies.last(), loose) {
            (Some(first), Some(last), _) => (first.x, last.x + last.width - first.x),
            (_, _, Some(loose)) if pumps > 0 => (loose.x, loose.width),
            _ => (0.0, x),
        };
        // The last one stands next to the radiators.
        let pump = (pumps > 0 && !bodies.is_empty()).then(|| Place {
            x: pumps_at + (pumps - 1) as f32 * (PUMP + GAP),
            y: (height - PUMP) / 2.0,
            width: PUMP,
            height: PUMP,
        });
        Self { size: (x.max(1.0), height.max(1.0)), parts, bodies, pump, words }
    }
}

/// From the right side of the pump to the left side of the first radiator, and from each of them to the next: one above the other.
fn hoses(pump: Place, bodies: &[Place], scale: f32) -> String {
    let Some(first) = bodies.first() else { return String::new() };
    let ((px, py), radius) = (pump.middle(), pump.width / 2.0);
    let end = |body: &Place, up: f32| body.y + body.height * (0.5 + up * 0.36);
    let way = |up: f32| {
        // They come out from under the pump.
        let (from_x, from_y) = (px + radius * 0.60, py + up * radius * 0.36);
        let (to_x, to_y) = (first.x + 5.0 * scale, end(first, up));
        let long = to_x - from_x;
        let (a, b) = ((from_x + long * 0.42, from_y + up * long * 0.42), (to_x - long * 0.42, to_y));
        format!("M{from_x:.1} {from_y:.1} C{:.1} {:.1} {:.1} {:.1} {to_x:.1} {to_y:.1}", a.0, a.1, b.0, b.1)
    };
    let mut path = format!("{} {}", way(-1.0), way(1.0));
    for two in bodies.windows(2) {
        let (from, to) = (two[0].x + two[0].width - 5.0 * scale, two[1].x + 5.0 * scale);
        for up in [-1.0, 1.0] {
            path += &format!(" M{from:.1} {:.1} L{to:.1} {:.1}", end(&two[0], up), end(&two[1], up));
        }
    }
    path
}

/// Every device in a tile of its own. The tiles are as large as they can be with all of them in sight, or else small ones on several screens.
pub fn shelf(blocks: &[Block], (width, height): (f32, f32)) -> Layout {
    let beside = |tile: f32| (((width + TILE_GAP) / (tile + TILE_GAP)) as usize).clamp(1, MOST_TILES).min(blocks.len().max(1));
    let tile = |columns: usize| ((width + TILE_GAP) / columns as f32 - TILE_GAP).clamp(1.0, LARGEST_TILE);
    let high = |tile: f32| TILE_EDGE + tile * PICTURE + TILE_WORDS;
    let fits = |columns: &usize| blocks.len().div_ceil(*columns) as f32 * (high(tile(*columns)) + TILE_GAP) - TILE_GAP <= height;
    // Two or three look best in one row.
    let fewest = if blocks.len() <= 3 { beside(TILE) } else { beside(LARGEST_TILE) };
    let columns = (fewest..=beside(TILE)).find(fits).unwrap_or(beside(TILE));
    let tile = tile(columns);
    let (picture, room, height) = (tile * PICTURE, height, high(tile));
    // Whatever is left over goes to both sides, and a little more of it below than above.
    let left = (width - columns as f32 * (tile + TILE_GAP) + TILE_GAP).max(0.0) / 2.0;
    let top = (room - blocks.len().div_ceil(columns) as f32 * (height + TILE_GAP) + TILE_GAP).max(0.0) * 0.4;
    let mut layout = Layout::default();
    for (i, block) in blocks.iter().enumerate() {
        let (x, y) = (left + (i % columns) as f32 * (tile + TILE_GAP), top + (i / columns) as f32 * (height + TILE_GAP));
        let area = Place { x: x + TILE_EDGE, y: y + TILE_EDGE, width: tile - 2.0 * TILE_EDGE, height: picture };
        let on_it = if block.kinds.is_empty() { Layout::default() } else { arrange_in(std::slice::from_ref(block), area, 0.0) };
        layout.parts.extend(on_it.parts);
        layout.bodies.extend(on_it.bodies);
        layout.hoses.extend(on_it.hoses);
        let group = on_it.groups.into_iter().next().unwrap_or_default();
        layout.groups.push(Group { place: Place { x, y, width: tile, height }, words: (x, tile), ..group });
    }
    layout
}

/// Every device in a cell of the same size with its name below it, in as many columns as make the pictures largest.
pub fn grid(blocks: &[Block], (width, height): (f32, f32)) -> Layout {
    let naturals: Vec<Natural> = blocks.iter().map(Natural::new).collect();
    let cell = |columns: usize| (width / columns as f32, height / blocks.len().div_ceil(columns).max(1) as f32);
    let room = |columns| (cell(columns).0 - 2.0 * CELL_EDGE.0, cell(columns).1 - 2.0 * CELL_EDGE.1 - CELL_WORDS);
    let large = |columns: &usize| {
        let (across, down) = room(*columns);
        naturals.iter().map(|n| (across / n.size.0).min(down / n.size.1).clamp(0.0, LARGEST)).sum::<f32>()
    };
    let most = ((width / LEAST_CELL) as usize).clamp(1, blocks.len().max(1));
    // Of equally good ones the one with the fewest columns, which has the longest names.
    let columns = (1..=most).rev().max_by(|a, b| large(a).total_cmp(&large(b))).unwrap_or(1);
    let ((across, down), (wide, high)) = (cell(columns), room(columns));
    let mut layout = Layout::default();
    for (i, block) in blocks.iter().enumerate() {
        // The last row stands in the middle.
        let missing = columns - (blocks.len() - i / columns * columns).min(columns);
        let (x, y) = ((i % columns) as f32 * across + missing as f32 * across / 2.0, (i / columns) as f32 * down);
        let on_it =
            arrange_in(std::slice::from_ref(block), Place { x: x + CELL_EDGE.0, y: y + CELL_EDGE.1, width: wide, height: high }, 0.0);
        layout.parts.extend(on_it.parts);
        layout.bodies.extend(on_it.bodies);
        layout.hoses.extend(on_it.hoses);
        let group = on_it.groups.into_iter().next().unwrap_or_default();
        layout.groups.push(Group { place: Place { x, y, width: across, height: down }, words: (x + 4.0, across - 8.0), ..group });
    }
    layout
}

/// `words` is the room that is kept below each device.
pub fn arrange(blocks: &[Block], (width, height): (f32, f32), words: f32) -> Layout {
    arrange_in(blocks, Place { x: 0.0, y: 0.0, width, height }, words)
}

fn arrange_in(blocks: &[Block], area: Place, words: f32) -> Layout {
    let edge = EDGE.min(area.width * 0.05);
    let (width, height) = (area.width - 2.0 * edge, area.height);
    let naturals: Vec<Natural> = blocks.iter().map(Natural::new).collect();
    if naturals.is_empty() || width < 1.0 || height < 1.0 {
        return Layout {
            parts: vec![Place::default(); blocks.iter().map(|b| b.kinds.len()).sum()],
            groups: vec![Group::default(); blocks.len()],
            ..Layout::default()
        };
    }
    let wide = |row: &[Natural]| row.iter().map(|n| n.size.0 + GROUP_GAP).sum::<f32>() - GROUP_GAP;
    let high = |row: &[Natural]| row.iter().map(|n| n.size.1).fold(0.0, f32::max);
    let scale_of = |rows: &[&[Natural]]| {
        let widest = rows.iter().map(|row| wide(row)).fold(1.0, f32::max);
        let all: f32 = rows.iter().map(|row| high(row)).sum::<f32>() + ROW_GAP * (rows.len() - 1) as f32;
        let room = (height - words * rows.len() as f32).max(1.0);
        (width / widest).min(room / all.max(1.0)).clamp(0.02, LARGEST)
    };
    // Every way to break them into rows, as long as there aren't too many. Each bit is a break after a device.
    let breaks = (naturals.len() - 1).min(9);
    let rows_of = |ways: u32| {
        let mut rows = Vec::new();
        let mut from = 0;
        for i in 0..naturals.len() {
            if i + 1 == naturals.len() || (i < breaks && ways & (1 << i) != 0) {
                rows.push(&naturals[from..=i]);
                from = i + 1;
            }
        }
        rows
    };
    let best = (0..1u32 << breaks).map(rows_of).map(|rows| (scale_of(&rows), rows));
    // Of equally large ones the first, which has the fewest rows.
    let Some((scale, rows)) = best.reduce(|best, next| if next.0 > best.0 + 0.001 { next } else { best }) else { return Layout::default() };

    let all: f32 = rows.iter().map(|row| high(row) * scale + words).sum::<f32>() + ROW_GAP * scale * (rows.len() - 1) as f32;
    let mut y = area.y + (height - all) / 2.0;
    let mut layout = Layout::default();
    for row in rows {
        // Whatever is left over goes between the devices first, but not without end.
        let spare = (width - wide(row) * scale).max(0.0) / (row.len() + 1) as f32;
        let more = spare.min(46.0 * scale);
        let mut x = area.x + edge + (width - wide(row) * scale - more * (row.len() - 1) as f32) / 2.0;
        // Half of the gap to a neighbour belongs to each of them.
        let half_gap = (GROUP_GAP * scale + more) / 2.0;
        for (i, block) in row.iter().enumerate() {
            let top = y + (high(row) - block.size.1) * scale / 2.0;
            let moved = |place: &Place| place.moved(scale, x, top);
            layout.parts.extend(block.parts.iter().map(moved));
            let bodies: Vec<Place> = block.bodies.iter().map(moved).collect();
            if let Some(pump) = &block.pump {
                layout.hoses.push((hoses(moved(pump), &bodies, scale), 17.0 * scale));
            }
            layout.bodies.extend(bodies);
            let start = if i == 0 { area.x } else { x - half_gap + 4.0 };
            let end = if i + 1 == row.len() { area.x + area.width } else { x + block.size.0 * scale + half_gap - 4.0 };
            layout.groups.push(Group {
                place: Place { x, y: top, width: block.size.0 * scale, height: block.size.1 * scale },
                middle: x + (block.words.0 + block.words.1 / 2.0) * scale,
                words: (start, (end - start).max(0.0)),
            });
            x += (block.size.0 + GROUP_GAP) * scale + more;
        }
        y += high(row) * scale + words + ROW_GAP * scale;
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYBOARD: Kind = Kind::Field { across: 2250, down: 650 };

    /// Fans by themselves.
    fn loose(kinds: &[Kind]) -> Block {
        Block { kinds: kinds.to_vec(), radiators: Vec::new() }
    }

    /// A pump with fans on radiators, and with others beside them.
    fn cooler(radiators: &[(usize, usize)], others: usize) -> Block {
        let radiators: Vec<_> = radiators.iter().map(|&(fans, columns)| Radiator { fans, columns }).collect();
        let fans = radiators.iter().map(|r| r.fans).sum::<usize>() + others;
        Block { kinds: [vec![Kind::Pump], vec![Kind::Fan; fans]].concat(), radiators }
    }

    fn check(devices: &[Block], width: f32, height: f32) -> Layout {
        check_layout(arrange(devices, (width, height), WORDS), devices, width, height)
    }

    fn check_layout(layout: Layout, devices: &[Block], width: f32, height: f32) -> Layout {
        assert_eq!(layout.parts.len(), devices.iter().map(|d| d.kinds.len()).sum::<usize>());
        assert_eq!(layout.groups.len(), devices.len());
        for (i, a) in layout.parts.iter().enumerate() {
            let is_inside = a.x >= -0.1 && a.y >= -0.1 && a.x + a.width <= width + 0.1 && a.y + a.height <= height + 0.1;
            assert!(is_inside && a.width > 0.0, "{devices:?} {width} {height} {a:?}");
            for b in &layout.parts[..i] {
                let is_apart =
                    a.x + a.width <= b.x + 0.1 || b.x + b.width <= a.x + 0.1 || a.y + a.height <= b.y + 0.1 || b.y + b.height <= a.y + 0.1;
                assert!(is_apart, "{devices:?} {a:?} {b:?}");
            }
        }
        // Words below devices that stand beside each other never touch.
        for (i, a) in layout.groups.iter().enumerate() {
            let row = layout.groups[..i].iter().filter(|b| (b.place.y + b.place.height - a.place.y - a.place.height).abs() < 24.0);
            for b in row {
                let is_apart = a.words.0 >= b.words.0 + b.words.1 - 0.1 || b.words.0 >= a.words.0 + a.words.1 - 0.1;
                assert!(is_apart && a.words.1 >= 0.0, "{devices:?} {:?} {:?}", a.words, b.words);
            }
        }
        layout
    }

    #[test]
    fn everything_fits_and_nothing_overlaps() {
        use Kind::{Dot, Fan, Pump, Strip};
        let all: [&[Kind]; 7] = [&[Fan, Fan, Fan, Strip, Strip], &[Strip; 6], &[Strip; 4], &[Pump], &[KEYBOARD], &[Dot; 8], &[Dot; 3]];
        let hub = Block { kinds: [&[Pump, Pump][..], &[Fan; 9]].concat(), radiators: vec![Radiator { fans: 3, columns: 3 }] };
        let full: Vec<Block> = [vec![hub], all.iter().map(|kinds| loose(kinds)).collect()].concat();
        let cases = [
            vec![cooler(&[(6, 3)], 0), loose(&[Strip, Strip])],
            vec![cooler(&[(2, 2)], 0)],
            vec![cooler(&[(3, 3)], 0), loose(&[Fan; 3]), loose(&[Fan]), loose(&[Strip; 8])],
            vec![cooler(&[(3, 3), (2, 2)], 4)],
            vec![cooler(&[], 6)],
            vec![cooler(&[(4, 2)], 0), loose(&[Fan; 15])],
            vec![loose(&[Pump])],
            vec![loose(&[Fan])],
            vec![loose(&[KEYBOARD, KEYBOARD, Dot])],
            full.clone(),
            full[..2].to_vec(),
            vec![loose(&[Dot]); 14],
        ];
        for devices in &cases {
            for (width, height) in [(856.0, 268.0), (616.0, 150.0), (1300.0, 520.0), (100.0, 206.0), (1900.0, 900.0)] {
                check(devices, width, height);
                // The window is never as narrow as that.
                if width > 500.0 {
                    check_layout(grid(devices, (width, height)), devices, width, height);
                }
                // The shelf goes on further down than can be seen.
                check_layout(shelf(devices, (width, height)), devices, width, 1e6);
            }
        }
        for nothing in [arrange(&[], (900.0, 206.0), WORDS), grid(&[], (900.0, 206.0)), shelf(&[], (900.0, 206.0))] {
            assert!(nothing.parts.is_empty() && nothing.groups.is_empty());
        }
        for size in [(0.0, 0.0), (0.0, 300.0), (300.0, 0.0)] {
            assert_eq!(grid(&full, size).groups.len(), full.len());
            assert_eq!(shelf(&full, size).groups.len(), full.len());
        }
        assert_eq!(arrange(&cases[0], (0.0, 0.0), WORDS).parts.len(), 9, "before the window has a size");
    }

    #[test]
    fn more_devices_take_more_rows_when_that_makes_them_larger() {
        let one = check(&[cooler(&[(6, 3)], 0)], 856.0, 268.0);
        assert!(one.parts[0].width > 170.0, "a single cooler fills the stage: {:?}", one.parts[0]);
        let four = check(&vec![cooler(&[(6, 3)], 0); 4], 856.0, 500.0);
        assert_eq!(rows(&four), 2);
    }

    fn rows(layout: &Layout) -> usize {
        layout.groups.iter().map(|g| g.place.y as i32).collect::<std::collections::BTreeSet<_>>().len()
    }

    #[test]
    fn the_shelf_makes_its_tiles_as_large_as_the_page_allows() {
        let devices = |count| vec![loose(&[Kind::Fan; 3]); count];
        let three = shelf(&devices(3), (866.0, 590.0));
        assert_eq!(rows(&three), 1, "few of them stand in one row");
        assert!(three.groups[0].place.y > 50.0, "in the middle of the page: {:?}", three.groups[0].place);
        // Ten don't fit, so the tiles are small and the page can be scrolled.
        let small = shelf(&devices(10), (866.0, 590.0));
        assert_eq!((rows(&small), small.groups[0].place.y), (4, 0.0));
        let large = shelf(&devices(10), (2440.0, 1300.0));
        assert!(large.groups[0].place.width > 500.0 && rows(&large) == 3, "{:?}", large.groups[0].place);
        // One without a picture has a place too.
        assert_eq!(shelf(&[loose(&[]), loose(&[Kind::Pump])], (866.0, 590.0)).groups.len(), 2);
    }

    #[test]
    fn names_on_the_grid_stand_on_one_line() {
        let kinds: [&[Kind]; 5] = [&[Kind::Pump; 2], &[KEYBOARD], &[Kind::Strip; 6], &[Kind::Dot], &[Kind::Fan; 9]];
        let devices = kinds.map(loose);
        let layout = grid(&devices, (856.0, 230.0));
        let ends = layout.groups.iter().map(|g| (g.place.y + g.place.height) as i32).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ends.len(), rows(&layout));
        assert!(layout.groups.iter().all(|g| g.words.1 > 100.0), "room for a name");
    }

    #[test]
    fn hoses_go_from_the_pump_through_every_radiator() {
        let layout = check(&[cooler(&[(3, 3), (2, 2)], 2), loose(&[Kind::Fan; 2])], 1200.0, 268.0);
        assert_eq!((layout.bodies.len(), layout.hoses.len()), (2, 1));
        // Two from the pump, and two from one radiator to the other.
        assert_eq!((layout.hoses[0].0.matches('C').count(), layout.hoses[0].0.matches('L').count()), (2, 2));
        let is_on = |fan: &Place, body: &Place| fan.x >= body.x && fan.x + fan.width <= body.x + body.width && fan.y >= body.y;
        let (first, second) = (layout.bodies[0], layout.bodies[1]);
        assert!(layout.parts[1..4].iter().all(|fan| is_on(fan, &first)) && layout.parts[4..6].iter().all(|fan| is_on(fan, &second)));
        assert!(layout.parts[6..].iter().all(|fan| !is_on(fan, &first) && !is_on(fan, &second)), "these are in the case");
        // Push and pull on one with room for three, and nothing to mount without fans.
        let both_sides = check(&[cooler(&[(6, 3)], 0)], 900.0, 268.0);
        assert!((both_sides.parts[1].x - both_sides.parts[4].x).abs() < 0.1 && both_sides.parts[1].y < both_sides.parts[4].y);
        assert!(check(&[cooler(&[(0, 3)], 0)], 900.0, 268.0).hoses.is_empty());
        // More on the radiator than there are.
        assert_eq!(
            check(&[Block { kinds: vec![Kind::Pump, Kind::Fan], radiators: vec![Radiator { fans: 9, columns: 0 }] }], 900.0, 268.0)
                .parts
                .len(),
            2
        );
    }
}
