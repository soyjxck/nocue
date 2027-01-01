// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub database/nexus/nexus.json, media-control button offsets and widths
// and src/devices/nexus/nexus.go, SaveDeviceScreen, tileEdges and touchX (GPL-3.0-or-later).
use super::design::{CODE, Design, SLOTS, Style};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};
use std::sync::Arc;

// Preserve the original six slots at the midpoints of neighbouring buttons.
pub(super) const EDGES: [usize; 6] = [109, 214, 319, 424, 529, 640];
const DISPLAY: &str = "nexus.display";
const TOUCH: &str = "nexus.touch";
pub(super) const BRIGHTNESS: &str = "nexus.brightness";
const COUNT: &str = "nexus.count";
const HISTORY: &str = "nexus.history";
const LABEL: OptionKind = OptionKind::Text { max: 32 };
const ACCENTS: [Rgb; 6] = [
    Rgb::new(75, 226, 206),
    Rgb::new(191, 160, 255),
    Rgb::new(101, 191, 255),
    Rgb::new(91, 221, 187),
    Rgb::new(255, 192, 102),
    Rgb::new(172, 193, 222),
];
const LAYOUT: &str = "nexus.layout";
const TILES: [&str; 6] = ["nexus.tile1", "nexus.tile2", "nexus.tile3", "nexus.tile4", "nexus.tile5", "nexus.tile6"];
const PAGES: &[(&str, &str)] =
    &[("system", "System"), ("cooling", "Cooling"), ("performance", "Performance"), ("media", "Media controls"), ("custom", "Custom")];

const SYSTEM: [&str; 6] = ["cpu", "gpu", "coolant", "pump", "memory", "time"];
const COOLING: [&str; 6] = ["coolant", "pump", "probe", "fan1", "fan2", "fan3"];
const PERFORMANCE: [&str; 6] = ["cpu", "cpu.power", "cpu.clock", "gpu", "gpu.power", "gpu.clock"];
const MEDIA: [&str; 6] = ["VOL -", "VOL +", "PLAY", "STOP", "PREVIOUS", "NEXT"];

pub(super) const WIDGETS: &[(&str, &str)] = &[
    ("cpu", "CPU temperature and load"),
    ("gpu", "GPU temperature and load"),
    ("cpu.temp", "CPU temperature"),
    ("gpu.temp", "GPU temperature"),
    ("cpu.load", "CPU load"),
    ("gpu.load", "GPU load"),
    ("cpu.gpu.power", "CPU and GPU power combined"),
    ("hottest", "Hotter of CPU and GPU"),
    ("coolant", "Coolant"),
    ("coolant.delta", "Coolant minus probe temperature"),
    ("pump", "Pump speed"),
    ("memory", "Memory usage"),
    ("time", "Local time"),
    ("time12", "12-hour clock"),
    ("date", "Date"),
    ("probe", "Temperature probe"),
    ("cpu.power", "CPU power"),
    ("cpu.clock", "CPU clock"),
    ("gpu.power", "GPU power"),
    ("gpu.clock", "GPU clock"),
    ("gpu.hotspot", "GPU hotspot"),
    ("gpu.memory", "GPU memory temperature"),
    ("gpu.fan", "GPU fan"),
    ("fan1", "Fan 1"),
    ("fan2", "Fan 2"),
    ("fan3", "Fan 3"),
    ("fan4", "Fan 4"),
    ("fan5", "Fan 5"),
    ("fan6", "Fan 6"),
    ("fan7", "Fan 7"),
    ("fan8", "Fan 8"),
    ("fan9", "Fan 9"),
    ("fan10", "Fan 10"),
    ("fan11", "Fan 11"),
    ("fan12", "Fan 12"),
    ("fan.min", "Slowest fan"),
    ("fan.max", "Fastest fan"),
    ("memory1", "Memory temperature 1"),
    ("memory2", "Memory temperature 2"),
    ("memory3", "Memory temperature 3"),
    ("memory4", "Memory temperature 4"),
    ("battery", "Lowest connected battery"),
    ("button", "Button with custom label"),
    ("blank", "Blank"),
];
const LABELS: &[&str] = &[
    "MUTE", "PLAY", "PAUSE", "PREVIOUS", "NEXT", "STOP", "VOL -", "VOL +", "MUSIC", "MIC", "CHAT", "RECORD", "STREAM", "SCENE", "PROFILE",
    "GAME", "DESKTOP", "LIGHTS", "QUIET", "BOOST", "MACRO 1", "MACRO 2", "MACRO 3", "MACRO 4", "MACRO 5", "MACRO 6",
];

fn choices(items: &[(&str, &str)]) -> Vec<Choice> {
    items.iter().map(|&(id, name)| Choice { id: id.into(), name: name.into() }).collect()
}

#[derive(Clone)]
pub(super) struct Page {
    pub enabled: bool,
    pub touch: bool,
    pub selected: &'static str,
    pub brightness: u8,
    pub history: bool,
    custom: [&'static str; 6],
    count: usize,
    widths: [usize; 6],
    labels: [String; 6],
    colors: [Rgb; 6],
    designs: [Option<Arc<Design>>; 6],
}

impl Default for Page {
    fn default() -> Self {
        Self {
            enabled: false,
            touch: false,
            selected: "system",
            brightness: 100,
            history: false,
            custom: SYSTEM,
            count: 6,
            widths: [1; 6],
            labels: Default::default(),
            colors: ACCENTS,
            designs: Default::default(),
        }
    }
}

pub(super) struct Cell<'a> {
    pub kind: &'a str,
    pub label: &'a str,
    pub accent: Rgb,
    pub right: usize,
    pub style: Style,
}

impl Page {
    pub fn is_saved(&self) -> bool {
        SLOTS.contains(&self.selected)
    }

    pub fn design(&self) -> Option<&Design> {
        let slot = SLOTS.iter().position(|&id| id == self.selected)?;
        self.designs.get(slot)?.as_deref()
    }

    // Drawing and tap handling must use exactly the same visible tiles and edges.
    pub fn cells(&self) -> impl Iterator<Item = Cell<'_>> {
        let custom = self.selected == "custom";
        let count = if self.is_saved() {
            0
        } else if custom {
            self.count
        } else {
            6
        };
        let total: usize = self.widths.iter().take(count).sum();
        let weighted = custom && (count != 6 || self.widths != [self.widths[0]; 6]);
        let mut used = 0;
        let regular = self.tiles().into_iter().zip(EDGES).take(count).enumerate().map(move |(i, (kind, edge))| {
            // At most six weights of 1..=3. Even a 1 beside five 3s has 40 pixels.
            used += self.widths[i];
            Cell {
                kind,
                label: if custom { self.labels[i].trim() } else { "" },
                accent: if custom { self.colors[i] } else { ACCENTS[i] },
                right: if weighted { used * super::dashboard::WIDTH / total } else { edge },
                style: if custom && self.history { Style::Chart } else { Style::Normal },
            }
        });
        regular.chain(self.design().into_iter().flat_map(|d| &d.tiles).map(|part| Cell {
            kind: &part.kind,
            label: &part.label,
            accent: part.accent,
            right: part.right,
            style: part.style,
        }))
    }

    fn tiles(&self) -> [&'static str; 6] {
        match self.selected {
            "cooling" => COOLING,
            "performance" => PERFORMANCE,
            "media" => MEDIA,
            "custom" => self.custom,
            _ => SYSTEM,
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    pub page: Page,
    pub history: super::dashboard::History,
    start: Option<&'static str>,
    pub revision: u64,
    pub ready: bool,
}

impl View {
    pub fn new(options: &Options) -> Self {
        let mut view = Self::default();
        for (id, value) in options {
            let _ = view.set(id, value);
        }
        view
    }
    pub fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.ready = false;
        self.history = Default::default();
    }
    pub fn armed(&self) -> bool {
        self.ready && self.page.touch && self.page.enabled && self.page.brightness > 0
    }

    pub fn swipe(&mut self, forward: bool) {
        let pages = || PAGES.iter().map(|p| p.0).chain(SLOTS);
        let current = pages().position(|id| id == self.page.selected).unwrap_or(0);
        let mut candidates = pages().cycle().skip(current + 1).take(PAGES.len() + SLOTS.len() - 1).filter(|id| self.available(id));
        let next = if forward { candidates.next() } else { candidates.last() };
        if let Some(id) = next {
            self.page.selected = id;
            self.invalidate();
        }
    }

    fn available(&self, id: &str) -> bool {
        SLOTS.iter().position(|&s| s == id).is_none_or(|slot| self.page.designs[slot].is_some())
    }

    pub fn navigate(&mut self, kind: &str) {
        match kind {
            "next" => self.swipe(true),
            "prev" => self.swipe(false),
            _ => {
                if let Some(&id) = SLOTS.iter().find(|&&id| id == kind && self.available(id)) {
                    self.page.selected = id;
                    self.invalidate();
                }
            }
        }
    }

    pub fn set(&mut self, id: &str, value: &OptionValue) -> DeviceResult<()> {
        let invalid = || DeviceError::not_allowed("Choose a valid NEXUS dashboard setting.");
        let slot = |prefix| match id.strip_prefix(prefix).map(str::as_bytes) {
            Some([n @ b'1'..=b'6']) => Some(usize::from(*n - b'1')),
            _ => None,
        };
        match (id, value) {
            (DISPLAY, OptionValue::Switch(on)) => self.page.enabled = *on,
            (TOUCH, OptionValue::Switch(on)) => self.page.touch = *on,
            (BRIGHTNESS, OptionValue::Number(n @ 0..=100)) => self.page.brightness = *n as u8,
            (COUNT, OptionValue::Number(n @ 1..=6)) => self.page.count = *n as usize,
            (HISTORY, OptionValue::Switch(on)) => self.page.history = *on,
            (_, OptionValue::Number(n @ 1..=3)) => self.page.widths[slot("nexus.width").ok_or_else(invalid)?] = *n as usize,
            (_, OptionValue::Color(color)) => self.page.colors[slot("nexus.color").ok_or_else(invalid)?] = *color,
            (_, OptionValue::Choice(text)) if id.starts_with("nexus.label") && LABEL.fits(value) => {
                self.page.labels[slot("nexus.label").ok_or_else(invalid)?].clone_from(text);
            }
            (_, OptionValue::Choice(code)) if id.starts_with("nexus.page") => {
                let index = slot("nexus.page").ok_or_else(invalid)?;
                self.page.designs[index] = if code.is_empty() {
                    None
                } else {
                    let design =
                        Design::parse(code).ok_or_else(|| DeviceError::not_allowed("Paste a complete page code from the NEXUS editor."))?;
                    Some(Arc::new(design))
                };
            }
            (LAYOUT, OptionValue::Choice(name)) => {
                let page = PAGES.iter().map(|p| p.0).chain(SLOTS).find(|&id| id == name).ok_or_else(invalid)?;
                self.start = Some(page);
                self.page.selected = page;
            }
            (_, OptionValue::Choice(name)) => {
                let index = TILES.iter().position(|&key| key == id).ok_or_else(invalid)?;
                let widget = WIDGETS.iter().map(|v| v.0).chain(LABELS.iter().copied()).find(|&key| key == name).ok_or_else(invalid)?;
                self.page.custom[index] = widget;
            }
            _ => return Err(invalid()),
        }
        self.invalidate();
        Ok(())
    }

    pub fn options(&self) -> Vec<DeviceOption> {
        use OptionValue::{Choice as Pick, Color, Number, Switch};
        let option = |id: &str, name: &str, group: &str, kind, value, usual| DeviceOption {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            kind,
            value,
            usual,
            is_kept: false,
            reopens: false,
        };
        let mut pages = choices(PAGES);
        for (i, (id, design)) in SLOTS.iter().zip(&self.page.designs).enumerate() {
            let name = design.as_ref().map_or("Empty", |d| d.name.as_str());
            pages.push(Choice { id: (*id).into(), name: format!("Page {} · {name}", i + 1) });
        }
        let mut options = vec![
            option(DISPLAY, "Show dashboard", super::NAME, OptionKind::Switch, Switch(self.page.enabled), Switch(false)),
            option(TOUCH, "Allow taps, swipes and media controls", super::NAME, OptionKind::Switch, Switch(self.page.touch), Switch(false)),
            option(
                LAYOUT,
                "Starting page",
                super::NAME,
                OptionKind::Choice(pages),
                Pick(self.start.unwrap_or("system").into()),
                Pick("system".into()),
            ),
        ];
        let number = |min, max, unit: &str| OptionKind::Number { min, max, step: 1, unit: unit.into() };
        options.push(option(
            BRIGHTNESS,
            "Dashboard brightness",
            super::NAME,
            number(0, 100, "%"),
            Number(self.page.brightness.into()),
            Number(100),
        ));
        for (i, design) in self.page.designs.iter().enumerate() {
            let n = i + 1;
            options.push(option(
                &format!("nexus.page{n}"),
                &format!("Page {n} code"),
                "NEXUS pages · Paste a code from the display editor",
                CODE,
                Pick(design.as_ref().map(|d| d.code.clone()).unwrap_or_default()),
                Pick(String::new()),
            ));
        }
        let group = "NEXUS custom page";
        options.push(option(COUNT, "Visible tiles", group, number(1, 6, ""), Number(self.page.count as i32), Number(6)));
        options.push(option(HISTORY, "Show sensor history", group, OptionKind::Switch, Switch(self.page.history), Switch(false)));
        let mut items = choices(WIDGETS);
        items.extend(LABELS.iter().map(|&label| Choice { id: label.into(), name: format!("Button · {label}") }));
        for (index, id) in TILES.iter().enumerate() {
            let n = index + 1;
            let group = format!("NEXUS custom tile {n}");
            options.push(option(
                id,
                &format!("Tile {n}"),
                &group,
                OptionKind::Choice(items.clone()),
                Pick(self.page.custom[index].into()),
                Pick(SYSTEM[index].into()),
            ));
            options.push(option(
                &format!("nexus.label{n}"),
                &format!("Tile {n} label"),
                &group,
                LABEL,
                Pick(self.page.labels[index].clone()),
                Pick(String::new()),
            ));
            options.push(option(
                &format!("nexus.width{n}"),
                &format!("Tile {n} relative width"),
                &group,
                number(1, 3, ""),
                Number(self.page.widths[index] as i32),
                Number(1),
            ));
            options.push(option(
                &format!("nexus.color{n}"),
                &format!("Tile {n} accent colour"),
                &group,
                OptionKind::Color,
                Color(self.page.colors[index]),
                Color(ACCENTS[index]),
            ));
        }
        options
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_custom_width_combination_uses_the_whole_strip_with_room_for_the_value() {
        let mut page = Page { selected: "custom", ..Default::default() };
        for count in 1..=6 {
            page.count = count;
            for mut combination in 0..3_usize.pow(count as u32) {
                for weight in page.widths.iter_mut().take(count) {
                    *weight = combination % 3 + 1;
                    combination /= 3;
                }
                assert_eq!(page.cells().count(), count);
                let mut left = 0;
                for cell in page.cells() {
                    assert!(cell.right >= left + 40);
                    left = cell.right;
                }
                assert_eq!(left, 640);
            }
        }
    }
}
