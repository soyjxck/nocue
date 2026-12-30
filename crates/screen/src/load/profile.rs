// SPDX-License-Identifier: GPL-3.0-or-later
use crate::canvas::Pixel;

/// Turns the colours of a picture into those of an ordinary (sRGB) screen. Phones and Macs write pictures for screens with a wider
/// range, which would look pale without this.
///
/// Only the kind of profile that such pictures have: a curve for each colour, and a matrix.
pub struct Profile {
    /// How bright each value of each colour really is, from 0 to 1.
    curves: [Vec<f32>; 3],
    matrix: [[f32; 3]; 3],
}

/// From the profile's colour space, XYZ under D50 light, to linear sRGB.
const TO_SCREEN: [[f32; 3]; 3] =
    [[3.133_856, -1.616_867, -0.490_615], [-0.978_768, 1.916_142, 0.033_454], [0.071_945, -0.228_991, 1.405_243]];

impl Profile {
    /// `None` for sRGB itself, and for profiles of another kind. Those pictures are used as they are.
    pub fn read(icc: &[u8]) -> Option<Self> {
        if icc.get(16..24)? != b"RGB XYZ " {
            return None;
        }
        let tag = |name: &[u8; 4]| {
            let mut list = icc.get(132..)?.as_chunks::<12>().0.iter().take(number(icc, 128)? as usize);
            let entry = list.find(|entry| entry.starts_with(name))?;
            icc.get(number(entry, 4)? as usize..)
        };
        let mut columns = [[0.0; 3]; 3];
        for (column, name) in columns.iter_mut().zip([b"rXYZ", b"gXYZ", b"bXYZ"]) {
            let data = tag(name)?.strip_prefix(b"XYZ ")?;
            for (i, value) in column.iter_mut().enumerate() {
                *value = fixed(data, 4 + i * 4)?;
            }
        }
        let row = |to: [f32; 3]| columns.map(|from| to[0] * from[0] + to[1] * from[1] + to[2] * from[2]);
        let profile = Self { curves: [curve(tag(b"rTRC")?)?, curve(tag(b"gTRC")?)?, curve(tag(b"bTRC")?)?], matrix: TO_SCREEN.map(row) };
        (!profile.changes_nothing()).then_some(profile)
    }

    fn changes_nothing(&self) -> bool {
        let same = |a: f32, b: f32, by: f32| (a - b).abs() < by;
        let straight = (0..9).all(|i| same(self.matrix[i / 3][i % 3], f32::from(u8::from(i % 4 == 0)), 0.01));
        straight && self.curves.iter().all(|curve| [32u8, 96, 160, 224].iter().all(|v| same(curve[usize::from(*v)], linear(*v), 0.005)))
    }

    /// Premultiplied pixels.
    pub fn apply(&self, pixels: &mut [Pixel]) {
        const STEPS: usize = 4095;
        let encoded: Vec<f32> = (0..=STEPS).map(|i| encoded(i as f32 / STEPS as f32) * 255.0).collect();
        for pixel in pixels.iter_mut().filter(|pixel| pixel[3] > 0) {
            let alpha = u32::from(pixel[3]);
            let light: [f32; 3] = std::array::from_fn(|i| self.curves[i][(u32::from(pixel[i]) * 255 / alpha).min(255) as usize]);
            for (value, row) in pixel.iter_mut().zip(&self.matrix) {
                let sum = row[0] * light[0] + row[1] * light[1] + row[2] * light[2];
                *value = (encoded[(sum.clamp(0.0, 1.0) * STEPS as f32 + 0.5) as usize] * alpha as f32 / 255.0 + 0.5) as u8;
            }
        }
    }
}

fn curve(data: &[u8]) -> Option<Vec<f32>> {
    let at = |f: &dyn Fn(f32) -> f32| -> Vec<f32> { (0..=255u8).map(|v| f(f32::from(v) / 255.0).clamp(0.0, 1.0)).collect() };
    if let Some(data) = data.strip_prefix(b"curv") {
        let count = number(data, 4)? as usize;
        let table: Vec<f32> = data.get(8..)?.as_chunks().0.iter().take(count).map(|v| f32::from(u16::from_be_bytes(*v))).collect();
        return match table.as_slice() {
            [] => (count == 0).then(|| at(&|x| x)),
            [gamma] => Some(at(&|x| x.powf(gamma / 256.0))),
            table if table.len() == count => Some(at(&|x| {
                let place = x * (table.len() - 1) as f32;
                let (low, high) = (table[place as usize], table[(place.ceil() as usize).min(table.len() - 1)]);
                (low + (high - low) * place.fract()) / 65535.0
            })),
            _ => None,
        };
    }
    let data = data.strip_prefix(b"para")?;
    let kind = number(data, 4)? >> 16;
    let value = |i: usize| fixed(data, 8 + i * 4);
    let g = value(0)?;
    // The five shapes in the ICC specification, all written as the last one.
    let [a, b, c, d, e, f] = match kind {
        0 => [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        1 => [value(1)?, value(2)?, 0.0, -value(2)? / value(1)?, 0.0, 0.0],
        2 => [value(1)?, value(2)?, 0.0, -value(2)? / value(1)?, value(3)?, value(3)?],
        3 => [value(1)?, value(2)?, value(3)?, value(4)?, 0.0, 0.0],
        4 => [value(1)?, value(2)?, value(3)?, value(4)?, value(5)?, value(6)?],
        _ => return None,
    };
    let curve = at(&|x| if x >= d { (a * x + b).max(0.0).powf(g) + e } else { c * x + f });
    curve.iter().all(|v| v.is_finite()).then_some(curve)
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// A number with 16 bits after the point.
fn fixed(data: &[u8], at: usize) -> Option<f32> {
    Some(number(data, at)? as i32 as f32 / 65536.0)
}

fn linear(value: u8) -> f32 {
    let v = f32::from(value) / 255.0;
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn encoded(value: f32) -> f32 {
    if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
}
