// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    color::Rgb,
    cooling::OwnRule,
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};

pub type DeviceResult<T> = Result<T, DeviceError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The handle is dead: close the device and connect again.
    ConnectionLost,
    Timeout,
    /// The caller's `Stop` was requested.
    Stopped,
    /// The device answered with something unexpected, or refused.
    BadReply,
    /// The caller asked for something that is never allowed, such as a pump below its minimum. Nothing was sent.
    NotAllowed,
}

/// The message is for the log and must not contain serial numbers or device paths.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct DeviceError {
    pub fault: Fault,
    pub message: String,
}

impl DeviceError {
    pub fn new(fault: Fault, message: impl Into<String>) -> Self {
        Self { fault, message: message.into() }
    }
    pub fn lost(message: impl Into<String>) -> Self {
        Self::new(Fault::ConnectionLost, message)
    }
    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(Fault::Timeout, message)
    }
    pub fn bad_reply(message: impl Into<String>) -> Self {
        Self::new(Fault::BadReply, message)
    }
    pub fn not_allowed(message: impl Into<String>) -> Self {
        Self::new(Fault::NotAllowed, message)
    }
    pub fn stopped() -> Self {
        Self::new(Fault::Stopped, "Stopped.")
    }
    pub fn is_lost(&self) -> bool {
        self.fault == Fault::ConnectionLost
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceIdentity {
    /// Stable across restarts and USB ports, for example "commander-core:SERIAL". A device without a serial number has the number of its
    /// model there, or `HidInfo::place` if there may be several, which must not change their names with the order in which Windows finds them. Never contains a slash: what belongs to a device is called "id/part".
    pub id: String,
    pub name: String,
    pub firmware: Option<String>,
    /// Somebody has seen noCUE work with this very model. The app says so if not, because most drivers are written without the device.
    pub is_tested: bool,
}

/// Every method of every device may be called from several threads. Implementations take turns on the wire themselves.
pub trait Device: Send + Sync {
    fn identity(&self) -> &DeviceIdentity;

    /// What it is, if its jobs do not say that. Something that has lights could be memory as well as a mouse.
    fn kind(&self) -> Option<DeviceKind> {
        None
    }

    /// Closes the handle and ends calls in progress. Later calls fail with `ConnectionLost`. Does not hand the cooler back.
    fn close(&self);

    /// What the user can set here, and how it is now. Asks nobody: the driver remembers it.
    fn options(&self) -> Vec<DeviceOption> {
        Vec::new()
    }

    /// Only for an option that does not reopen the device. `NotAllowed` for one that it does not have, or a value that does not fit.
    fn set_option(&self, _id: &str, _value: &OptionValue, _limit: &Limit) -> DeviceResult<()> {
        Err(DeviceError::not_allowed("This device does not have that setting."))
    }
}

/// Something that is plugged in now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The one that `DeviceIdentity` will have.
    pub id: String,
    /// For messages, until the device has said itself what it is.
    pub name: String,
    /// The hub or the receiver that it hangs on, if it hangs on one.
    pub parent: Option<String>,
    /// As in `DeviceIdentity`. A cooler that nobody has tried is not even spoken to until the user agrees.
    pub is_tested: bool,
}

/// All devices that are driven in the same way, for example everything that speaks like a Commander Core.
pub trait Family<T: ?Sized>: Send + Sync {
    /// For messages, for example "Commander Core".
    fn name(&self) -> &str;

    /// The USB product numbers of everything that it can drive, or that it refuses for a reason. So noCUE can name whatever is left over.
    fn products(&self) -> Vec<u16> {
        Vec::new()
    }

    /// Opt in only for families that never write to a device, including during open, configuration and close.
    /// A meter can also control a fan, so monitoring alone must not assume it is safe.
    fn is_read_only(&self) -> bool {
        false
    }

    /// A dedicated status strip has its own on/off setting, independent of pump screens.
    fn is_status_display(&self) -> bool {
        false
    }

    /// What is plugged in now, always in the same order. Called every second or two for as long as noCUE runs, so it has to be quick, and it
    /// must not send anything to any device: iCUE may be using it.
    fn find(&self) -> DeviceResult<Vec<Found>>;

    /// `None` when it is not there, or no longer. An error when it is there but cannot be used. A cooler may be in software mode after that.
    /// `options`: what the user has set for it before, applied before this returns. What does not fit is left out.
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<T>>>;
}

/// Who decides the fan speeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceMode {
    /// Safe with no software running, whatever happens to the PC. The controller follows its own stored curve. One that has none is given a
    /// safe one by its driver, and one that knows no temperature at all runs fast enough for any load. Readings and duties may be
    /// unavailable.
    Onboard,
    /// noCUE decides. DANGER: if the process dies here, every duty stays frozen at its last value.
    Software,
}

/// The pump must never be asked to run slower than this.
pub const MIN_PUMP_PERCENT: u8 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChannelKind {
    Pump,
    Fan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoolingChannel {
    /// Its number at the controller. No two channels have the same.
    pub index: u8,
    /// What the user's settings go by. It stays with the fan, whatever else is plugged in. Usually that is the number as text.
    pub key: String,
    pub kind: ChannelKind,
    pub name: String,
    /// Whether the controller can say how fast it was told to run. If not, a missing `ChannelReading::duty` means nothing.
    pub tells_duty: bool,
}

/// Something else that a device measures: a probe, a fan with a thermometer in it, a rail of a power supply.
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    /// Stable within the device, for example "probe2".
    pub id: String,
    pub name: String,
    pub kind: SensorKind,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelReading {
    pub index: u8,
    /// 0 when it has stopped. `None` when the controller gave no usable tachometer value.
    pub rpm: Option<u16>,
    /// The duty the controller itself says it holds, read back from it.
    pub duty: Option<u8>,
}

/// Each part can be missing on its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CoolingReading {
    /// `None` as well for a controller that has no coolant.
    pub coolant: Option<f64>,
    /// The first thermometer that somebody has plugged in.
    pub probe: Option<f64>,
    pub channels: Vec<ChannelReading>,
    pub others: Vec<Measured>,
    /// The connection broke after this much had been read. Too little to go by, but it can still tell that something is wrong.
    pub broken: Option<DeviceError>,
}

/// Channel index to percent.
pub type Duties = BTreeMap<u8, u8>;

pub trait CoolingDevice: Device {
    fn channels(&self) -> &[CoolingChannel];

    /// An unidentified port is treated as a pump for the minimum duty, but a slow fan can be attached to it.
    /// On such a port any positive RPM counts as turning. A stopped or missing speed is still an alarm.
    fn is_unidentified_port(&self, _index: u8) -> bool {
        false
    }

    /// Whether there is coolant that it can measure. If so, a reading without it is a failure.
    fn has_coolant(&self) -> bool;
    fn mode(&self, limit: &Limit) -> DeviceResult<DeviceMode>;

    /// Returns only after the controller confirmed the new mode.
    fn set_mode(&self, mode: DeviceMode, limit: &Limit) -> DeviceResult<()>;

    /// Only works in software mode. Fails only when nothing at all could be read.
    fn read(&self, limit: &Limit) -> DeviceResult<CoolingReading>;

    /// Sets every connected channel at once. `NotAllowed` for a missing channel, more than 100, or a pump below
    /// `MIN_PUMP_PERCENT`: the driver is the last line of defence. Returns what the controller really holds then: the same, or the next higher
    /// step that it has.
    fn set_duties(&self, duties: &Duties, limit: &Limit) -> DeviceResult<Duties>;

    /// For a cooler that has no mode for programs, but goes on for ever with whatever it was told last. Then noCUE gives it rules that are safe
    /// without anybody, and uses `set_duties` only for full speed.
    fn self_driving(&self) -> Option<&dyn SelfDriving> {
        None
    }

    /// The lights on the same controller, if it has any. The same device, not a second connection.
    fn lights(self: Arc<Self>) -> Option<Arc<dyn LightingDevice>>;
}

/// What a cooler that drives itself can keep in mind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Abilities {
    /// How many points a curve may have.
    pub most_points: usize,
    /// For a channel that cannot follow a curve: the duties that it can hold, rising, for example the three speeds of a pump. The maker of the
    /// cooler lets it run at any of them for ever, so each is safe without a program, and noCUE only has to choose another one when the
    /// coolant gets warmer. A channel that is not in here follows curves.
    pub steps: BTreeMap<u8, Vec<u8>>,
}

/// A cooler that follows rules by itself, on its own coolant, whether a program runs or not.
pub trait SelfDriving {
    /// Always the same.
    fn abilities(&self) -> Abilities;

    /// Every channel at once. Goes on until something else is set or the power is cut, so `NotAllowed` for whatever would not be safe without a
    /// program: a missing channel, a pump below `MIN_PUMP_PERCENT`, a curve that falls, or one that does not reach full speed at 60 °C. A channel
    /// with steps holds the next higher one of what it is told, and for a curve the highest one.
    fn set_rules(&self, rules: &BTreeMap<u8, OwnRule>, limit: &Limit) -> DeviceResult<()>;
}

/// Which coolers to hand back to themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// Every one, even if this process controls it.
    All,
    /// Every one that this process does not control.
    Others,
    /// Every one that nobody talks to for as long as `patience`. Listens and sends nothing before that, because a program that controls a
    /// cooler must not be disturbed. Listening goes on from one call to the next, so call it about once a second, with the same `since`:
    /// whatever was heard or confirmed before that does not count. For when this process controls none of them.
    Silent { patience: Duration, since: Instant },
    /// Every one but those that somebody else was heard to control since then. For when there is no time left to listen.
    Unheard { since: Instant },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handback {
    /// Each of them has confirmed onboard mode just now. `rescued`: one of them was in software mode until then.
    Done { rescued: bool },
    /// At least one is controlled by somebody else, who was heard. All others have confirmed onboard mode.
    Controlled,
    /// At least about one of them nothing can be said so soon.
    Listening,
    /// There is no cooler, and this process has never seen one.
    NoCooler,
    /// One of them did not confirm, or one is missing that was not in onboard mode when it was last heard of.
    Failed,
}

/// The way out for the watchdog, crash handlers, the uninstaller, and for everybody else too.
pub trait CoolerRescue: Send + Sync {
    /// Apply the host's rescue priority to every extra thread created for handback.
    /// Called on startup before any workers start.
    fn set_rescue_priority(&self, _priority: fn()) {}

    /// Looks at every cooler once, through handles of its own, and puts those in onboard mode that are not. Never panics, and waits for
    /// nothing that an open cooler may hold. It keeps to the limit unless Windows itself gets stuck, so call it on a thread that may be lost.
    fn hand_back(&self, which: Which, limit: &Limit) -> Handback;

    /// The same for one cooler, by its id, for the loop that has just let go of it. `NoCooler` when it is not there and nobody has to worry
    /// about it.
    fn hand_back_one(&self, id: &str, limit: &Limit) -> Handback;

    /// Whether it knows a cooler that may not be safe without a program. Asks nobody and waits for nothing.
    fn is_concerned(&self) -> bool;

    /// Which coolers the user has allowed noCUE to control, or forbidden, by their ids. One that is in neither list may be controlled if
    /// somebody has seen noCUE work with its model. Nothing is ever sent to any other. Called whenever the settings change.
    ///
    /// `None` if nobody can say, and that is also how it is before the first call. Then a cooler of a model that nobody has tried is left alone,
    /// but it counts as `Failed`: the last noCUE may have controlled it, and nobody may believe that all is well.
    fn permit(&self, control: Option<&BTreeMap<String, bool>>);

    /// Previously saved device IDs can identify a shared serial even when only one
    /// of its devices is currently present. These IDs grant no permissions.
    fn remember_identities(&self, _ids: &std::collections::BTreeSet<String>) {}

    /// A previous process may have held these coolers when it died. A confirmed handback retires that obligation.
    /// This never permits opening one for control. Called once, before any workers start.
    fn recover(&self, _pending: &std::collections::BTreeSet<String>) {}

    /// IDs whose most recent handback is confirmed, including any recovered aliases.
    /// This lets shutdown retire their records even when another cooler failed.
    fn confirmed_handbacks(&self) -> Vec<String> {
        Vec::new()
    }

    /// Only after the owner explicitly confirms this cooler was physically removed.
    /// Return true if this family retired its record after a fresh, successful scan
    /// confirmed absence. May block in device enumeration.
    fn forget_absent(&self, _id: &str) -> bool {
        false
    }

    /// Another program may have controlled any of them since they were last asked, without anybody hearing it. Whatever is known about one
    /// that is gone does not count any more. Returns at once. What a cooler says or is told after this moment counts again.
    fn distrust(&self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LedShape {
    Ring,
    Strip,
    /// One light, or several that are only ever seen as one, such as a logo.
    Dot,
    /// Any other arrangement, such as a keyboard. `LedZone::places` says where each LED is.
    Field,
}

/// Where an LED is, and how large what it lights up: in hundredths of a key, from the top left corner of its zone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Place {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedZone {
    /// Stable within the device, for example "pump" or "fan1".
    pub id: String,
    pub name: String,
    pub shape: LedShape,
    /// Index of this zone's first LED in the frame passed to `show`.
    pub offset: usize,
    pub count: usize,
    /// One for each LED of a `Field`, otherwise empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
}

pub trait LightingDevice: Device {
    fn zones(&self) -> &[LedZone];
    fn led_count(&self) -> usize;
    fn max_fps(&self) -> u32;

    /// Shows one frame of exactly `led_count` colours. May drop the frame rather than delay cooling, and still return Ok. A picture that does
    /// not change is sent again every two seconds.
    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()>;

    /// Hands the lights back to the device's own effect, if it has one. Not for the lights of a cooler: they go back together with it.
    fn release(&self, _limit: &Limit) -> DeviceResult<()> {
        Ok(())
    }
}

/// A device that only tells something, such as a power supply. It is read once a second, and nothing depends on it.
pub trait MeterDevice: Device {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>>;
}

pub trait ScreenDevice: Device {
    /// A status strip draws its own wide layout instead of accepting the pump's round JPEG.
    fn show_status(
        &self,
        _sample: &crate::sensor::SensorSnapshot,
        _clock: crate::screen::WallClock,
        _fahrenheit: bool,
        _limit: &Limit,
    ) -> DeviceResult<()> {
        Err(DeviceError::not_allowed("This display needs a picture."))
    }

    fn size(&self) -> (u32, u32);
    fn max_fps(&self) -> u32;
    fn show_jpeg(&self, jpeg: &[u8], limit: &Limit) -> DeviceResult<()>;
    fn set_brightness(&self, percent: u8, limit: &Limit) -> DeviceResult<()>;

    /// Hands the screen back to its built-in picture.
    fn release(&self, limit: &Limit) -> DeviceResult<()>;
}
