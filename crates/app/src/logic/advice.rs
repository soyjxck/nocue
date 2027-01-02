// SPDX-License-Identifier: GPL-3.0-or-later
//! Turns what the service reports into one clear answer to "is everything all right?", plus anything else worth knowing.

use std::time::Duration;

use nocue_core::{
    config::CoolingConfig,
    sensor::ids,
    state::{Alert, AlertLevel, CoolingStatus, DeviceKind, SystemState},
};

use super::{hardware, names::Names, session::Link, units};

/// How serious something is. Always shown with an icon and words as well as a colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    #[default]
    Busy,
    Good,
    Notice,
    Warning,
    Critical,
}

impl Mood {
    /// The word behind the badge, for people who can't see its colour or shape.
    pub fn word(self) -> &'static str {
        match self {
            Mood::Busy => "Please wait",
            Mood::Good => "All good",
            Mood::Notice => "Note",
            Mood::Warning => "Warning",
            Mood::Critical => "Critical",
        }
    }
}

/// Things a button can put right.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Fix {
    #[default]
    None,
    OpenCooling,
    OpenScreen,
    SaveAgain,
    /// To let noCUE control a cooler, by its id, or to leave it alone.
    Allow(String),
    Forbid(String),
    /// Everything about one device, by its id.
    OpenDevice(String),
}

impl Fix {
    pub fn label(&self) -> &'static str {
        match self {
            Fix::None => "",
            Fix::OpenCooling => "Open Cooling",
            Fix::OpenScreen => "Choose another picture",
            Fix::SaveAgain => "Save the current settings",
            Fix::Allow(_) => "Let noCUE control it",
            Fix::Forbid(_) => "Not now",
            Fix::OpenDevice(_) => "Change that",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub mood: Mood,
    pub title: String,
    pub text: String,
    pub fix: Fix,
    /// The other answer, if it is a question.
    pub or: Fix,
    /// The alert this message stands for and the device it is about, so that it isn't said twice.
    pub code: String,
    pub device: Option<String>,
    /// The name of that device, if there are several that it could be.
    pub whose: Option<String>,
}

impl Message {
    fn new(mood: Mood, title: impl Into<String>, text: impl Into<String>) -> Self {
        Self { mood, title: title.into(), text: text.into(), ..Default::default() }
    }

    fn about(mut self, code: &str, fix: Fix) -> Self {
        self.code = code.into();
        self.fix = fix;
        self
    }

    /// Says in front whose it is, when that isn't clear.
    fn of(mut self, device: Option<&str>, names: Names<'_>) -> Self {
        self.whose = device.filter(|id| self.code == "handback-pending" || is_one_of_several(id, names)).map(|id| names.device(id));
        self.device = device.map(Into::into);
        self.title = with_name(self.whose.as_deref(), &self.title);
        self
    }

    pub fn is_same_as(&self, other: &Self) -> bool {
        self.code == other.code && self.device == other.device
    }

    fn is_about(&self, alert: &Alert) -> bool {
        self.code == alert.code && self.device == alert.device_id
    }

    /// What a notification about this goes by. Short, and without the id of the device, which can hold a serial number.
    pub fn tag(&self) -> String {
        match &self.device {
            None => self.code.clone(),
            // FNV-1a, so that the same device always gives the same number.
            Some(device) => {
                let number = device.bytes().fold(0x811C_9DC5_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
                format!("{}.{number:08x}", self.code)
            }
        }
    }
}

fn with_name(whose: Option<&str>, title: &str) -> String {
    whose.map_or_else(|| title.into(), |name| format!("{name}: {title}"))
}

fn is_one_of_several(device: &str, names: Names<'_>) -> bool {
    let devices = names.hardware.map_or(&[][..], |h| &h.devices);
    devices.iter().find(|d| d.id == device).is_some_and(|it| devices.iter().filter(|d| d.kind == it.kind).count() > 1)
}

/// Everything there is to go by.
#[derive(Clone, Copy)]
pub struct Situation<'a> {
    pub link: Link,
    pub state: Option<&'a SystemState>,
    pub cooling: Option<&'a CoolingConfig>,
    pub names: Names<'a>,
    pub fahrenheit: bool,
}

/// Coolant this close to the limit is worth mentioning before it gets there.
const NEARLY_TOO_HOT: f64 = 5.0;

/// How the coolant is, by how far it is from its limit.
pub fn closeness(coolant: f64, limit: f64) -> Mood {
    match limit - coolant {
        left if left <= 0.0 => Mood::Critical,
        left if left <= NEARLY_TOO_HOT => Mood::Warning,
        _ => Mood::Good,
    }
}

/// How far the coolant is from its limit, in words.
pub fn spare(coolant: f64, limit: f64, fahrenheit: bool) -> String {
    let left = limit - coolant;
    let gap = units::number(if fahrenheit { left * 9.0 / 5.0 } else { left }.abs(), 1);
    match left {
        _ if left.abs() < 0.05 => "At its limit".into(),
        left if left > 0.0 => format!("{gap}° below its limit"),
        _ => format!("{gap}° above its limit"),
    }
}

/// How far the coolant has to fall before the service leaves full speed again.
const COOLED_DOWN: f64 = 5.0;

/// Stands for the message that the service itself is missing. No alert has this code, since they all come from the service.
pub const SERVICE: &str = "service";

/// Stands for the question whether noCUE may control a cooler.
const CONSENT: &str = "consent";

/// Stands for a warning that the user asked for, to see whether warnings arrive.
pub const TEST: &str = "test-warning";

/// Windows starts the service, and starts it again when it ends. On Linux the user does both.
#[cfg(windows)]
const LOST_SERVICE: &str = "The noCUE service is restarting. The pump and fans keep running.";
#[cfg(target_os = "linux")]
const LOST_SERVICE: &str = "The connection to nocue-service was lost. The pump and fans keep running.";

/// What to do about it.
#[cfg(windows)]
const NO_SERVICE: &str = "The pump and fans keep running, but nothing can be shown or changed until the service is back. noCUE keeps trying. \
                          If this doesn't clear within a minute, restart your PC.";
#[cfg(target_os = "linux")]
const NO_SERVICE: &str = "Start nocue-service in this desktop session. noCUE will reconnect automatically.";

/// Why nothing can be shown or changed, or `None` while all is well with the connection.
pub fn connection(link: Link) -> Option<Message> {
    Some(match link {
        Link::Connected => return None,
        Link::Connecting => Message::new(Mood::Busy, "Connecting…", "Waiting for the noCUE service."),
        Link::Reconnecting => Message::new(Mood::Busy, "Reconnecting…", LOST_SERVICE),
        Link::Unreachable => Message::new(Mood::Warning, "The noCUE service isn't answering", NO_SERVICE).about(SERVICE, Fix::None),
        Link::WrongVersion => Message::new(
            Mood::Warning,
            "The app and the service don't match",
            "One of them is from another version of noCUE. Cooling carries on. Install the latest noCUE to use this window again.",
        ),
    })
}

pub fn headline(situation: Situation<'_>) -> Message {
    let Situation { link, state, cooling, names, fahrenheit } = situation;
    if let Some(message) = connection(link) {
        return message;
    }
    let Some(state) = state else {
        return Message::new(Mood::Busy, "Waiting for readings…", "The noCUE service is connected but hasn't sent anything yet.");
    };
    // The service may run every cooler at full speed for a single hot loop.
    let tripped = state.alerts.iter().find(|a| a.code == "coolant-critical").and_then(|a| a.device_id.as_deref());
    let worst_off = state.devices.iter().find(|d| state.cooling != CoolingStatus::Normal && d.cooling == Some(state.cooling));
    let cooler = tripped.or_else(|| worst_off.map(|d| d.id.as_str())).or_else(|| hardware::warmest(state, None));
    let coolant = match tripped {
        // The shared reading may belong to a different cooler if this one's sensor disappeared.
        Some(id) if hardware::with_coolant(state).next().is_some() => hardware::coolant_id(id).into(),
        _ => cooler.map_or(ids::COOLANT.into(), |device| hardware::sensor_for(state, device, ids::COOLANT)),
    };
    let coolant = state.values.get(&*coolant).copied();
    let is_many = hardware::with_coolant(state).count() > 1;
    let limit = cooling.map_or(CoolingConfig::default().critical_coolant, |c| c.critical_coolant);
    let degrees = |celsius| units::temperature(celsius, fahrenheit, 0);
    let alert = |code: &str| state.alerts.iter().find(|a| a.code == code);

    // The pump comes before everything else: without it the PC can overheat within minutes, and only the user can do something.
    if let Some(alert) = alert("pump-stopped").or_else(|| alert("pump-silent")) {
        return explain(alert, names);
    }
    match state.cooling {
        CoolingStatus::Blocked => match alert("icue-running") {
            Some(_) => Message::new(
                Mood::Warning,
                "iCUE is controlling your cooler",
                "Right-click the iCUE tray icon and choose Quit. This lets iCUE return control to your devices.",
            )
            .about("icue-running", Fix::None),
            None => Message::new(
                Mood::Warning,
                "Another program is controlling your cooler",
                "noCUE stays out of its way. Close that program to let noCUE take over.",
            ),
        },
        // It may well be there, and noCUE has a good reason to leave it to itself.
        CoolingStatus::Disconnected => match state.alerts.iter().find(|a| a.level == AlertLevel::Critical) {
            Some(alert) => explain(alert, names),
            None if state.devices.iter().any(|d| d.needs_consent) => Message::new(
                Mood::Notice,
                "Your cooler runs by itself",
                "noCUE has found it, but hasn't touched it yet. That's for you to decide.",
            )
            .about(CONSENT, Fix::None),
            None => match left_alone(state, names) {
                Some(cooler) => Message::new(
                    Mood::Notice,
                    "noCUE leaves your cooler alone",
                    "You asked for that, so it runs by itself or by another program. noCUE can't warn you if something is wrong with it.",
                )
                .about("", Fix::OpenDevice(cooler.into())),
                None => match state.strangers.iter().find(|s| s.kind == Some(DeviceKind::Cooler)) {
                    // Nothing is wrong with its cable.
                    Some(cooler) => Message::new(
                        Mood::Notice,
                        "noCUE can't control your cooler yet",
                        format!("It has found {}, which runs by itself. noCUE can't warn you if something is wrong with it.", cooler.name),
                    ),
                    #[cfg(target_os = "linux")]
                    None if coolant.is_none() && state.devices.is_empty() && state.strangers.is_empty() => {
                        Message::new(Mood::Notice, "No cooler found", "No Corsair devices detected. Linux monitoring is read-only.")
                    }
                    #[cfg(target_os = "linux")]
                    None if state.devices.iter().any(|d| d.id.starts_with("hwmon:")) => Message::new(
                        Mood::Notice,
                        "Read-only monitoring",
                        "Open Sensors for Linux kernel readings. noCUE does not control cooling.",
                    ),
                    #[cfg(target_os = "linux")]
                    None if !state.strangers.is_empty() && !hardware::has_cooler(state) => Message::new(
                        Mood::Notice,
                        "No cooler found",
                        "Linux monitoring is read-only. Open Devices to see what noCUE found.",
                    ),
                    // Not everybody has one.
                    None if !hardware::has_cooler(state) && state.devices.iter().any(|d| d.connected) => Message::new(
                        Mood::Notice,
                        "No cooler found",
                        "noCUE looks after your other devices. If this PC has a Corsair cooler, check its USB cable.",
                    ),
                    None => Message::new(
                        Mood::Warning,
                        "No cooler found",
                        "noCUE keeps looking. Check that the cooler's USB cable is plugged in.",
                    ),
                },
            },
        },
        // Everything runs at full speed for a reason that the service knows and this app may not.
        CoolingStatus::Critical
            if alert("coolant-critical").is_none()
                && let Some(alert) = state.alerts.iter().find(|a| a.level == AlertLevel::Critical) =>
        {
            explain(alert, names)
        }
        CoolingStatus::Critical => {
            let reading = coolant.map(|c| format!("It's at {}. ", degrees(c))).unwrap_or_default();
            Message::new(
                Mood::Critical,
                "The coolant is too hot",
                format!(
                    "{reading}The pump and fans stay at full speed until it drops below {}. If it keeps climbing, shut the PC down and check the cooler.",
                    degrees(limit - COOLED_DOWN)
                ),
            )
            .about("coolant-critical", Fix::None)
            .of(tripped, names)
        }
        CoolingStatus::Failsafe => {
            if let Some(reason) = alert("cooling-failsafe") {
                return explain(reason, names);
            }
            let (text, fix) = match coolant {
                None if !state.sensors.iter().any(|s| hardware::is_coolant(&s.id)) => {
                    ("Check the fan speeds and the sensors used by your profile.", Fix::OpenCooling)
                }
                None => ("The cooler isn't reporting the coolant temperature. Speeds go back to normal as soon as it does.", Fix::None),
                Some(_) => ("noCUE can't follow the current profile. Choose another one, or check its temperatures.", Fix::OpenCooling),
            };
            let message = Message::new(Mood::Warning, "Everything is at full speed, to be safe", text).about("cooling-failsafe", fix);
            message.of(alert("cooling-failsafe").and_then(|a| a.device_id.as_deref()), names)
        }
        CoolingStatus::Normal => {
            // The first of the most serious ones: `max_by_key` alone would pick the last.
            let worst = state.alerts.iter().rev().filter(|a| a.level != AlertLevel::Info).max_by_key(|a| a.level);
            match (worst, coolant) {
                (Some(alert), _) => explain(alert, names),
                (None, None) if !state.sensors.iter().any(|s| hardware::is_coolant(&s.id)) => {
                    Message::new(Mood::Good, "Everything's fine", "The fans are following your profile.")
                }
                (None, None) => {
                    Message::new(Mood::Notice, "Running, without a coolant reading", "The cooler isn't reporting the coolant temperature.")
                }
                (None, Some(now)) if now >= limit - NEARLY_TOO_HOT => Message::new(
                    Mood::Notice,
                    "Getting warm",
                    format!("The coolant is at {}. At {} the pump and fans go to full speed.", degrees(now), degrees(limit)),
                ),
                (None, Some(now)) => {
                    let what = if is_many { "The warmest coolant" } else { "The coolant" };
                    let text = format!("{what} is {} below its limit of {}.", units::difference(limit - now, fahrenheit), degrees(limit));
                    Message::new(Mood::Good, "Everything's fine", text)
                }
            }
        }
    }
}

/// A cooler that is there but that the user doesn't want noCUE to control.
fn left_alone<'a>(state: &'a SystemState, names: Names<'_>) -> Option<&'a str> {
    let is_forbidden = |id: &str| names.own.and_then(|own| own.get(id)).is_some_and(|own| own.control == Some(false));
    state.devices.iter().find(|d| d.connected && is_forbidden(&d.id)).map(|d| d.id.as_str())
}

/// What has to be seen on every page: that nothing works without the service, or that something can't wait.
pub fn banner(situation: Situation<'_>) -> Option<Message> {
    if let Some(message) = connection(situation.link) {
        return Some(message);
    }
    let critical = || situation.state.into_iter().flat_map(|s| &s.alerts).filter(|a| a.level == AlertLevel::Critical);
    let first = critical().next()?;
    // What the home page leads with says it best, unless that is about something else, such as iCUE.
    let headline = headline(situation);
    let message = if critical().any(|a| headline.is_about(a)) { headline } else { explain(first, situation.names) };
    // There is only room for the words.
    Some(Message { fix: Fix::None, ..message })
}

/// Whether the home page has more to say than that everything is fine.
pub fn needs_attention(state: &SystemState) -> bool {
    state.alerts.iter().any(|a| a.level != AlertLevel::Info) || state.devices.iter().any(|d| d.needs_consent)
}

/// What the home page leads with and what stands below it. Where it leads with a cooler that waits for an answer, that is the question itself.
pub fn on_home(situation: Situation<'_>) -> (Message, Vec<Message>) {
    let headline = headline(situation);
    if situation.link != Link::Connected {
        return (headline, Vec::new());
    }
    let mut others = others(situation, &headline);
    match others.iter().position(|m| m.code == CONSENT && headline.code == CONSENT) {
        Some(question) => (others.remove(question), others),
        None => (headline, others),
    }
}

/// Everything the headline doesn't already say: questions about new coolers, and then the alerts, worst first.
pub fn others(situation: Situation<'_>, headline: &Message) -> Vec<Message> {
    let Some(state) = situation.state else { return Vec::new() };
    let mut alerts: Vec<_> = state.alerts.iter().filter(|a| !headline.is_about(a)).collect();
    alerts.sort_by_key(|a| std::cmp::Reverse(a.level));
    // Nothing is asked while iCUE has everything: then there is nothing to decide.
    let new = state.devices.iter().filter(|d| d.needs_consent).map(|d| consent(&d.id, situation.names));
    new.chain(alerts.into_iter().map(|alert| explain(alert, situation.names))).collect()
}

/// Asks whether noCUE may control a cooler that nobody has tried with it.
pub fn consent(device: &str, names: Names<'_>) -> Message {
    let text = "Nobody has confirmed yet that noCUE works with this model, so it hasn't been touched and runs by itself. If you let noCUE \
                control it and anything goes wrong, noCUE hands it back at once. iCUE can also take it over again at any time.";
    Message {
        or: Fix::Forbid(device.into()),
        device: Some(device.into()),
        ..Message::new(Mood::Notice, format!("May noCUE control {}?", names.device(device)), text).about(CONSENT, Fix::Allow(device.into()))
    }
}

/// An alert in the app's own words. The window and the notifications use the same.
pub fn explain(alert: &Alert, names: Names<'_>) -> Message {
    let mood = match alert.level {
        AlertLevel::Critical => Mood::Critical,
        AlertLevel::Warning => Mood::Warning,
        AlertLevel::Info => Mood::Notice,
    };
    let (title, fix) = match (alert.code.as_str(), mood) {
        ("icue-running", _) => ("iCUE is running", Fix::None),
        ("duty-conflict", _) => ("Something else is changing the fan speeds", Fix::None),
        ("coolant-critical", _) => ("The coolant is too hot", Fix::None),
        ("coolant-elsewhere", _) => ("Another cooler is too hot", Fix::None),
        ("pump-stopped", _) => ("The pump may have stopped", Fix::None),
        ("pump-silent", _) => ("The pump's speed is unknown", Fix::None),
        ("cooling-failsafe", _) => ("Everything is at full speed, to be safe", Fix::OpenCooling),
        ("sensor-fallback", _) => ("A reading is missing", Fix::OpenCooling),
        ("sensor-failed", _) => ("Some sensors aren't answering", Fix::None),
        ("media-error", _) => ("The screen can't show its picture", Fix::OpenScreen),
        ("config-backup" | "config-invalid", _) => ("The settings file was damaged", Fix::SaveAgain),
        ("config-unavailable", _) => ("Settings can't be read", Fix::None),
        ("cooler-ignored", _) => ("The cooler doesn't follow noCUE", Fix::None),
        ("handback-pending", _) => ("Check the missing cooler", alert.device_id.clone().map_or(Fix::None, Fix::OpenDevice)),
        ("config-busy", _) => ("Settings are busy", Fix::None),
        ("release-failed", _) => ("Check the cooler", Fix::None),
        ("other-cooler", _) => ("Check the other cooler", Fix::None),
        (_, Mood::Critical) => ("Needs attention now", Fix::None),
        (_, Mood::Warning) => ("Needs attention", Fix::None),
        _ => ("Good to know", Fix::None),
    };
    // The service is brief about these two. Here is room to say what to do now.
    let text = match alert.code.as_str() {
        "pump-stopped" => {
            "The fans run at full speed, but without the pump your PC will overheat. Save your work, shut the PC down and check the pump."
        }
        "coolant-critical" => {
            "The pump and fans stay at full speed until it has cooled down. If it keeps climbing, shut the PC down and check the cooler."
        }
        _ => &alert.message,
    };
    Message::new(mood, title, text).about(&alert.code, fix).of(alert.device_id.as_deref(), names)
}

/// What to say when something critical is over. Only true while the service controls the cooler and has nothing to complain about.
pub fn relief(about: &Message, lasted: Duration) -> Message {
    let title = match about.code.as_str() {
        "pump-stopped" => "The pump is running again",
        "pump-silent" => "The pump's speed is known again",
        "coolant-critical" => "The coolant has cooled down",
        "cooling-failsafe" => "The fans follow your profile again",
        "cooler-ignored" => "The cooler follows noCUE again",
        "release-failed" => "The cooler is all right",
        "other-cooler" => "The other cooler is all right",
        _ => "A problem is over",
    };
    // The window shows only how things are now, so this may be all that is left of an early sign.
    let hint = if about.code == "pump-stopped" { " If this happens again, the pump may be failing." } else { "" };
    let text = format!("“{}” was over after {}.{hint}", about.title, units::duration(lasted));
    Message {
        device: about.device.clone(),
        whose: about.whose.clone(),
        ..Message::new(Mood::Good, with_name(about.whose.as_deref(), title), text).about(&about.code, Fix::None)
    }
}

/// Critical like a real one, because only those take the way that is to be tested.
pub fn test() -> Message {
    let text = "noCUE warns you like this when the cooler needs you. Click here to see that it leads back to noCUE.";
    Message::new(Mood::Critical, "This is only a test", text).about(TEST, Fix::None)
}

/// What becomes of the notifications that Windows is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(target_os = "linux", allow(dead_code, reason = "only Windows can turn them off"))]
pub enum Notifications {
    On,
    OffForApp,
    OffInWindows,
    OffByAdministrator,
    NotInStartMenu,
    Refused,
}

impl Notifications {
    #[cfg(test)]
    pub const ALL: [Self; 6] =
        [Self::On, Self::OffForApp, Self::OffInWindows, Self::OffByAdministrator, Self::NotInStartMenu, Self::Refused];

    /// For a bug report.
    pub fn brief(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::OffForApp => "turned off for noCUE",
            Self::OffInWindows => "turned off in Windows",
            Self::OffByAdministrator => "turned off by an administrator",
            Self::NotInStartMenu => "not available, because noCUE isn't in the start menu",
            #[cfg(windows)]
            Self::Refused => "refused by Windows",
            #[cfg(target_os = "linux")]
            Self::Refused => "not available on Linux",
        }
    }

    /// For whoever has just asked for a test.
    pub fn about_test(self) -> &'static str {
        match self {
            // Windows doesn't say whether it kept it quiet.
            Self::On => "Sent. Click the notification to see that it leads back here. If nothing popped up, Do not disturb may be on.",
            Self::OffForApp => {
                "Not shown: notifications are turned off for noCUE. Turn them on in Windows Settings, under System, Notifications."
            }
            Self::OffInWindows => {
                "Not shown: notifications are turned off in Windows. Turn them on in Windows Settings, under System, Notifications."
            }
            Self::OffByAdministrator => "Not shown: an administrator has turned off notifications on this PC.",
            Self::NotInStartMenu => {
                "Not shown: noCUE isn't in the start menu, and Windows needs it there. Installing noCUE again puts it back."
            }
            Self::Refused => "Not shown: Windows refused it. The reason is in the text that Copy diagnostics copies.",
        }
    }
}

#[cfg(test)]
mod tests {
    use nocue_core::{
        sensor::{SensorInfo, SensorKind},
        state::{DeviceState, Stranger},
    };

    use super::*;
    use crate::demo::service;

    fn state(cooling: CoolingStatus, coolant: Option<f64>, alerts: &[(&str, AlertLevel, &str)]) -> SystemState {
        SystemState {
            cooling,
            values: coolant.map(|c| (ids::COOLANT.to_string(), c)).into_iter().collect(),
            alerts: alerts.iter().map(|(code, level, text)| Alert::new(*code, *level, *text)).collect(),
            ..Default::default()
        }
    }

    fn situation(state: &SystemState) -> Situation<'_> {
        static CONFIG: std::sync::LazyLock<CoolingConfig> =
            std::sync::LazyLock::new(|| CoolingConfig { critical_coolant: 55.0, ..Default::default() });
        let names = Names { own: None, hardware: Some(state) };
        Situation { link: Link::Connected, state: Some(state), cooling: Some(&CONFIG), names, fahrenheit: false }
    }

    fn say(state: &SystemState) -> Message {
        headline(situation(state))
    }

    fn away(link: Link) -> Message {
        headline(Situation { link, state: None, cooling: None, names: Names::default(), fahrenheit: false })
    }

    /// Two coolers, and what each of them has to say.
    fn two(statuses: [CoolingStatus; 2], coolants: [f64; 2], alerts: Vec<Alert>) -> SystemState {
        let ids = ["hub:1", "hub:2"];
        SystemState {
            cooling: if statuses[1] == CoolingStatus::Normal { statuses[0] } else { statuses[1] },
            devices: ids
                .iter()
                .zip(statuses)
                .map(|(id, status)| DeviceState {
                    id: (*id).into(),
                    name: format!("Hub {}", &id[4..]),
                    cooling: Some(status),
                    ..service::device()
                })
                .collect(),
            sensors: ids.iter().map(|id| SensorInfo::new(hardware::coolant_id(id), "Coolant", SensorKind::Temperature)).collect(),
            values: ids.iter().zip(coolants).map(|(id, coolant)| (hardware::coolant_id(id), coolant)).collect(),
            alerts,
            ..Default::default()
        }
    }

    fn about(code: &str, device: &str) -> Alert {
        Alert { device_id: Some(device.into()), ..Alert::new(code, AlertLevel::Critical, "Look now.") }
    }

    #[test]
    fn of_several_coolers_the_one_in_trouble_is_named() {
        let fine = two([CoolingStatus::Normal; 2], [30.0, 33.0], vec![]);
        assert_eq!(say(&fine).text, "The warmest coolant is 22° below its limit of 55 °C.");

        let hot = two([CoolingStatus::Critical; 2], [30.0, 56.0], vec![about("coolant-critical", "hub:2")]);
        let message = say(&hot);
        assert_eq!(message.title, "Hub 2: The coolant is too hot");
        assert!(message.text.starts_with("It's at 56 °C.") && others(situation(&hot), &message).is_empty());

        // The same thing twice is two things.
        let both = two([CoolingStatus::Critical; 2], [30.0, 31.0], vec![about("pump-stopped", "hub:1"), about("pump-stopped", "hub:2")]);
        let message = say(&both);
        let other = others(situation(&both), &message);
        assert_eq!(
            (message.title.as_str(), other[0].title.as_str()),
            ("Hub 1: The pump may have stopped", "Hub 2: The pump may have stopped")
        );
        assert!(!message.is_same_as(&other[0]) && message.tag() != other[0].tag() && message.tag().len() < 64);
        assert!(!message.tag().contains("hub"), "an id can hold a serial number");
        assert_eq!(relief(&other[0], Duration::ZERO).title, "Hub 2: The pump is running again");
        assert!(relief(&other[0], Duration::ZERO).is_same_as(&other[0]));
    }

    #[test]
    fn one_cooler_needs_no_name() {
        let mut one = two([CoolingStatus::Critical; 2], [30.0, 31.0], vec![about("pump-stopped", "hub:1")]);
        one.devices.pop();
        assert_eq!(say(&one).title, "The pump may have stopped");
    }

    #[test]
    fn a_new_cooler_is_asked_about_and_not_missed() {
        let mut state = two([CoolingStatus::Disconnected; 2], [30.0, 30.0], vec![]);
        state.devices.truncate(1);
        state.devices[0].needs_consent = true;
        let message = say(&state);
        assert_eq!((message.mood, message.title.as_str()), (Mood::Notice, "Your cooler runs by itself"));
        let others = others(situation(&state), &message);
        let [question] = others.as_slice() else { panic!("{others:?}") };
        assert_eq!((&question.fix, &question.or), (&Fix::Allow("hub:1".into()), &Fix::Forbid("hub:1".into())));
        assert!(question.title == "May noCUE control Hub 1?" && question.text.contains("Nobody has confirmed yet"));
        assert!(needs_attention(&state));
        // On the page there is no need to say both.
        let (first, others) = on_home(situation(&state));
        assert_eq!((&first, others.len()), (question, 0));
    }

    /// It rests because it ignored full speed. The cable is not the problem.
    #[test]
    fn a_cooler_that_was_left_to_itself_is_not_simply_missing() {
        let message = say(&state(CoolingStatus::Disconnected, None, &[]));
        assert_eq!(message.title, "No cooler found");
        let alerts = [("sensor-failed", AlertLevel::Warning, "Sensors."), ("cooler-ignored", AlertLevel::Critical, "It rests.")];
        let state = state(CoolingStatus::Disconnected, None, &alerts);
        let message = say(&state);
        assert_eq!((message.code.as_str(), message.mood), ("cooler-ignored", Mood::Critical));
        assert_eq!(others(situation(&state), &message).len(), 1);
    }

    /// Such as a PC in which only the memory is from Corsair.
    #[test]
    fn a_pc_without_a_cooler_misses_nothing() {
        let found = |kind, connected| DeviceState { kind, connected, cooling: None, ..service::device() };
        let of = |devices| SystemState { devices, ..state(CoolingStatus::Disconnected, None, &[]) };
        let message = say(&of(vec![found(DeviceKind::Lights, true)]));
        assert_eq!((message.mood, message.title.as_str()), (Mood::Notice, "No cooler found"));
        assert!(message.text.starts_with("noCUE looks after your other devices."));
        let missing = say(&of(vec![found(DeviceKind::Lights, true), found(DeviceKind::Cooler, false)]));
        assert_eq!(missing.mood, Mood::Warning, "it ought to be there");
    }

    #[test]
    fn a_healthy_cooler_is_simply_fine() {
        let message = say(&state(CoolingStatus::Normal, Some(32.0), &[]));
        assert_eq!(message, Message::new(Mood::Good, "Everything's fine", "The coolant is 23° below its limit of 55 °C."));
    }

    #[test]
    fn warm_coolant_is_mentioned_before_it_is_a_problem() {
        assert_eq!(say(&state(CoolingStatus::Normal, Some(51.0), &[])).mood, Mood::Notice);
    }

    #[test]
    fn every_status_has_an_answer() {
        for (status, mood, fix) in [
            (CoolingStatus::Critical, Mood::Critical, Fix::None),
            (CoolingStatus::Failsafe, Mood::Warning, Fix::OpenCooling),
            (CoolingStatus::Disconnected, Mood::Warning, Fix::None),
            (CoolingStatus::Blocked, Mood::Warning, Fix::None),
        ] {
            let message = say(&state(status, Some(32.0), &[]));
            assert_eq!((message.mood, message.fix), (mood, fix), "{status:?}");
            assert!(!message.title.is_empty() && !message.text.is_empty());
        }
    }

    #[test]
    fn icue_has_quit_instructions_and_no_force_close_button() {
        let state = state(CoolingStatus::Blocked, None, &[("icue-running", AlertLevel::Warning, "Close it.")]);
        let message = say(&state);
        assert_eq!(message.fix, Fix::None);
        assert!(others(situation(&state), &message).is_empty());
    }

    /// The service runs everything at full speed for this too, but nothing has got too hot.
    #[test]
    fn a_pump_that_says_nothing_is_not_mistaken_for_coolant_that_is_too_hot() {
        let text = "The pump does not say how fast it runs, so everything runs at full speed. Check that it runs.";
        let silent = ("pump-silent", AlertLevel::Critical, text);
        let message = say(&state(CoolingStatus::Critical, Some(32.0), &[silent]));
        assert_eq!((message.title.as_str(), message.text.as_str(), message.mood), ("The pump's speed is unknown", text, Mood::Critical));
        // It leads like a stopped one, but that would be the worse of the two.
        let hot = ("coolant-critical", AlertLevel::Critical, "Hot.");
        assert_eq!(say(&state(CoolingStatus::Critical, Some(56.0), &[hot, silent])).code, "pump-silent");
        let stopped = ("pump-stopped", AlertLevel::Critical, "Pump.");
        assert_eq!(say(&state(CoolingStatus::Critical, Some(56.0), &[silent, hot, stopped])).code, "pump-stopped");
        // Nor is anything that a newer service has to say.
        let new = state(CoolingStatus::Critical, Some(32.0), &[("new", AlertLevel::Critical, "The radiator has left.")]);
        assert_eq!((say(&new).title.as_str(), say(&new).text.as_str()), ("Needs attention now", "The radiator has left."));
    }

    #[test]
    fn a_cooler_that_nocue_does_not_know_is_not_a_loose_cable() {
        let mut state = state(CoolingStatus::Disconnected, None, &[]);
        state.strangers.push(Stranger { kind: Some(DeviceKind::Keyboard), name: "K70 RGB".into() });
        assert_eq!(say(&state).title, "No cooler found");
        state.strangers.push(Stranger { kind: Some(DeviceKind::Cooler), name: "H80i GT".into() });
        let message = say(&state);
        assert_eq!((message.title.as_str(), message.mood), ("noCUE can't control your cooler yet", Mood::Notice));
        assert!(message.text.contains("H80i GT") && !message.text.contains("cable"), "{}", message.text);
    }

    #[test]
    fn a_stopped_pump_leads_even_when_the_coolant_is_too_hot_as_well() {
        let state = state(
            CoolingStatus::Critical,
            Some(56.0),
            &[("coolant-critical", AlertLevel::Critical, "Hot."), ("pump-stopped", AlertLevel::Critical, "Pump.")],
        );
        let message = say(&state);
        assert_eq!((message.code.as_str(), message.mood), ("pump-stopped", Mood::Critical));
        assert!(message.text.contains("shut the PC down"));
        assert_eq!(others(situation(&state), &message).iter().map(|m| m.code.as_str()).collect::<Vec<_>>(), ["coolant-critical"]);
    }

    #[test]
    fn the_worst_alert_leads_and_the_rest_follow() {
        let state = state(
            CoolingStatus::Normal,
            Some(32.0),
            &[
                ("tip", AlertLevel::Info, "A tip."),
                ("media-error", AlertLevel::Warning, "Picture."),
                ("release-failed", AlertLevel::Critical, "Look now."),
                ("sensor-failed", AlertLevel::Warning, "Sensors."),
            ],
        );
        let message = say(&state);
        assert_eq!((message.mood, message.text.as_str()), (Mood::Critical, "Look now."));
        let codes: Vec<_> = others(situation(&state), &message).into_iter().map(|m| m.code).collect();
        assert_eq!(codes, ["media-error", "sensor-failed", "tip"]);
    }

    #[test]
    fn of_two_equal_alerts_the_first_leads() {
        let alerts = [("media-error", AlertLevel::Warning, "1"), ("sensor-failed", AlertLevel::Warning, "2")];
        assert_eq!(say(&state(CoolingStatus::Normal, Some(32.0), &alerts)).text, "1");
    }

    #[test]
    fn an_unknown_alert_still_shows_its_message_and_a_tip_is_no_worry() {
        let message = say(&state(CoolingStatus::Normal, Some(32.0), &[("something-new", AlertLevel::Warning, "Something new happened.")]));
        assert_eq!((message.title.as_str(), message.text.as_str()), ("Needs attention", "Something new happened."));
        assert_eq!(say(&state(CoolingStatus::Normal, Some(32.0), &[("tip", AlertLevel::Info, "A tip.")])).mood, Mood::Good);
    }

    /// On the other pages there is only this to see it by.
    #[test]
    fn a_critical_alert_is_on_every_page_and_nothing_less_is() {
        let banner = |state: &SystemState| banner(situation(state));
        let warning = ("media-error", AlertLevel::Warning, "Picture.");
        assert_eq!(banner(&state(CoolingStatus::Normal, Some(32.0), &[warning])), None);
        let hot = state(CoolingStatus::Critical, Some(56.0), &[warning, ("coolant-critical", AlertLevel::Critical, "Hot.")]);
        assert!(banner(&hot).is_some_and(|m| m.text.starts_with("It's at 56 °C.") && m.mood == Mood::Critical));
        // The home page leads with iCUE then, because that has a button.
        let alerts = [("icue-running", AlertLevel::Warning, "Close it."), ("release-failed", AlertLevel::Critical, "Look now.")];
        let blocked = state(CoolingStatus::Blocked, None, &alerts);
        assert_eq!(say(&blocked).code, "icue-running");
        assert!(banner(&blocked).is_some_and(|m| m.text == "Look now."));
        // There is no room for a button.
        let failsafe = state(CoolingStatus::Failsafe, Some(32.0), &[("cooling-failsafe", AlertLevel::Critical, "Profile.")]);
        assert_eq!((say(&failsafe).fix, banner(&failsafe).map(|m| m.fix)), (Fix::OpenCooling, Some(Fix::None)));
    }

    #[test]
    fn a_critical_alert_that_is_over_leaves_a_calm_word() {
        let codes =
            ["pump-stopped", "pump-silent", "coolant-critical", "cooling-failsafe", "cooler-ignored", "release-failed", "other-cooler"];
        for code in codes.into_iter().chain(["new"]) {
            let about = explain(&Alert::new(code, AlertLevel::Critical, "Look now."), Names::default());
            let message = relief(&about, Duration::from_secs(200));
            assert_eq!((message.mood, message.code.as_str(), &message.fix), (Mood::Good, code, &Fix::None));
            assert!(message.title != about.title && message.text.contains(&about.title), "{message:?}");
            assert!(message.text.contains("3 minutes"), "{message:?}");
        }
    }

    #[test]
    fn a_test_says_that_it_is_one_and_what_became_of_it() {
        let test = test();
        assert!(test.mood == Mood::Critical && test.title.contains("only a test"));
        for one in Notifications::ALL {
            assert_eq!(one.about_test().starts_with("Not shown: "), one != Notifications::On, "{one:?}");
            assert!(
                Notifications::ALL.iter().filter(|other| other.about_test() == one.about_test() || other.brief() == one.brief()).count()
                    == 1
            );
        }
    }

    #[test]
    fn losing_the_service_is_explained_in_plain_words() {
        for link in [Link::Connecting, Link::Reconnecting, Link::Unreachable, Link::WrongVersion] {
            let message = away(link);
            assert!(!message.text.is_empty() && !message.text.contains("pipe"), "{link:?}");
        }
        assert_eq!(away(Link::Reconnecting).text.contains("restarting"), cfg!(windows), "nobody does that on Linux");
        assert_eq!(away(Link::Connected).mood, Mood::Busy);
    }

    #[test]
    fn no_coolant_reading_is_never_called_fine() {
        let mut air = state(CoolingStatus::Normal, None, &[]);
        assert_eq!(say(&air).mood, Mood::Good);
        air.sensors.push(SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Temperature));
        assert_eq!(say(&air).mood, Mood::Notice);
    }

    #[test]
    fn pending_handback_links_to_the_missing_device() {
        let mut offline = state(CoolingStatus::Disconnected, None, &[]);
        offline.alerts.push(about("handback-pending", "commander-pro:0123"));
        let message = say(&offline);
        assert_eq!(message.fix, Fix::OpenDevice("commander-pro:0123".into()));
        assert!(!message.title.contains("0123"));
        assert!(message.whose.is_some());
    }

    #[test]
    fn missing_speed_on_an_air_cooled_pc_keeps_the_reason_from_the_service() {
        let text = "Check the fan speed signal.";
        let failure = state(CoolingStatus::Failsafe, None, &[("cooling-failsafe", AlertLevel::Warning, text)]);
        assert_eq!(say(&failure).text, text);
        let fallback = state(CoolingStatus::Normal, None, &[("sensor-fallback", AlertLevel::Warning, text)]);
        assert_eq!(say(&fallback).title, "A reading is missing");
    }
}
