// SPDX-License-Identifier: GPL-3.0-or-later
//! One complete page per text option, so edits cannot briefly mix old and new tiles.
//! The editor in integrations/displays/profiles.js produces these codes. Neither file
//! paths nor actions from the source profile ever reach the driver.
use super::{dashboard::WIDTH, layout::WIDGETS};
use nocue_core::{color::Rgb, option::OptionKind};

// Keep each code within the engine's 200-character choice limit, without raw slashes.
pub(super) const CODE: OptionKind = OptionKind::Text { max: 200 };
pub(super) const SLOTS: [&str; 6] = ["page1", "page2", "page3", "page4", "page5", "page6"];

pub(super) struct Design {
    pub code: String,
    pub name: String,
    pub background: Rgb,
    pub tiles: Vec<Part>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Style {
    Normal,
    Chart,
    Large,
}

pub(super) struct Part {
    pub kind: String,
    pub label: String,
    pub accent: Rgb,
    pub style: Style,
    pub right: usize,
}

fn decode(field: &str, max: usize) -> Option<String> {
    let mut chars = field.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        out.push(match ch {
            '~' => match chars.next()? {
                '0' => '~',
                '1' => '|',
                '2' => '/',
                '3' => ',',
                _ => return None,
            },
            _ => ch,
        });
    }
    (out.len() <= max).then_some(out)
}

fn known(kind: &str) -> bool {
    match kind.split_once('@') {
        Some((unit, id)) => matches!(unit, "temp" | "rpm" | "percent" | "watts" | "volts" | "amps") && !id.is_empty() && id.trim() == id,
        None => {
            matches!(kind, "text" | "next" | "prev") || SLOTS.contains(&kind) || WIDGETS.iter().any(|&(id, _)| id == kind && id != "button")
        }
    }
}

impl Design {
    /// N1|name|#background|weight and style,#accent,widget,label|...|
    pub fn parse(code: &str) -> Option<Self> {
        if code.len() > 200 || code.contains('/') || !code.bytes().all(|b| (32..=126).contains(&b)) {
            return None;
        }
        let mut fields = code.strip_prefix("N1|")?.strip_suffix('|')?.split('|');
        let name = decode(fields.next()?, 48)?;
        if name.trim().is_empty() {
            return None;
        }
        let background = fields.next()?.parse().ok()?;
        let mut tiles = Vec::new();
        let mut used = 0;
        for field in fields {
            if tiles.len() == 6 {
                return None;
            }
            let mut parts = field.splitn(4, ',');
            let [weight @ b'1'..=b'3', style] = parts.next()?.as_bytes() else { return None };
            let style = match style {
                b'n' => Style::Normal,
                b'g' => Style::Chart,
                b'l' => Style::Large,
                _ => return None,
            };
            let accent = parts.next()?.parse().ok()?;
            let kind = decode(parts.next()?, 160)?;
            let label = decode(parts.next()?, 32)?;
            if !known(&kind) {
                return None;
            }
            used += usize::from(weight - b'0');
            tiles.push(Part { kind, label, accent, style, right: used });
        }
        if tiles.is_empty() {
            return None;
        }
        // The narrowest tile is 40 pixels (one unit beside five threes).
        for tile in &mut tiles {
            tile.right = tile.right * WIDTH / used;
        }
        Some(Self { code: code.into(), name, background, tiles })
    }
}
