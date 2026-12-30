// SPDX-License-Identifier: GPL-3.0-or-later
// Registers and their values from OpenLinkHub, src/devices/{m75WU,nightswordv2WU,k100airWU,k70core,k60rgbpro,k70max}/*.go (setSleepTimer,
// setLiftHeight, setAngleSnapping, setButtonOptimization, setLeftHandMode, setMotionSync, setRippleControl, setSurfaceSelection,
// setBrightnessLevel, setAutoBrightness, setupPerformance, setupFlashTap), by Nikola Jurkovic, GPL-3.0-or-later:
// https://github.com/jurkovic-nikola/OpenLinkHub. The recordings of iCUE in the docs of https://github.com/kodiakdirus/OpenLinkHub agree.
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
pub(crate) const DPI_STEP: &str = "dpi.step";
pub(crate) const DPI_LIGHT: &str = "dpi.light";
pub(crate) const DPI_COUNT: &str = "dpi.count";
pub(crate) const DPI_COLOR: &str = "dpi.color";
pub(crate) const SNIPER: &str = "dpi.sniper";
/// The value of `DPI_STEP` for the sensitivity that the mouse had when noCUE came.
pub(crate) const OWN: &str = "own";
/// Sensors with coarse steps round anything finer, and then a value would never read back as it was written.
const DPI_GRAIN: u16 = 100;
/// From slow to fast, as most of the mice in the reference have it.
const COLORS: [Rgb; 5] = [Rgb::new(255, 0, 0), Rgb::new(255, 255, 255), Rgb::new(0, 255, 0), Rgb::new(255, 0, 255), Rgb::new(0, 255, 255)];
pub(crate) const SNIPER_COLOR: Rgb = Rgb::new(255, 255, 0);
const USUAL_SNIPER: u16 = 200;

/// Where the device keeps a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Register {
    Code(u8, &'static [Code]),
    Switch(u16),
    /// One of several switches in one byte.
    Bit(u8, u8),
    Thousandths,
    /// Up to this level.
    Steps(u8),
    SleepTime,
    AutoBrightness,
    FlashTap,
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

    /// Asks the device for everything that its model has. It answers in its own mode as well, so nothing changes for the user.
    /// `shines`: noCUE shows its lights. Otherwise there is nothing to set about them, nor about what the driver does meanwhile.
    pub fn read(model: &Model, is_by_cable: bool, shines: bool, wire: &Wire, limit: &Limit) -> DeviceResult<Self> {
        let mut items = Vec::new();
        if let Some(mouse) = model.mouse().filter(|_| shines) {
            items.extend(steps(mouse, own_steps(mouse, wire, limit)?));
        }
        for setting in model.settings {
            // Behind a receiver, only the receiver could change it. One of them loses its mouse if both do not agree.
            if is_by_cable || !matches!(setting, Setting::PollingRate(_)) {
                items.extend(offered(setting, wire, limit)?);
            }
        }
        if shines && model.level().is_none() {
            items.push(Item { option: percent("Brightness", OptionValue::Number(100), false), register: None });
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

    /// After it has been written, or if there is nothing to write.
    pub fn remember(&mut self, id: &str, value: OptionValue) {
        if let Some(item) = self.items.iter_mut().find(|item| item.option.id == id) {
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
            OptionKind::Choice(_) => OptionValue::Choice(String::new()),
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

fn steps(mouse: &Mouse, own: Option<Vec<u16>>) -> Vec<Item> {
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
    if mouse.buttons.contains(&crate::model::Button::Sniper) {
        items.push(only_here(SNIPER, "While the sniper button is down", dpi(), OptionValue::Number(USUAL_SNIPER.into())));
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
        Register::Thousandths => {
            let value = ask::<2>(wire, 0x02, limit)?.map(u16::from_le_bytes).filter(|value| *value <= 1000);
            value.map(|value| OptionValue::Number((value / 10).into()))
        }
        Register::Steps(most) => byte(0x44)?.filter(|level| *level <= most).map(|level| OptionValue::Choice(level.to_string())),
        Register::SleepTime => {
            let Some(time) = ask::<4>(wire, 0x0E, limit)?.map(u32::from_le_bytes) else { return Ok(None) };
            if byte(0x0D)? == Some(0) {
                return Ok(Some(OptionValue::Choice(NEVER.into())));
            }
            let minutes = time.div_ceil(MINUTE);
            (1..=24 * 60).contains(&minutes).then(|| OptionValue::Choice(minutes.to_string()))
        }
        Register::AutoBrightness => byte(0xC4)?.and_then(switch),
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
        (Register::Code(id, codes), OptionValue::Choice(choice)) => {
            let Some(code) = codes.iter().find(|known| known.1 == choice) else { return Ok(()) };
            set(id.into(), code.0)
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
        (Register::Steps(most), OptionValue::Choice(level)) => set(0x44, level.parse::<u8>().unwrap_or(most).min(most)),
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
