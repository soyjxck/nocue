// SPDX-License-Identifier: GPL-3.0-or-later
// Registers and their values from OpenLinkHub, src/devices/{m75WU,nightswordv2WU,k100airWU,k70core,k60rgbpro,k70max}/*.go (setSleepTimer,
// setLiftHeight, setAngleSnapping, setButtonOptimization, setLeftHandMode, setMotionSync, setRippleControl, setSurfaceSelection,
// setBrightnessLevel, setAutoBrightness, setupPerformance, setupFlashTap), by Nikola Jurkovic, GPL-3.0-or-later:
// https://github.com/jurkovic-nikola/OpenLinkHub. The recordings of iCUE in the docs of https://github.com/kodiakdirus/OpenLinkHub agree.
// Wireless keyboard brightness and sleep from the same project's src/devices/
// {k57rgbW,k65plusW,k70coretklW,k70pmW,k100airW,makr75W,vanguard96W,vanguard99airW}/*.go, setBrightnessLevel, setSleepTimer,
// setupPerformance, setAutoBrightness and setupFlashTap. SCIMITAR power and brightness and K100 AIR sleep from the iCUE protocol notes
// in kodiakdirus/OpenLinkHub docs/icue-protocol-findings.md (GPL-3.0-or-later).
// Numeric X and Y property IDs checked against ckb-next src/daemon/bragi_proto.h (GPL-2.0). No code copied.
// FlashTap selections from OpenLinkHub src/devices/{k70max,k70protkl,clipperpromini60,galleon100sd,vanguard96,vanguard96pro,
// vanguard96W,vanguard96WU,vanguard99airW,vanguard99airWU}/*.go ProcessGetKeyboardKeys, noFlashTapSet, setupFlashTap
// and database/keyboard/*.json (Nikola Jurkovic, GPL-3.0-or-later).
// Sniper lighting from OpenLinkHub src/devices/{m65rgbultra,m65rgbultraWU,m65rgbultraW}/*.go getSniperColor (GPL-3.0-or-later).
//! What the user can set, and where the device keeps it.
//!
//! A device is asked for every setting before it is offered. One that it does not know is left out, so a wrong entry in a table does no harm.
use nocue_bragi::{Property, Wire};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, Fault},
    limit::Limit,
    option::{Choice, DeviceOption, OptionKind, OptionValue},
};

use crate::model::{Level, Model, Mouse, Setting, StepLight};

mod actuation;
mod tilt;
pub(crate) use tilt::tilt_byte;

/// The number in the device, the id and the name.
type Code = (u8, &'static str, &'static str);

const RATES: &[Code] = &[
    (1, "125", "125 Hz"),
    (2, "250", "250 Hz"),
    (3, "500", "500 Hz"),
    (4, "1000", "1000 Hz"),
    (5, "2000", "2000 Hz"),
    (6, "4000", "4000 Hz"),
    (7, "8000", "8000 Hz"),
];
const HEIGHTS: &[Code] =
    &[(7, "verylow", "Very low"), (2, "low", "Low"), (3, "medium", "Medium"), (4, "high", "High"), (6, "calibrated", "As calibrated")];
/// The mats of the same maker.
const SURFACES: &[Code] =
    &[(0, "any", "Any"), (1, "glass", "MM Glass"), (2, "pro", "MM Pro"), (3, "mm", "MM"), (4, "mm350", "MM350 PRO"), (5, "mm200", "MM200")];
const TIMES: [u32; 6] = [1, 5, 10, 15, 30, 60];
const MINUTE: u32 = 60_000;
pub(crate) const NEVER: &str = "never";
/// What counts if two keys that contradict each other are down.
const TAPS: &[Code] = &[(0, "neither", "Neither of them"), (1, "last", "The last one"), (2, "first", "The first one")];
const BOTH_COUNT: &str = "both";

pub(crate) const RATE: &str = "polling.rate";
pub(crate) const SLEEP: &str = "sleep.time";
pub(crate) const BRIGHTNESS: &str = "brightness";
pub(crate) const LOCKED: &str = "lock.on";
pub(crate) const WIRELESS_LOCK_COLOR: &str = "wireless.lock.color";
pub(crate) const DPI_STEP: &str = "dpi.step";
pub(crate) const SEPARATE: &str = "dpi.separate";
pub(crate) const DPI_LIGHT: &str = "dpi.light";
pub(crate) const DPI_COUNT: &str = "dpi.count";
pub(crate) const DPI_COLOR: &str = "dpi.color";
pub(crate) const SNIPER: &str = "dpi.sniper";
pub(crate) const SNIPER_LIGHT: &str = "dpi.sniper.color";
/// The value of `DPI_STEP` for the sensitivity that the mouse had when noCUE came.
pub(crate) const OWN: &str = "own";
/// Sensors with coarse steps round anything finer, and then a value would never read back as it was written.
const DPI_GRAIN: u16 = 100;
/// From slow to fast, as most of the mice in the reference have it.
const COLORS: [Rgb; 5] = [Rgb::new(255, 0, 0), Rgb::new(255, 255, 255), Rgb::new(0, 255, 0), Rgb::new(255, 0, 255), Rgb::new(0, 255, 255)];
pub(crate) const SNIPER_COLOR: Rgb = Rgb::new(255, 255, 0);
const USUAL_SNIPER: u16 = 200;

/// A dedicated indicator and the key itself can both light up while locked.
pub(crate) fn lock_light(light: u8) -> (&'static str, &'static str) {
    if light < 4 { ("lock.indicator.color", "Indicator colour when locked") } else { ("lock.button.color", "Key colour when locked") }
}

/// Where the device keeps a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Register {
    Code(u8, &'static [Code]),
    Switch(u16),
    /// One of several switches in one byte.
    Bit(u8, u8),
    Thousandths,
    MouseBrightness,
    /// Up to this level.
    Steps(u8),
    SleepTime,
    /// Only the K100 AIR has a confirmed way to turn sleep off over the radio.
    KeyboardSleep {
        allow_off: bool,
    },
    AutoBrightness,
    FlashTap,
    FlashKey(u16, FlashKeys),
    Tilt(u16),
}

#[derive(Clone)]
pub(crate) struct Item {
    pub option: DeviceOption,
    /// `None` for what only noCUE remembers.
    pub register: Option<Register>,
}

pub(crate) struct Settings {
    items: Vec<Item>,
}

impl Settings {
    /// For a device that nobody sets anything on.
    pub fn nothing() -> Self {
        Self { items: Vec::new() }
    }

    /// Only for a live key session with a confirmed passing status file.
    pub fn lock_color(&mut self, rgb: Option<[u8; 3]>) {
        self.items.retain(|item| item.option.id != WIRELESS_LOCK_COLOR);
        if let Some([r, g, b]) = rgb {
            let value = OptionValue::Color(Rgb::new(r, g, b));
            let option = DeviceOption {
                id: WIRELESS_LOCK_COLOR.into(),
                name: "Lock light during key control".into(),
                group: "Lights".into(),
                kind: OptionKind::Color,
                usual: value.clone(),
                value,
                is_kept: false,
                reopens: false,
            };
            self.items.push(Item { option, register: None });
        }
    }

    /// These models expose individual settings over the radio. Their stored lighting profiles stay on the keyboard.
    pub fn wireless_keyboard(model: &Model, wire: &Wire, limit: &Limit) -> DeviceResult<Self> {
        let minimum = match model.products.first() {
            Some(0x2B10) => 5, // K65 PLUS starts at five minutes.
            Some(0x1B6E | 0x2B02 | 0x1BB6 | 0x1BAB | 0x2B04 | 0x2B0F | 0x2B21) => 1,
            _ => return Ok(Self::nothing()),
        };
        // Keep independent answers. Give each group a share of the poll so that
        // even a persistently silent register cannot hide every later setting.
        fn optional<T: Default>(result: DeviceResult<T>) -> DeviceResult<T> {
            result.or_else(|e| if e.fault == Fault::Timeout { Ok(T::default()) } else { Err(e) })
        }
        let group = || limit.at_most(crate::unit::OWN_TIME / 4);
        let mut items = Vec::new();
        if let Some(level) = model.level() {
            items.extend(optional(offered(&Setting::Brightness(level), wire, &group()))?);
        }
        let allow_off = model.products.contains(&0x1BAB);
        let sleep = Register::KeyboardSleep { allow_off };
        if let Some(value) = optional(read(sleep, wire, &group()))? {
            let mut choices: Vec<_> = TIMES
                .into_iter()
                .filter(|minutes| *minutes >= minimum)
                .map(|minutes| choice(&minutes.to_string(), &after(minutes)))
                .collect();
            if allow_off {
                choices.push(choice(NEVER, "Never"));
            }
            let kind = OptionKind::Choice(choices);
            if kind.fits(&value) {
                let option = DeviceOption {
                    id: SLEEP.into(),
                    name: "Goes to sleep".into(),
                    group: "Power".into(),
                    kind,
                    usual: value.clone(),
                    value,
                    is_kept: true,
                    reopens: false,
                };
                items.push(Item { option, register: Some(sleep) });
            }
        }
        // The K70 CORE TKL also needs an undocumented second performance register. Leave that pair together.
        if !model.products.contains(&0x2B02)
            && let Some([mask @ 0..=15]) = optional(ask::<1>(wire, 0x4A, &group()))?
        {
            for mut item in items_of(&Setting::WindowsLock) {
                let Some(Register::Bit(0x4A, bit)) = item.register else { continue };
                item.option.value = OptionValue::Switch(mask & bit != 0);
                item.option.usual = item.option.value.clone();
                items.push(item);
            }
        }
        if model.products.contains(&0x1BAB) && matches!(optional(ask::<1>(wire, 0xC5, &group()))?, Some([0 | 1])) {
            items.extend(optional(offered(&Setting::AutoBrightness, wire, &group()))?);
        }
        if model.products.iter().any(|pid| matches!(pid, 0x2B0F | 0x2B21)) {
            let keys = optional(flash_keys(model, wire, &group()))?;
            if !keys.is_empty() {
                let tap = optional(offered(&Setting::FlashTap, wire, &group()))?;
                if !tap.is_empty() {
                    items.extend(tap);
                    items.extend(keys);
                }
            }
        }
        // Its cable settings can have the same device ID. Never apply them to the radio automatically.
        for item in &mut items {
            item.option.id.insert_str(0, "wireless.");
        }
        Ok(Self { items })
    }

    /// Preserve the original defaults, the live lock indicator and any unanswered groups.
    pub fn refresh_keyboard(&mut self, fresh: Self) -> Vec<Item> {
        for item in &fresh.items {
            if let Some(old) = self.items.iter_mut().find(|old| old.option.id == item.option.id) {
                old.option.value.clone_from(&item.option.value);
            } else {
                self.items.push(item.clone());
            }
        }
        fresh.items
    }

    /// Asks the device for everything that its model has. It answers in its own mode as well, so nothing changes for the user.
    /// `shines`: noCUE shows its lights. Otherwise there is nothing to set about them, nor about what the driver does meanwhile.
    pub fn read(model: &Model, is_by_cable: bool, shines: bool, dpi: &[(u8, u16)], wire: &Wire, limit: &Limit) -> DeviceResult<Self> {
        let mut items = Vec::new();
        if let Some(mouse) = model.mouse().filter(|_| shines) {
            // Keep both axes linked unless the exact model and both successful reads agree on separate registers.
            let separate = mouse.dpi.registers == [0x21, 0x22] && matches!(dpi, [(0x21, _), (0x22, _)]);
            items.extend(steps(mouse, own_steps(mouse, wire, limit)?, separate));
        }
        for setting in model.settings {
            // Behind a receiver, only the receiver could change it. One of them loses its mouse if both do not agree.
            if is_by_cable || !matches!(setting, Setting::PollingRate(_)) {
                items.extend(offered(setting, wire, limit)?);
                if matches!(setting, Setting::FlashTap) && items.iter().any(|item| item.register == Some(Register::FlashTap)) {
                    items.extend(flash_keys(model, wire, limit)?);
                }
            }
        }
        if model.products.contains(&0x1BDB) {
            // Keep the existing software brightness ID separate so a saved effect cannot change the mouse.
            let register = Register::MouseBrightness;
            if let Some(value) = read(register, wire, limit)? {
                let mut option = percent("Brightness on the mouse", value, true);
                option.id = "mouse.brightness".into();
                items.push(Item { option, register: Some(register) });
            }
            for (id, name, address) in [("power.saving", "Power saving", 0x0B), ("motion.saving", "Motion Sense power saving", 0xD7)] {
                let register = Register::Switch(address);
                if let Some(value) = read(register, wire, limit)? {
                    let option = DeviceOption {
                        id: id.into(),
                        name: name.into(),
                        group: "Power".into(),
                        kind: OptionKind::Switch,
                        usual: value.clone(),
                        value,
                        is_kept: true,
                        reopens: false,
                    };
                    items.push(Item { option, register: Some(register) });
                }
            }
        }
        if shines && model.level().is_none() {
            items.push(Item { option: percent("Brightness", OptionValue::Number(100), false), register: None });
        }
        if shines
            && is_by_cable
            && let Some(keyboard) = model.keyboard()
            && items.iter().any(|item| item.option.id == LOCKED)
        {
            for &(light, color) in keyboard.locked {
                let (id, name) = lock_light(light);
                let option = DeviceOption {
                    id: id.into(),
                    name: name.into(),
                    group: "Windows lock key".into(),
                    kind: OptionKind::Color,
                    value: OptionValue::Color(color),
                    usual: OptionValue::Color(color),
                    is_kept: false,
                    reopens: false,
                };
                items.push(Item { option, register: None });
            }
        }
        Ok(Self { items })
    }

    /// For a receiver.
    pub fn read_rate(codes: &'static [u8], wire: &Wire, limit: &Limit) -> DeviceResult<Self> {
        Ok(Self { items: offered(&Setting::PollingRate(codes), wire, limit)? })
    }

    /// What the user can set. Whether the Windows key is locked now is not among it: somebody locks it for a game, not for ever, so noCUE must not
    /// lock it again when it starts the next time.
    pub fn list(&self) -> Vec<DeviceOption> {
        self.items.iter().filter(|item| item.option.id != LOCKED).map(|item| item.option.clone()).collect()
    }

    pub fn find(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|item| item.option.id == id)
    }

    pub fn flash_collision(&self, register: Register, value: &OptionValue) -> bool {
        let Register::FlashKey(address, allowed) = register else { return false };
        self.items.iter().any(|item| item.register == Some(Register::FlashKey(address ^ 1, allowed)) && item.option.value == *value)
    }

    /// After it has been written, or if there is nothing to write.
    pub fn remember(&mut self, id: &str, value: OptionValue) {
        if let Some(item) = self.items.iter_mut().find(|item| item.option.id == id) {
            item.option.value = value;
        }
    }

    // Only a mouse which has reported a completed calibration may offer this height.
    pub fn refresh_lift(&mut self, value: OptionValue) {
        let Some(item) = self.items.iter_mut().find(|item| item.option.id == "lift.height") else { return };
        if value == OptionValue::Choice("calibrated".into())
            && !item.option.kind.fits(&value)
            && let OptionKind::Choice(choices) = &mut item.option.kind
        {
            choices.push(choice("calibrated", "As calibrated"));
        }
        if item.option.kind.fits(&value) {
            item.option.value = value;
        }
    }

    pub fn number(&self, id: &str) -> Option<i32> {
        if let OptionValue::Number(number) = self.find(id)?.option.value { Some(number) } else { None }
    }

    pub fn is_on(&self, id: &str) -> Option<bool> {
        if let OptionValue::Switch(is_on) = self.find(id)?.option.value { Some(is_on) } else { None }
    }

    pub fn choice(&self, id: &str) -> Option<&str> {
        if let OptionValue::Choice(choice) = &self.find(id)?.option.value { Some(choice) } else { None }
    }

    pub fn color(&self, id: &str) -> Option<Rgb> {
        if let OptionValue::Color(color) = self.find(id)?.option.value { Some(color) } else { None }
    }

    /// The sensitivities that the button goes through, the slowest first.
    pub fn dpi_steps(&self) -> Vec<u16> {
        let count = self.number(DPI_COUNT).unwrap_or(1).max(1);
        (1..=count).filter_map(|n| self.number(&format!("dpi.{n}"))).filter_map(|value| u16::try_from(value).ok()).collect()
    }
}

/// Key numbers follow the Corsair keyboard layout. Only list keys that have a familiar name.
fn key_label(n: u8) -> Option<String> {
    let name = match n {
        4..=29 => return Some(char::from(b'A' + (n - 4)).to_string()),
        30..=39 => return Some(((n - 29) % 10).to_string()),
        40 => "Enter",
        41 => "Escape",
        42 => "Backspace",
        43 => "Tab",
        44 => "Space",
        45 => "-",
        46 => "=",
        47 => "[",
        48 => "]",
        49 => "\\",
        50 => "ISO #",
        51 => ";",
        52 => "'",
        53 => "Grave",
        54 => ",",
        55 => ".",
        56 => "/",
        57 => "Caps Lock",
        58..=69 => return Some(format!("F{}", n - 57)),
        70 => "Print Screen",
        71 => "Scroll Lock",
        72 => "Pause",
        73 => "Insert",
        74 => "Home",
        75 => "Page Up",
        76 => "Delete",
        77 => "End",
        78 => "Page Down",
        79 => "Right arrow",
        80 => "Left arrow",
        81 => "Down arrow",
        82 => "Up arrow",
        83 => "Num Lock",
        84 => "Keypad /",
        85 => "Keypad *",
        86 => "Keypad -",
        87 => "Keypad +",
        88 => "Keypad Enter",
        89..=98 => return Some(format!("Keypad {}", (n - 88) % 10)),
        99 => "Keypad .",
        100 => "ISO extra key",
        101 => "Menu",
        105 => "Left Ctrl",
        106 => "Left Shift",
        107 => "Left Alt",
        108 => "Windows",
        109 => "Right Ctrl",
        110 => "Right Shift",
        111 => "Right Alt",
        122 => "Fn",
        _ => return None,
    };
    Some(name.into())
}

/// Only physical keys in this model's map, excluding layout-specific positions, locks, modifiers and special buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FlashKeys(u128);

impl FlashKeys {
    fn contains(self, key: u8) -> bool {
        self.0.checked_shr(key.into()).is_some_and(|bits| bits & 1 == 1)
    }
}

fn flash_keys(model: &Model, wire: &Wire, limit: &Limit) -> DeviceResult<Vec<Item>> {
    let Some(board) = model.keyboard() else { return Ok(Vec::new()) };
    let mut allowed = FlashKeys(0);
    for &(_, _, _, row) in board.keys.iter().copied().flatten() {
        for &key in row {
            if matches!(key, 4..=48 | 51..=56 | 58..=70 | 72..=82 | 84..=99) {
                allowed.0 |= 1 << key;
            }
        }
    }
    let mut items = Vec::new();
    for (address, id, name) in [(0xFE, "flash.key1", "First key"), (0xFF, "flash.key2", "Second key")] {
        let register = Register::FlashKey(address, allowed);
        let Some(value) = read(register, wire, limit)? else { return Ok(Vec::new()) };
        let keys = (4..=99).filter(|&n| allowed.contains(n)).filter_map(|n| Some(choice(&n.to_string(), &key_label(n)?))).collect();
        let option = DeviceOption {
            id: id.into(),
            name: name.into(),
            group: "FlashTap".into(),
            kind: OptionKind::Choice(keys),
            usual: value.clone(),
            value,
            is_kept: true,
            reopens: false,
        };
        items.push(Item { option, register: Some(register) });
    }
    if items[0].option.value == items[1].option.value {
        items.clear();
    }
    Ok(items)
}

/// What the device has of this, with the values that are in it now.
fn offered(setting: &Setting, wire: &Wire, limit: &Limit) -> DeviceResult<Vec<Item>> {
    let mut found = Vec::new();
    for mut item in items_of(setting) {
        let Some(register) = item.register else { continue };
        let Some(value) = read(register, wire, limit)? else { continue };
        if let (OptionKind::Choice(choices), OptionValue::Choice(id)) = (&mut item.option.kind, &value)
            && !choices.iter().any(|choice| choice.id == *id)
        {
            let Some(choice) = choice_of(register, id) else { continue };
            choices.push(choice);
        }
        if item.option.kind.fits(&value) {
            item.option.value = value.clone();
            item.option.usual = value;
            found.push(item);
        }
    }
    Ok(found)
}

fn percent(name: &str, value: OptionValue, is_kept: bool) -> DeviceOption {
    DeviceOption {
        id: BRIGHTNESS.into(),
        name: name.into(),
        group: "Lights".into(),
        kind: OptionKind::Number { min: 0, max: 100, step: 1, unit: "%".into() },
        usual: value.clone(),
        value,
        is_kept,
        reopens: false,
    }
}

/// With values that `read` replaces by the real ones.
fn items_of(setting: &Setting) -> Vec<Item> {
    let kept = |id: &str, group: &str, name: &str, kind: OptionKind, register: Register| {
        let value = match &kind {
            OptionKind::Switch => OptionValue::Switch(false),
            OptionKind::Choice(_) | OptionKind::Text { .. } => OptionValue::Choice(String::new()),
            OptionKind::Number { min, .. } => OptionValue::Number(*min),
            OptionKind::Color => OptionValue::Color(Rgb::BLACK),
        };
        let option = DeviceOption {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            kind,
            usual: value.clone(),
            value,
            is_kept: true,
            reopens: false,
        };
        Item { option, register: Some(register) }
    };
    let switch =
        |id: &str, group: &str, name: &str, register: u16| vec![kept(id, group, name, OptionKind::Switch, Register::Switch(register))];
    let some = |codes: &'static [Code], wanted: &[u8]| {
        OptionKind::Choice(codes.iter().filter(|code| wanted.contains(&code.0)).map(|code| choice(code.1, code.2)).collect())
    };
    let every = |codes: &'static [Code]| codes.iter().map(|code| choice(code.1, code.2));
    match *setting {
        Setting::PollingRate(codes) => {
            vec![kept(RATE, "Connection", "Polling rate", some(RATES, codes), Register::Code(0x01, RATES))]
        }
        Setting::LiftHeight(codes) => {
            vec![kept("lift.height", "Sensor", "Lift height", some(HEIGHTS, codes), Register::Code(0x06, HEIGHTS))]
        }
        Setting::AngleSnapping => switch("angle.snapping", "Sensor", "Straighten lines (angle snapping)", 0x07),
        Setting::ButtonResponse => switch("button.response", "Buttons", "Faster button response", 0xB0),
        Setting::LeftHand => switch("left.hand", "Buttons", "For the left hand", 0x52),
        Setting::Surface => {
            vec![kept("surface", "Sensor", "Mouse mat", OptionKind::Choice(every(SURFACES).collect()), Register::Code(0x3C, SURFACES))]
        }
        Setting::MotionSync => switch("motion.sync", "Sensor", "Motion sync", 0x0113),
        Setting::RippleControl => switch("ripple.control", "Sensor", "Ripple control", 0x0114),
        Setting::SleepTime => {
            let times = TIMES.iter().map(|minutes| choice(&minutes.to_string(), &after(*minutes)));
            let choices = [choice(NEVER, "Never")].into_iter().chain(times).collect();
            vec![kept(SLEEP, "Power", "Goes to sleep", OptionKind::Choice(choices), Register::SleepTime)]
        }
        Setting::Brightness(Level::Thousandths) => {
            vec![Item { option: percent("Brightness", OptionValue::Number(0), true), register: Some(Register::Thousandths) }]
        }
        Setting::Brightness(Level::Steps(most)) => {
            let name = |level| if level == 0 { "Dark".into() } else { format!("{} %", 100 * u32::from(level) / u32::from(most.max(1))) };
            let choices = (0..=most).map(|level| choice(&level.to_string(), &name(level))).collect();
            vec![kept(BRIGHTNESS, "Lights", "Brightness", OptionKind::Choice(choices), Register::Steps(most))]
        }
        Setting::AutoBrightness => {
            let name = "Brightness follows the light in the room";
            vec![kept("brightness.auto", "Lights", name, OptionKind::Switch, Register::AutoBrightness)]
        }
        Setting::WindowsLock => {
            let bit = |id, name, mask| kept(id, "Windows lock key", name, OptionKind::Switch, Register::Bit(0x4A, mask));
            vec![
                kept(LOCKED, "Windows lock key", "Locked now", OptionKind::Switch, Register::Switch(0x45)),
                bit("lock.windows", "Locks the Windows key", 1),
                bit("lock.alttab", "Locks Alt + Tab", 2),
                bit("lock.altf4", "Locks Alt + F4", 4),
                bit("lock.shifttab", "Locks Shift + Tab", 8),
            ]
        }
        Setting::FlashTap => {
            let choices = [choice(BOTH_COUNT, "Both of them")].into_iter().chain(every(TAPS)).collect();
            let name = "Two opposite keys at once (FlashTap)";
            vec![kept("flash.tap", "Keys", name, OptionKind::Choice(choices), Register::FlashTap)]
        }
    }
}

fn choice(id: &str, name: &str) -> Choice {
    Choice { id: id.into(), name: name.into() }
}

fn after(minutes: u32) -> String {
    match minutes {
        1 => "After 1 minute".into(),
        60 => "After 1 hour".into(),
        _ => format!("After {minutes} minutes"),
    }
}

/// For a value that the device has, although nobody would offer it for this model.
fn choice_of(register: Register, id: &str) -> Option<Choice> {
    match register {
        Register::Code(_, codes) => codes.iter().find(|code| code.1 == id).map(|code| choice(code.1, code.2)),
        Register::SleepTime => id.parse().ok().map(|minutes| choice(id, &after(minutes))),
        _ => None,
    }
}

fn steps(mouse: &Mouse, own: Option<Vec<u16>>, separate: bool) -> Vec<Item> {
    let values = own.unwrap_or_else(|| mouse.dpi.steps.to_vec());
    let only_here = |id: &str, name: &str, kind: OptionKind, value: OptionValue| {
        let option = DeviceOption {
            id: id.into(),
            name: name.into(),
            group: "DPI".into(),
            kind,
            usual: value.clone(),
            value,
            is_kept: false,
            reopens: false,
        };
        Item { option, register: None }
    };
    let dpi =
        || OptionKind::Number { min: mouse.dpi.lowest.into(), max: mouse.dpi.highest.into(), step: DPI_GRAIN.into(), unit: "DPI".into() };
    let most = i32::try_from(values.len()).unwrap_or(1);
    let all = (1..=most).map(|n| choice(&n.to_string(), &format!("Step {n}")));
    let choices = [choice(OWN, "As it was in the mouse")].into_iter().chain(all).collect();
    let mut items = vec![only_here(DPI_STEP, "Step in use", OptionKind::Choice(choices), OptionValue::Choice(OWN.into()))];
    if most > 1 {
        let kind = OptionKind::Number { min: 1, max: most, step: 1, unit: String::new() };
        items.push(only_here(DPI_COUNT, "Number of steps", kind, OptionValue::Number(most)));
    }
    for (n, value) in (1..).zip(&values) {
        items.push(only_here(&format!("dpi.{n}"), &format!("Step {n}"), dpi(), OptionValue::Number((*value).into())));
    }
    if separate {
        items.push(only_here(SEPARATE, "Set vertical DPI separately", OptionKind::Switch, OptionValue::Switch(false)));
        for (n, value) in (1..).zip(&values) {
            items.push(only_here(&format!("dpi.y.{n}"), &format!("Step {n} vertical"), dpi(), OptionValue::Number((*value).into())));
        }
    }
    if mouse.buttons.contains(&crate::model::Button::Sniper) {
        items.push(only_here(SNIPER, "While the sniper button is down", dpi(), OptionValue::Number(USUAL_SNIPER.into())));
        items.push(only_here(SNIPER_LIGHT, "Sniper light colour", OptionKind::Color, OptionValue::Color(SNIPER_COLOR)));
    }
    match mouse.step_light {
        StepLight::Row(_) => {
            items.push(only_here(DPI_COLOR, "Colour of the DPI lights", OptionKind::Color, OptionValue::Color(COLORS[4])));
        }
        StepLight::Color(_) | StepLight::Flash => {
            for (n, color) in (1..=most).zip(COLORS.into_iter().cycle()) {
                items.push(only_here(
                    &format!("dpi.{n}.color"),
                    &format!("Colour of step {n}"),
                    OptionKind::Color,
                    OptionValue::Color(color),
                ));
            }
        }
    }
    let name = match mouse.step_light {
        StepLight::Flash => "All lights show the step for a moment",
        StepLight::Color(_) | StepLight::Row(_) => "The DPI light shows the step",
    };
    items.push(only_here(DPI_LIGHT, name, OptionKind::Switch, OptionValue::Switch(true)));
    items
}

/// The steps that the mouse goes through without a program, if it tells them. Nobody has seen a mouse answer this. The recordings show the numbers
/// of these registers in the profile that iCUE stores.
fn own_steps(mouse: &Mouse, wire: &Wire, limit: &Limit) -> DeviceResult<Option<Vec<u16>>> {
    let mut values = Vec::new();
    for register in (0x18..).take(mouse.dpi.steps.len()) {
        let Some(value) = ask::<2>(wire, register, limit)?.map(u16::from_le_bytes) else { return Ok(None) };
        let value = value.saturating_add(DPI_GRAIN / 2) / DPI_GRAIN * DPI_GRAIN;
        if !(mouse.dpi.lowest..=mouse.dpi.highest).contains(&value) {
            return Ok(None);
        }
        values.push(value);
    }
    Ok(Some(values))
}

/// `None` if the device refuses, because it does not have such a register.
pub(crate) fn ask<const N: usize>(wire: &Wire, id: u16, limit: &Limit) -> DeviceResult<Option<[u8; N]>> {
    match wire.call(limit).property(Property::<N>::read_only(id)) {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.fault == Fault::BadReply => Ok(None),
        Err(e) => Err(e),
    }
}

/// Once, and only if it is different.
pub(crate) fn keep<const N: usize>(wire: &Wire, id: u16, value: [u8; N], limit: &Limit) -> DeviceResult<()> {
    wire.call(limit).set_kept(Property::<N>::kept(id)?, value).map(|_| ())
}

/// `None` as well for a value that makes no sense.
pub(crate) fn read(register: Register, wire: &Wire, limit: &Limit) -> DeviceResult<Option<OptionValue>> {
    let byte = |id| Ok(ask::<1>(wire, id, limit)?.map(|[value]| value));
    let switch = |value: u8| match value {
        0 | 1 => Some(OptionValue::Switch(value == 1)),
        _ => None,
    };
    Ok(match register {
        Register::Code(id, codes) => {
            let code = byte(id.into())?;
            codes.iter().find(|known| Some(known.0) == code).map(|known| OptionValue::Choice(known.1.into()))
        }
        Register::Switch(id) => byte(id)?.and_then(switch),
        Register::Bit(id, mask) => byte(id.into())?.filter(|value| *value < 16).map(|value| OptionValue::Switch(value & mask != 0)),
        Register::Thousandths | Register::MouseBrightness => {
            let value = ask::<2>(wire, 0x02, limit)?
                .map(u16::from_le_bytes)
                .filter(|value| *value <= 1000 && (register != Register::MouseBrightness || value % 10 == 0));
            value.map(|value| OptionValue::Number((value / 10).into()))
        }
        Register::Steps(most) => byte(0x44)?.filter(|level| *level <= most).map(|level| OptionValue::Choice(level.to_string())),
        Register::KeyboardSleep { allow_off } => {
            let Some(time) = ask::<4>(wire, 0x0E, limit)?.map(u32::from_le_bytes) else { return Ok(None) };
            if time % MINUTE != 0 || !TIMES.contains(&(time / MINUTE)) {
                return Ok(None);
            }
            match byte(0x0D)? {
                Some(0) if allow_off => Some(OptionValue::Choice(NEVER.into())),
                Some(1) => Some(OptionValue::Choice((time / MINUTE).to_string())),
                _ => None,
            }
        }
        Register::SleepTime => {
            let Some(time) = ask::<4>(wire, 0x0E, limit)?.map(u32::from_le_bytes) else { return Ok(None) };
            if byte(0x0D)? == Some(0) {
                return Ok(Some(OptionValue::Choice(NEVER.into())));
            }
            let minutes = time.div_ceil(MINUTE);
            (1..=24 * 60).contains(&minutes).then(|| OptionValue::Choice(minutes.to_string()))
        }
        Register::AutoBrightness => byte(0xC4)?.and_then(switch),
        Register::Tilt(address @ 0xB7..=0xBA) => {
            byte(address)?.filter(|n| (10..=80).contains(n) && n % 10 == 0).map(|n| OptionValue::Number(n.into()))
        }
        Register::Tilt(address @ 0xBB..=0xBF) => byte(address)?.and_then(switch),
        Register::Tilt(_) => None,
        Register::FlashKey(address, allowed) => byte(address)?.filter(|&n| allowed.contains(n)).map(|n| OptionValue::Choice(n.to_string())),
        Register::FlashTap => match (byte(0xFB)?, byte(0xFC)?) {
            (Some(0), Some(_)) => Some(OptionValue::Choice(BOTH_COUNT.into())),
            (Some(1), mode) => TAPS.iter().find(|known| Some(known.0) == mode).map(|known| OptionValue::Choice(known.1.into())),
            _ => None,
        },
    })
}

/// Only for a value that the user has chosen, and that fits.
pub(crate) fn write(register: Register, value: &OptionValue, wire: &Wire, limit: &Limit) -> DeviceResult<()> {
    let set = |id: u16, value: u8| keep(wire, id, [value], limit);
    match (register, value) {
        (Register::Tilt(_), _) => Err(DeviceError::not_allowed("Check the mouse gesture setting again.")),
        (Register::Code(id, codes), OptionValue::Choice(choice)) => {
            let Some(code) = codes.iter().find(|known| known.1 == choice) else { return Ok(()) };
            set(id.into(), code.0)
        }
        (Register::Switch(id @ (0x0B | 0xD7)), OptionValue::Switch(is_on)) => {
            set(id, (*is_on).into())?;
            if read(register, wire, limit)?.as_ref() != Some(value) {
                return Err(DeviceError::bad_reply("The mouse did not confirm its power setting."));
            }
            Ok(())
        }
        (Register::Switch(id), OptionValue::Switch(is_on)) => set(id, (*is_on).into()),
        (Register::Bit(id, mask), OptionValue::Switch(is_on)) => {
            let [all] = ask::<1>(wire, id.into(), limit)?
                .ok_or_else(|| DeviceError::bad_reply("The device does not tell this setting any more."))?;
            set(id.into(), if *is_on { all | mask } else { all & !mask })
        }
        (Register::Thousandths, OptionValue::Number(percent)) => {
            let level = u16::try_from(*percent).unwrap_or_default().min(100) * 10;
            keep(wire, 0x02, level.to_le_bytes(), limit)
        }
        (Register::MouseBrightness, OptionValue::Number(percent @ 0..=100)) => {
            let level = *percent as u16 * 10;
            keep(wire, 0x02, level.to_le_bytes(), limit)?;
            if read(register, wire, limit)?.as_ref() != Some(value) {
                return Err(DeviceError::bad_reply("The mouse did not confirm its brightness."));
            }
            Ok(())
        }
        (Register::Steps(most), OptionValue::Choice(level)) => set(0x44, level.parse::<u8>().unwrap_or(most).min(most)),
        (Register::KeyboardSleep { allow_off: true }, OptionValue::Choice(time)) if time == NEVER => set(0x0D, 0),
        (Register::KeyboardSleep { allow_off }, OptionValue::Choice(time)) => {
            let Some(minutes) = time.parse::<u32>().ok().filter(|minutes| TIMES.contains(minutes)) else {
                return Err(DeviceError::not_allowed("Choose one of the keyboard's sleep times."));
            };
            let enabled = ask::<1>(wire, 0x0D, limit)?;
            if enabled != Some([1]) && !(allow_off && enabled == Some([0])) {
                return Err(DeviceError::bad_reply("The keyboard did not confirm its sleep setting."));
            }
            keep(wire, 0x0E, (minutes * MINUTE).to_le_bytes(), limit)?;
            if enabled == Some([0]) {
                set(0x0D, 1)?;
            }
            Ok(())
        }
        (Register::SleepTime, OptionValue::Choice(time)) => match time.parse::<u32>() {
            // The reference writes the same time to a second register, 37. iCUE leaves that one alone.
            Ok(minutes) => {
                keep(wire, 0x0E, minutes.saturating_mul(MINUTE).to_le_bytes(), limit)?;
                set(0x0D, 1)
            }
            Err(_) => set(0x0D, 0),
        },
        (Register::AutoBrightness, OptionValue::Switch(is_on)) => {
            set(0xC4, (*is_on).into())?;
            if *is_on { Ok(()) } else { set(0xC5, 0) }
        }
        (Register::FlashKey(address @ (0xFE | 0xFF), allowed), OptionValue::Choice(key)) => {
            let Some(key) = key.parse::<u8>().ok().filter(|&n| allowed.contains(n)) else {
                return Err(DeviceError::not_allowed("Choose a supported FlashTap key."));
            };
            let Some([other]) = ask::<1>(wire, address ^ 1, limit)?.filter(|[n]| allowed.contains(*n)) else {
                return Err(DeviceError::bad_reply("The keyboard did not confirm the other FlashTap key."));
            };
            if key == other {
                return Err(DeviceError::not_allowed("Choose two different FlashTap keys."));
            }
            set(address, key)?;
            if ask::<1>(wire, address, limit)? != Some([key]) {
                return Err(DeviceError::bad_reply("The keyboard did not confirm that FlashTap key."));
            }
            Ok(())
        }
        (Register::FlashTap, OptionValue::Choice(mode)) => match TAPS.iter().find(|known| known.1 == mode) {
            Some(code) => {
                set(0xFC, code.0)?;
                set(0xFB, 1)
            }
            None => set(0xFB, 0),
        },
        _ => Ok(()),
    }
}
