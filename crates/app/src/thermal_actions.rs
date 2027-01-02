// SPDX-License-Identifier: GPL-3.0-or-later
//! A user can arm a single action for this run of the app. Never put the rule in settings,
//! backups, scenes, or the service. Only reports from the verified subscription count.
#[cfg_attr(target_os = "linux", path = "thermal_actions/unavailable.rs")]
mod action;
mod gate;
#[cfg(test)]
mod tests;

use std::time::Duration;

use nocue_core::{
    ipc::ServiceEvent,
    sensor::{SensorKind, ids},
    state::{CoolingStatus, SystemState},
};
use nocue_window::{Choice, Page, SettingsData};

use crate::{
    app::{App, Core},
    desktop::WindowId,
    logic::{session::Link, units},
    pages::cooling::number,
    rows::{Rows, choice},
    runtime,
    shell::{Body, Question},
};
use action::Action;
use gate::{Gate, Step};

const INTERRUPTED: &str = "Temperature monitoring was interrupted. The action is off.";
const CANCELLED: &str = "Cancelled. The action is off.";
const NOT_SHOWN: &str = "Could not show a warning. The action is off.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Coolant,
    Cpu,
    Gpu,
    Hottest,
}

const SOURCES: [Source; 4] = [Source::Coolant, Source::Cpu, Source::Gpu, Source::Hottest];

impl Source {
    fn id(self) -> &'static str {
        match self {
            Self::Coolant => ids::COOLANT,
            Self::Cpu => ids::CPU_TEMPERATURE,
            Self::Gpu => ids::GPU_TEMPERATURE,
            Self::Hottest => ids::CPU_GPU_TEMPERATURE,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Coolant => "Coolant",
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Hottest => "Hotter of CPU and GPU",
        }
    }

    fn bounds(self) -> (i32, i32, f64) {
        match self {
            Self::Coolant => (35, 65, 50.0),
            Self::Cpu => (60, 110, 95.0),
            Self::Gpu | Self::Hottest => (60, 110, 90.0),
        }
    }

    fn read(self, state: &SystemState) -> Option<f64> {
        if state.cooling == CoolingStatus::Blocked || (self == Self::Coolant && state.cooling == CoolingStatus::Disconnected) {
            return None;
        }
        let mut sources = state.sensors.iter().filter(|sensor| sensor.id == self.id());
        if sources.next()?.kind != SensorKind::Temperature || sources.next().is_some() {
            return None;
        }
        state.values.get(self.id()).copied().filter(|&v| v > 0.0 && v <= 125.0)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Rule {
    source: Source,
    limit: f64,
}

impl Default for Rule {
    fn default() -> Self {
        Self { source: Source::Coolant, limit: Source::Coolant.bounds().2 }
    }
}

#[derive(Default)]
pub(crate) struct Thermal {
    pub enabled: bool,
    connection: u64,
    choosing: bool,
    rule: Rule,
    action: Option<Action>,
    gate: Gate,
    last: Option<Duration>,
    /// A steady stream of hot readings must not extend the wait for a native window.
    show_by: Option<Duration>,
    requested: bool,
    due: bool,
    result: String,
}

impl Thermal {
    fn editable(&self) -> bool {
        self.enabled && !self.choosing && self.action.is_none()
    }

    #[cfg(windows)]
    pub fn armed(&self) -> bool {
        self.action.is_some()
    }

    pub fn warning(&self) -> bool {
        self.gate.warning()
    }

    pub fn wake(&self) -> Option<Duration> {
        self.action.as_ref()?;
        let stale = self.last?.saturating_add(gate::STALE);
        Some(self.show_by.map_or(stale, |deadline| deadline.min(stale)))
    }

    pub fn choose(&mut self, id: &str) {
        if self.editable()
            && let Some(source) = SOURCES.into_iter().find(|s| s.id() == id)
            && self.rule.source != source
        {
            self.rule = Rule { source, limit: source.bounds().2 };
            self.result.clear();
        }
    }

    pub fn limit(&mut self, value: i32, fahrenheit: bool) {
        if self.editable() {
            let (min, max, _) = self.rule.source.bounds();
            self.rule.limit = units::to_celsius(f64::from(value), fahrenheit).clamp(min.into(), max.into());
            self.result.clear();
        }
    }

    fn current(&self, core: &Core) -> Option<f64> {
        if !self.enabled || core.session.link() != Link::Connected || core.now().checked_sub(self.last?)? >= gate::STALE {
            return None;
        }
        self.rule.source.read(core.session.state()?)
    }

    fn ready(&self, core: &Core) -> bool {
        self.editable() && !reserved(core) && self.current(core).is_some_and(|v| v < self.rule.limit)
    }
}

fn reserved(core: &Core) -> bool {
    crate::firmware::install_block(core).is_some() || core.updates.starting_setup || core.backups.writing()
}

pub fn show(core: &Core, data: &SettingsData, sources: &mut Rows<Choice>) {
    let thermal = &core.thermal;
    let Rule { source, limit } = thermal.rule;
    let fahrenheit = core.session.fahrenheit();
    let display = |c| units::from_celsius(c, fahrenheit).round() as i32;
    let (min, max, _) = source.bounds();
    data.set_thermal_sources(sources.choices(
        SOURCES.map(|s| match s {
            Source::Hottest => choice(s.id(), "CPU/GPU", s.name()),
            _ => choice(s.id(), s.name(), ""),
        }),
        source.id(),
    ));
    data.set_thermal_limit(number(display(limit), display(min.into()), display(max.into()), units::symbol(fahrenheit)));
    data.set_thermal_edit(thermal.editable());
    data.set_thermal_armed(thermal.action.is_some());
    data.set_thermal_ready(thermal.ready(core));
    let reading = match thermal.current(core) {
        Some(v) if source == Source::Hottest => format!("Hotter of CPU and GPU. {} now.", units::temperature(v, fahrenheit, 1)),
        Some(v) => format!("{} now. Arm only below the limit.", units::temperature(v, fahrenheit, 1)),
        None if !thermal.enabled => "Use the installed release without administrator rights.".into(),
        None => "No live reading. Choose an available sensor.".into(),
    };
    data.set_thermal_reading(reading);
    let status = if let Some(action) = &thermal.action {
        format!("Armed. {} once. Keep noCUE running.", action.label())
    } else if thermal.choosing {
        "Checking the chosen application…".into()
    } else if thermal.enabled && thermal.current(core).is_some() && reserved(core) {
        "Finish updates or backup transfers before arming.".into()
    } else if !thermal.result.is_empty() {
        thermal.result.clone()
    } else {
        "Off. Choose a local app or a Windows shutdown. You will confirm first.".into()
    };
    data.set_thermal_status(status);
}

pub fn arm(app: &mut App, owner: Option<WindowId>, shutdown: bool) {
    if !app.core.thermal.ready(&app.core) {
        return;
    }
    if shutdown {
        confirm(app, Action::Shutdown);
    } else {
        app.core.thermal.choosing = true;
        app.core.mail.run(
            move || Action::choose(owner),
            |app, result| {
                app.core.thermal.choosing = false;
                match result {
                    Ok(Some(action)) => confirm(app, action),
                    Ok(None) => {}
                    Err(problem) => app.complain(problem),
                }
            },
        );
    }
}

fn confirm(app: &mut App, action: Action) {
    let thermal = &app.core.thermal;
    if !thermal.ready(&app.core) {
        return;
    }
    let Some(open) = &mut app.open else { return };
    if open.shell.page != Page::Settings || open.shell.question().is_some() {
        return;
    }
    let rule = thermal.rule;
    let connection = thermal.connection;
    let temperature = units::temperature(rule.limit, app.core.session.fahrenheit(), 1);
    open.shell.ask(Question {
        title: "Arm a high temperature action?".into(),
        text: format!(
            "{}\n\nIf {} stays at or above {} for 10 seconds, you get 30 seconds to cancel. \
             The warning must be in front when time runs out. Quitting noCUE or losing the reading cancels the action.",
            action.explanation(),
            rule.source.name(),
            temperature
        ),
        accept: "Arm once",
        body: Body::Name {
            label: "Type ARM to confirm",
            value: String::new(),
            problem: Box::new(|value| (value != "ARM").then_some("Enter ARM in capitals.")),
        },
        then: Box::new(move |app, body| {
            if matches!(body, Body::Name { value, .. } if value == "ARM")
                && app.core.thermal.rule == rule
                && app.core.thermal.connection == connection
                && app.core.thermal.ready(&app.core)
            {
                app.core.thermal.action = Some(action);
                app.core.thermal.result.clear();
            } else {
                app.complain("The reading or settings changed. Check them and try again.");
            }
        }),
    });
}

pub fn receive(app: &mut App, event: &ServiceEvent, received: Duration) {
    let now = app.core.now();
    let thermal = &mut app.core.thermal;
    if !thermal.enabled {
        return;
    }
    let state = match event {
        ServiceEvent::State(state) => state,
        ServiceEvent::Key(_) | ServiceEvent::Config(_) => return,
        _ => {
            thermal.connection = thermal.connection.wrapping_add(1);
            thermal.last = None;
            disarm(app, INTERRUPTED);
            return;
        }
    };
    thermal.last = Some(received);
    if thermal.action.is_none() {
        return;
    }
    let Some(value) = thermal.rule.source.read(state) else {
        disarm(app, INTERRUPTED);
        return;
    };
    match thermal.gate.sample(received, now, value >= thermal.rule.limit) {
        Step::Cancel => {
            let reason = if value < thermal.rule.limit { "The temperature fell. The action is off." } else { INTERRUPTED };
            disarm(app, reason);
        }
        Step::Raise => {
            thermal.show_by = Some(now.saturating_add(gate::STALE));
            runtime::warn_about_heat();
        }
        Step::Wait => {}
        Step::Due => thermal.due = true,
    }
}

/// The event loop has requested activation. GPUI may still be waiting for the native
/// window to appear or finish restoring. Only a visibility report starts the clock.
pub fn present(app: &mut App) {
    if app.core.thermal.show_by.is_some() {
        app.core.thermal.requested = true;
    }
}

pub fn unavailable(app: &mut App) {
    if app.core.thermal.warning() {
        disarm(app, NOT_SHOWN);
    }
}

fn show_warning(app: &mut App, now: Duration, deadline: Duration) {
    if now >= deadline {
        return unavailable(app);
    }
    if !app.core.thermal.requested {
        return;
    }
    let Some(open) = &app.open else { return unavailable(app) };
    if !open.window.is_visible() || open.window.is_minimized() {
        return;
    }
    if !app.core.thermal.gate.shown(now) {
        return unavailable(app);
    }
    app.core.thermal.show_by = None;
    app.core.thermal.requested = false;
    // Refusing the old question also releases any import review it owns.
    app.refuse_question();
    let Some(open) = &mut app.open else { return unavailable(app) };
    let mut question = Question::new("High temperature", "", "Cancel action", cancel);
    question.body = Body::Countdown;
    open.shell.ask(question);
    #[cfg(windows)]
    if open.window.hwnd() != 0 {
        let id = WindowId(open.window.hwnd());
        if !id.in_front() {
            id.flash_warning();
        }
    }
    if let Some(action) = &app.core.thermal.action {
        let text = format!("{} in 30 seconds if the warning is in front. Open noCUE to cancel.", action.label());
        app.core.thermal_notice(Some(("High temperature", text)));
    }
}

fn take_action(app: &mut App, result: &str) -> Option<Action> {
    let thermal = &mut app.core.thermal;
    let action = thermal.action.take()?;
    let shown = thermal.gate.warning() && thermal.show_by.is_none();
    thermal.result = result.into();
    thermal.gate = Gate::default();
    thermal.show_by = None;
    thermal.requested = false;
    thermal.due = false;
    if shown {
        app.core.thermal_notice(None);
    }
    if let Some(open) = &mut app.open
        && open.shell.question().is_some_and(|q| matches!(q.body, Body::Countdown))
    {
        open.shell.answered();
        open.shell.tell(result, app.core.now());
    }
    Some(action)
}

/// Automatic disarms must be visible even after a disconnect while the app is in the tray.
fn disarm(app: &mut App, result: &str) {
    if take_action(app, result).is_some() {
        app.complain(result);
        app.core.thermal_notice(Some(("High temperature action is off", format!("{result} Open Settings to arm it again."))));
    }
}

pub fn cancel(app: &mut App) {
    take_action(app, CANCELLED);
}

pub fn poll(app: &mut App) {
    let focused = app.core.thermal.due && runtime::foreground(app) == Some(true);
    poll_with(app, focused, |app, action, expires| {
        app.core.mail.run(
            move || action.run(expires),
            |app, result| {
                if app.core.thermal.action.is_none() {
                    app.core.thermal.result = result.as_ref().unwrap_or_else(|message| message).clone();
                }
                match result {
                    Ok(message) => {
                        if let Some(open) = &mut app.open {
                            open.shell.tell(message, app.core.now());
                        }
                    }
                    Err(problem) => {
                        app.core.thermal_notice(Some(("High temperature action failed", problem.clone())));
                        app.complain(problem);
                    }
                }
            },
        );
    });
}

fn poll_with(app: &mut App, focused: bool, run: impl FnOnce(&mut App, Action, Duration)) {
    let thermal = &app.core.thermal;
    if thermal.action.is_none() {
        return;
    }
    let now = app.core.now();
    let Some(value) = thermal.current(&app.core) else {
        disarm(app, INTERRUPTED);
        return;
    };
    if reserved(&app.core) {
        disarm(app, "An update or transfer is in progress. The action is off.");
        return;
    }
    if let Some(deadline) = thermal.show_by {
        show_warning(app, now, deadline);
    }
    let thermal = &app.core.thermal;
    let Some(action) = &thermal.action else { return };
    let Some(left) = thermal.gate.remaining(now) else { return };
    if app.quitting() {
        return cancel(app);
    }
    let Some(open) = &mut app.open else { return unavailable(app) };
    let visible = open.window.is_visible() && !open.window.is_minimized();
    let Some(dialog) = open.shell.question().filter(|q| matches!(q.body, Body::Countdown) && visible) else {
        return unavailable(app);
    };
    dialog.title = format!("High temperature · {left} s");
    dialog.text = format!(
        "{} is at {}. {} in {left} seconds.\n\nPress Escape or Cancel action to stop this.",
        thermal.rule.source.name(),
        units::temperature(value, app.core.session.fahrenheit(), 1),
        action.label()
    );
    if !thermal.due {
        return;
    }
    if !focused {
        return disarm(app, "The warning was not in front. The action is off.");
    }
    if app.is_saving() {
        return disarm(app, "A save was in progress. The action is off.");
    }
    let Some(expires) = thermal.gate.expires() else {
        disarm(app, INTERRUPTED);
        return;
    };
    let Some(action) = take_action(app, "Requesting the action…") else { return };
    run(app, action, expires);
}
