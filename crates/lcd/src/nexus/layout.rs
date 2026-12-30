// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub database/nexus/nexus.json, media-control button offsets and widths
// and src/devices/nexus/nexus.go, touchX (GPL-3.0-or-later).
use nocue_core::{
    device::{DeviceError, DeviceResult},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};

// Midpoints between neighbouring buttons, in screen pixels. All pages share these six positions.
pub(super) const EDGES: [usize; 6] = [109, 214, 319, 424, 529, 640];
const DISPLAY: &str = "nexus.display";
const TOUCH: &str = "nexus.touch";
const LAYOUT: &str = "nexus.layout";
const TILES: [&str; 6] = ["nexus.tile1", "nexus.tile2", "nexus.tile3", "nexus.tile4", "nexus.tile5", "nexus.tile6"];
const PAGES: &[(&str, &str)] =
    &[("system", "System"), ("cooling", "Cooling"), ("performance", "Performance"), ("media", "Media controls"), ("custom", "Custom")];

const SYSTEM: [&str; 6] = ["cpu", "gpu", "coolant", "pump", "memory", "time"];
const COOLING: [&str; 6] = ["coolant", "pump", "probe", "fan1", "fan2", "fan3"];
const PERFORMANCE: [&str; 6] = ["cpu", "cpu.power", "cpu.clock", "gpu", "gpu.power", "gpu.clock"];
const MEDIA: [&str; 6] = ["VOL -", "VOL +", "PLAY", "STOP", "PREVIOUS", "NEXT"];

const WIDGETS: &[(&str, &str)] = &[
    ("cpu", "CPU temperature and load"),
    ("gpu", "GPU temperature and load"),
    ("coolant", "Coolant"),
    ("pump", "Pump speed"),
    ("memory", "Memory usage"),
    ("time", "Local time"),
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
    ("battery", "Lowest connected battery"),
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
    pub custom: [&'static str; 6],
}

impl Default for Page {
    fn default() -> Self {
        Self { enabled: false, touch: false, selected: "system", custom: SYSTEM }
    }
}

impl Page {
    pub fn tiles(&self) -> [&'static str; 6] {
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
    }
    pub fn armed(&self) -> bool {
        self.ready && self.page.touch && self.page.enabled
    }

    pub fn swipe(&mut self, forward: bool) {
        let index = PAGES.iter().position(|p| p.0 == self.page.selected).unwrap_or(0);
        let step = if forward { 1 } else { PAGES.len() - 1 };
        self.page.selected = PAGES[(index + step) % PAGES.len()].0;
        self.invalidate();
    }

    pub fn set(&mut self, id: &str, value: &OptionValue) -> DeviceResult<()> {
        let invalid = || DeviceError::not_allowed("Choose a listed NEXUS page, tile or switch.");
        match (id, value) {
            (DISPLAY, OptionValue::Switch(on)) => self.page.enabled = *on,
            (TOUCH, OptionValue::Switch(on)) => self.page.touch = *on,
            (LAYOUT, OptionValue::Choice(name)) => {
                let page = PAGES.iter().find(|(key, _)| key == name).ok_or_else(invalid)?.0;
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
        use OptionValue::{Choice as Pick, Switch};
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
        let mut options = vec![
            option(DISPLAY, "Show dashboard", super::NAME, OptionKind::Switch, Switch(self.page.enabled), Switch(false)),
            option(TOUCH, "Allow taps, swipes and media controls", super::NAME, OptionKind::Switch, Switch(self.page.touch), Switch(false)),
            option(
                LAYOUT,
                "Starting page",
                super::NAME,
                OptionKind::Choice(choices(PAGES)),
                Pick(self.start.unwrap_or("system").into()),
                Pick("system".into()),
            ),
        ];
        let mut items = choices(WIDGETS);
        items.extend(LABELS.iter().map(|&label| Choice { id: label.into(), name: format!("Button · {label}") }));
        for (index, id) in TILES.iter().enumerate() {
            options.push(option(
                id,
                &format!("Tile {}", index + 1),
                "NEXUS custom page",
                OptionKind::Choice(items.clone()),
                Pick(self.page.custom[index].into()),
                Pick(SYSTEM[index].into()),
            ));
        }
        options
    }
}
