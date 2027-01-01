// SPDX-License-Identifier: GPL-3.0-or-later
//! What there is to say about a model. The tables themselves are in `mice` and `keyboards`.
use nocue_bragi::File;
use nocue_core::{
    color::Rgb,
    device::LedShape,
    key::Press,
    state::DeviceKind::{self, Accessory, Keyboard as AKeyboard, Mouse as AMouse},
};

use crate::{
    board::Run,
    keyboards::KEYBOARDS,
    mice::{MATS, MICE},
};

pub(crate) struct Model {
    /// The same by cable and behind a receiver.
    pub products: &'static [u16],
    pub name: &'static str,
    pub speech: Speech,
    pub has_battery: bool,
    pub paint: Paint,
    pub settings: &'static [Setting],
    pub body: Body,
    /// It has another id at the cable than behind its receiver, or none, and the reference does not use them either.
    pub is_nameless: bool,
    /// Why noCUE leaves its lights and buttons alone for now.
    pub waits_for: Option<&'static str>,
    /// Somebody has seen it work with noCUE.
    pub is_tested: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Speech {
    First,
    /// The newer wrapping. By cable each model has its own session number, and most want a login first.
    Session {
        number: u8,
        has_login: bool,
    },
}

/// How the colours travel.
#[derive(Clone, Copy)]
pub(crate) struct Paint {
    pub file: File,
    /// How many lights it is told about. **Never more than the reference**: too many made a K70 MAX and a K70 PRO TKL hang.
    pub lights: u8,
    /// Empty bytes behind the last colour that the reference sends as well.
    pub spare: u8,
}

pub(crate) enum Body {
    Mat(&'static [Zone]),
    Mouse(Mouse),
    Keyboard(Keyboard),
}

pub(crate) struct Zone {
    pub id: &'static str,
    pub name: &'static str,
    pub shape: LedShape,
    /// By their numbers in the device.
    pub lights: &'static [u8],
}

pub(crate) struct Mouse {
    pub zones: &'static [Zone],
    /// In the order of their bits.
    pub buttons: &'static [Button],
    pub dpi: Dpi,
    pub step_light: StepLight,
}

pub(crate) struct Dpi {
    /// One for both directions, or one for each.
    pub registers: &'static [u8],
    pub lowest: u16,
    pub highest: u16,
    /// What the button steps through as long as neither the mouse nor the user says anything else.
    pub steps: &'static [u16],
}

/// How a mouse shows which DPI step it is on. In software mode that is the job of the program.
#[derive(Clone, Copy)]
pub(crate) enum StepLight {
    /// One light in the colour of the step.
    Color(u8),
    /// Three that count, from the lowest step to the highest.
    Row([u8; 3]),
    /// It has none, so all lights show the colour for a moment.
    Flash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Left,
    Right,
    Middle,
    Forward,
    Back,
    LeftForward,
    LeftBack,
    RightForward,
    RightBack,
    WheelLeft,
    WheelRight,
    Dpi,
    DpiUp,
    DpiDown,
    Sniper,
    Profile,
    ProfileUp,
    ProfileDown,
    Extra,
    StreamDeck,
    /// Types a digit of the row above the letters, starting with 1.
    Side(u8),
}

pub(crate) struct Keyboard {
    /// Where the lights are. The light of a key has the number of the key.
    pub keys: &'static [&'static [Run]],
    /// Lights that belong to no key.
    pub zones: &'static [Zone],
    pub map: KeyMap,
    /// Keys beyond a normal keyboard that do something themselves, or nothing at all.
    pub specials: &'static [u8],
    /// Where a number means something else than on other keyboards: its id and its name.
    pub names: &'static [(u8, &'static str, &'static str)],
    pub jobs: &'static [(Key, Job)],
    pub dial: Dial,
    /// What shows that the Windows key is locked.
    pub locked: &'static [(u8, Rgb)],
}

/// In software mode a dial only reports that it was turned or pressed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dial {
    None,
    Turns,
    /// And the number that it reports when it is pressed.
    TurnsAndClicks(u8),
}

/// Who handles which key in software mode, one byte for each.
pub(crate) struct KeyMap {
    pub len: u8,
    pub handle: nocue_bragi::Handle,
    pub kind: MapKind,
    /// From and to: Fn together with these is still done by the keyboard. Only for `Layers`.
    pub with_fn: &'static [(u8, u8)],
    /// Places in the map of keys that report under another number.
    pub renamed: &'static [u8],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapKind {
    /// 1 for the keyboard, 0 for the program.
    Plain,
    /// One bit for the key alone, and one each for the key together with Fn, Ctrl, Alt and Shift.
    Layers {
        /// For numbers without a key.
        empty: u8,
        /// The Fn key itself.
        function: u8,
    },
}

/// By the number of the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Key {
    Alone(u8),
    WithFn(u8),
    DialLeft,
    DialRight,
    Tilt(Tilt),
}

/// A separate, one-shot gesture report, never a bit of the button map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tilt {
    Forward,
    Back,
    Left,
    Right,
}

/// What a key did by itself until a program took over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    /// Somebody in the session of the user has to press it.
    Press(Press),
    Own(Duty),
}

/// What the driver does in place of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Duty {
    NextDpi,
    MoreDpi,
    LessDpi,
    Sniper,
    /// The next level, and from the highest to dark.
    Brightness,
    Brighter,
    Darker,
    Lock,
}

/// Only offered if the device answers when it is asked for the present value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    /// By the codes of the device, 1 for 125 Hz to 7 for 8000 Hz.
    PollingRate(&'static [u8]),
    LiftHeight(&'static [u8]),
    AngleSnapping,
    ButtonResponse,
    LeftHand,
    SleepTime,
    Surface,
    MotionSync,
    RippleControl,
    Brightness(Level),
    AutoBrightness,
    WindowsLock,
    FlashTap,
}

/// How a device counts its brightness. One without any gets darker colours instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Thousandths,
    /// Steps up to this one, on the older keyboards.
    Steps(u8),
}

impl Model {
    pub fn kind(&self) -> DeviceKind {
        match self.body {
            Body::Mat(_) => Accessory,
            Body::Mouse(_) => AMouse,
            Body::Keyboard(_) => AKeyboard,
        }
    }

    pub fn mouse(&self) -> Option<&Mouse> {
        if let Body::Mouse(mouse) = &self.body { Some(mouse) } else { None }
    }

    pub fn keyboard(&self) -> Option<&Keyboard> {
        if let Body::Keyboard(keyboard) = &self.body { Some(keyboard) } else { None }
    }

    pub fn level(&self) -> Option<Level> {
        self.settings.iter().find_map(|setting| if let Setting::Brightness(level) = setting { Some(*level) } else { None })
    }

    /// Whether noCUE streams lighting. Wireless keyboards can have separate temporary key maps, but each
    /// normal colour frame would be written to stored profile memory.
    pub fn shines(&self, is_by_cable: bool) -> bool {
        self.waits_for.is_none() && (is_by_cable || self.keyboard().is_none())
    }

    /// Whether some of its keys do nothing in software mode unless a program in the session of the user presses them.
    pub fn needs_hands(&self) -> bool {
        match &self.body {
            Body::Mat(_) => false,
            Body::Mouse(mouse) => mouse.buttons.iter().any(|button| matches!(button.job(), Some(Job::Press(_)))),
            Body::Keyboard(keyboard) => keyboard.dial != Dial::None || keyboard.jobs.iter().any(|(_, job)| matches!(job, Job::Press(_))),
        }
    }

    /// Whether somebody has to listen to it as long as it is in software mode.
    pub fn has_keys(&self) -> bool {
        !matches!(self.body, Body::Mat(_))
    }
}

impl Button {
    pub fn job(self) -> Option<Job> {
        Some(match self {
            Self::Dpi => Job::Own(Duty::NextDpi),
            Self::DpiUp => Job::Own(Duty::MoreDpi),
            Self::DpiDown => Job::Own(Duty::LessDpi),
            Self::Sniper => Job::Own(Duty::Sniper),
            // The digits 1 to 9 and 0, then minus and equals, are neighbours in the USB table, but for these two.
            Self::Side(number @ 1..=10) => Job::Press(Press::Key(29 + number)),
            Self::Side(number) => Job::Press(Press::Key(34 + number)),
            _ => return None,
        })
    }
}

pub(crate) const fn dot(id: &'static str, name: &'static str, lights: &'static [u8]) -> Zone {
    Zone { id, name, shape: LedShape::Dot, lights }
}

pub(crate) const fn strip(id: &'static str, name: &'static str, lights: &'static [u8]) -> Zone {
    Zone { id, name, shape: LedShape::Strip, lights }
}

pub(crate) const fn ring(id: &'static str, name: &'static str, lights: &'static [u8]) -> Zone {
    Zone { id, name, shape: LedShape::Ring, lights }
}

pub(crate) const fn planes(lights: u8) -> Paint {
    Paint { file: File::PLANES, lights, spare: 0 }
}

/// Every device that has a row, whether noCUE can show its lights or not.
pub(crate) fn all() -> impl Iterator<Item = &'static Model> {
    MATS.iter().chain(MICE).chain(KEYBOARDS)
}

pub(crate) fn by_product(product: u16) -> Option<&'static Model> {
    all().find(|model| model.products.contains(&product))
}
