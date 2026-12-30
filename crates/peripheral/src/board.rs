// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the keys are, in hundredths of a key.
//!
//! The light of a key has the number of the key, so a keyboard only has to say which blocks of keys it consists of. The blocks are those of any
//! keyboard on the market. The maps of the reference have the same keys, but several of them show arrows, number pads and side lights in the
//! wrong place.
use nocue_core::device::Place;

/// Keys side by side: how far down, how far to the right, how wide each of them is, and their numbers.
pub(crate) type Run = (i16, i16, u16, &'static [u8]);

/// What the keyboard says about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    /// American, with an Enter key of one row.
    #[default]
    Ansi,
    /// European, with a tall Enter key and one key more beside the left Shift.
    Iso,
}

const KEY: u16 = 100;
/// From top to bottom: the function keys, the digits, and so on down to the space bar.
const F: i16 = 0;
const DIGITS: i16 = 125;
const Q: i16 = 225;
const A: i16 = 325;
const Z: i16 = 425;
const SPACE: i16 = 525;
const TOP: i16 = -125;

const BACKSLASH: u8 = 49;
const ENTER: u8 = 40;
const LEFT_SHIFT: u8 = 106;
/// Only on ISO keyboards: beside Enter, and between the left Shift and Z.
pub(crate) const ISO_KEYS: [u8; 2] = [50, 100];

pub(crate) const LETTERS: &[Run] = &[
    (DIGITS, 100, KEY, &[30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 45, 46]),
    (DIGITS, 1300, 200, &[42]),
    (Q, 0, 150, &[43]),
    (Q, 150, KEY, &[20, 26, 8, 21, 23, 28, 24, 12, 18, 19, 47, 48]),
    (Q, 1350, 150, &[BACKSLASH]),
    (A, 0, 175, &[57]),
    (A, 175, KEY, &[4, 22, 7, 9, 10, 11, 13, 14, 15, 51, 52]),
    (A, 1275, 225, &[ENTER]),
    (Z, 0, 225, &[LEFT_SHIFT]),
    (Z, 225, KEY, &[29, 27, 6, 25, 5, 17, 16, 54, 55, 56]),
];
pub(crate) const LONG_SHIFT: &[Run] = &[(Z, 1225, 275, &[110])];
pub(crate) const SHORT_SHIFT: &[Run] = &[(Z, 1225, 175, &[110])];
pub(crate) const ESCAPE: &[Run] = &[(F, 0, KEY, &[41]), (DIGITS, 0, KEY, &[53])];
/// On keyboards without function keys it is where others have the key above Tab.
pub(crate) const LOW_ESCAPE: &[Run] = &[(DIGITS, 0, KEY, &[41])];
pub(crate) const F_KEYS: &[Run] = &[(F, 200, KEY, &[58, 59, 60, 61]), (F, 650, KEY, &[62, 63, 64, 65]), (F, 1100, KEY, &[66, 67, 68, 69])];
pub(crate) const CLOSE_F_KEYS: &[Run] =
    &[(F, 125, KEY, &[58, 59, 60, 61]), (F, 550, KEY, &[62, 63, 64, 65]), (F, 975, KEY, &[66, 67, 68, 69]), (F, 1400, KEY, &[76])];
pub(crate) const PRINT: &[Run] = &[(F, 1525, KEY, &[70, 71, 72])];
pub(crate) const PAGES: &[Run] = &[(DIGITS, 1525, KEY, &[73, 74, 75]), (Q, 1525, KEY, &[76, 77, 78])];
pub(crate) const ARROWS: &[Run] = &[(Z, 1625, KEY, &[82]), (SPACE, 1525, KEY, &[80, 81, 79])];
pub(crate) const PAD: &[Run] = &[
    (DIGITS, 1850, KEY, &[83, 84, 85, 86]),
    (Q, 1850, KEY, &[95, 96, 97, 87]),
    (A, 1850, KEY, &[92, 93, 94]),
    (Z, 1850, KEY, &[89, 90, 91, 88]),
    (SPACE, 1850, 200, &[98]),
    (SPACE, 2050, KEY, &[99]),
];
pub(crate) const MEDIA: &[Run] = &[(F, 1850, KEY, &[123, 126, 124, 125])];
/// G1 to G6 on the left.
pub(crate) const COLUMN: &[Run] = &[
    (F, -125, KEY, &[131]),
    (DIGITS, -125, KEY, &[132]),
    (Q, -125, KEY, &[133]),
    (A, -125, KEY, &[134]),
    (Z, -125, KEY, &[135]),
    (SPACE, -125, KEY, &[136]),
];

const LEFT_MODIFIERS: Run = (SPACE, 0, 125, &[105, 108, 107]);
pub(crate) const BOTTOM: &[Run] = &[LEFT_MODIFIERS, (SPACE, 1000, 125, &[111, 122, 101, 109])];
/// With a second Windows key instead of Fn.
pub(crate) const BOTTOM_OF_K95: &[Run] = &[LEFT_MODIFIERS, (SPACE, 1000, 125, &[111, 112, 101, 109])];
pub(crate) const BOTTOM_OF_CLIPPER: &[Run] = &[LEFT_MODIFIERS, (SPACE, 1000, 125, &[122, 111, 101, 109])];
pub(crate) const BOTTOM_OF_GALLEON: &[Run] = &[LEFT_MODIFIERS, (SPACE, 1000, 125, &[111, 122, 101, 129])];
pub(crate) const BAR: &[Run] = &[(SPACE, 375, 625, &[44])];
/// Three lights under one key.
pub(crate) const LONG_BAR: &[Run] = &[(SPACE, 375, 208, &[0, 44, 1])];
pub(crate) const LONG_BAR_OF_K70: &[Run] = &[(SPACE, 375, 208, &[140, 44, 141])];

/// The right side of keyboards of about 75 %.
pub(crate) const RIGHT_OF_K65_PLUS: &[Run] = &[
    (DIGITS, 1525, KEY, &[74]),
    (Q, 1525, KEY, &[75]),
    (A, 1525, KEY, &[78]),
    (Z, 1425, KEY, &[82]),
    (SPACE, 1000, KEY, &[111, 122, 109]),
    (SPACE, 1325, KEY, &[80, 81, 79]),
    LEFT_MODIFIERS,
];
pub(crate) const RIGHT_OF_MAKR: &[Run] = &[
    (DIGITS, 1525, KEY, &[74]),
    (Q, 1525, KEY, &[75]),
    (A, 1525, KEY, &[78]),
    (Z, 1425, KEY, &[82, 77]),
    (SPACE, 1000, 125, &[111, 122]),
    (SPACE, 1325, KEY, &[80, 81, 79]),
    LEFT_MODIFIERS,
];
/// A keyboard of 65 %: one key wider than the letters.
pub(crate) const RIGHT_OF_K65_PRO: &[Run] = &[
    (DIGITS, 1500, KEY, &[129]),
    (Q, 1500, KEY, &[76]),
    (A, 1500, KEY, &[75]),
    (Z, 1400, KEY, &[82, 78]),
    (SPACE, 1000, 125, &[111, 122]),
    (SPACE, 1300, KEY, &[80, 81, 79]),
    LEFT_MODIFIERS,
];
/// A number pad that begins right beside the letters, with the arrows squeezed in below Enter.
pub(crate) const RIGHT_OF_VANGUARD_96: &[Run] = &[
    (F, 1525, KEY, &[70, 76]),
    (DIGITS, 1525, KEY, &[83, 84, 85, 86]),
    (Q, 1525, KEY, &[95, 96, 97, 87]),
    (A, 1525, KEY, &[92, 93, 94]),
    (Z, 1400, KEY, &[82]),
    (Z, 1525, KEY, &[89, 90, 91, 88]),
    (SPACE, 1000, KEY, &[111, 122, 136, 80, 81, 79]),
    (SPACE, 1625, KEY, &[98, 99]),
    LEFT_MODIFIERS,
    (F, -125, KEY, &[130]),
    (DIGITS, -125, KEY, &[131]),
    (Q, -125, KEY, &[132]),
    (A, -125, KEY, &[133]),
    (Z, -125, KEY, &[134]),
    (SPACE, -125, KEY, &[135]),
];
pub(crate) const RIGHT_OF_VANGUARD_99: &[Run] = &[
    (F, 1525, KEY, &[130, 138, 76]),
    (DIGITS, 1525, KEY, &[74]),
    (Q, 1525, KEY, &[75]),
    (A, 1525, KEY, &[78]),
    (Z, 1400, KEY, &[82]),
    (Z, 1525, KEY, &[77]),
    (DIGITS, 1650, KEY, &[83, 84, 85, 86]),
    (Q, 1650, KEY, &[95, 96, 97, 87]),
    (A, 1650, KEY, &[92, 93, 94]),
    (Z, 1650, KEY, &[89, 90, 91, 88]),
    (SPACE, 1000, KEY, &[111, 122, 137, 80, 81, 79]),
    (SPACE, 1650, 200, &[98]),
    (SPACE, 1850, KEY, &[99]),
    LEFT_MODIFIERS,
];

/// Keys above the function keys.
pub(crate) const TOP_OF_K70: &[Run] = &[(TOP, 0, KEY, &[128, 113, 114]), (TOP, 1850, KEY, &[102])];
pub(crate) const TOP_OF_K70_TKL: &[Run] = &[(TOP, 0, KEY, &[123, 126, 124, 125]), (TOP, 1225, KEY, &[128, 113, 114, 102])];
pub(crate) const TOP_OF_K100: &[Run] = &[(TOP, 0, KEY, &[128, 137, 114]), (TOP, 1850, KEY, &[102])];
pub(crate) const TOP_OF_K100_AIR: &[Run] =
    &[(TOP, 0, KEY, &[128, 113, 114]), (TOP, 1525, KEY, &[126, 124, 125]), (TOP, 1850, KEY, &[102]), (F, 1850, KEY, &[131, 132, 133, 134])];
pub(crate) const PLAY_OF_K70_CORE: &[Run] = &[(F, 1525, KEY, &[124])];
/// The lights 1 and 2 of its lock and play keys, whose numbers are 0 and 124.
pub(crate) const TOP_OF_K70_CORE_WIRELESS: &[Run] = &[(F, 1525, KEY, &[1, 2])];
/// Its light 130, for the game mode, is left out: a keyboard that was told about it hung.
pub(crate) const PLAY_OF_K70_PRO: &[Run] = &[(F, 1625, KEY, &[124])];

/// Every light and its place, from the top left corner of all of them, row by row.
pub(crate) fn places(blocks: &[&[Run]], layout: Layout) -> Vec<(u8, Place)> {
    let mut spots: Vec<(u8, i16, i16, u16, u16)> = Vec::new();
    for &(y, x, width, keys) in blocks.iter().copied().flatten() {
        for (n, &key) in keys.iter().enumerate() {
            // The plus and Enter keys of a number pad go down to the next row.
            let height = if matches!(key, 87 | 88) { 2 * KEY } else { KEY };
            spots.push((key, x.saturating_add_unsigned(width.saturating_mul(n as u16)), y, width, height));
        }
    }
    if layout == Layout::Iso {
        to_iso(&mut spots);
    }
    spots.sort_by_key(|&(_, x, y, ..)| (y, x));
    let left = spots.iter().map(|spot| spot.1).min().unwrap_or_default();
    let top = spots.iter().map(|spot| spot.2).min().unwrap_or_default();
    let place = |(key, x, y, width, height)| {
        let from = |value: i16, start: i16| u16::try_from(i32::from(value) - i32::from(start)).unwrap_or_default();
        (key, Place { x: from(x, left), y: from(y, top), width, height })
    };
    spots.into_iter().map(place).collect()
}

fn to_iso(spots: &mut Vec<(u8, i16, i16, u16, u16)>) {
    let row_above = spots.iter().find(|spot| spot.0 == BACKSLASH).map(|spot| spot.2);
    spots.retain(|spot| spot.0 != BACKSLASH);
    let mut more = Vec::new();
    for (key, x, y, width, height) in spots.iter_mut() {
        if *key == ENTER {
            more.push((ISO_KEYS[0], *x, *y, KEY, KEY));
            *x += 100;
            *y = row_above.unwrap_or(*y);
            (*width, *height) = (125, 2 * KEY);
        } else if *key == LEFT_SHIFT {
            *width = 125;
            more.push((ISO_KEYS[1], *x + 125, *y, KEY, KEY));
        }
    }
    spots.extend(more);
}
