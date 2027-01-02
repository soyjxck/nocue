// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenes: one click switches to another, and each has a page that says what is different in it and what brings it up by itself.

mod settings;

use nocue_core::{
    config::EffectKind,
    scene::{Cue, MAX_CUES, Scene},
    sensor::{SensorKind, ids},
};
use nocue_window::{Choice, CueRow, MainWindow, Number, Page, SceneData, SceneRow};

use super::sensors::{self, Reader};
use crate::{
    app::{App, Core, Cx},
    logic::{
        profiles,
        scenes::{self, says},
        session::{Pace, Session, Whose},
        units,
    },
    rows::{Rows, choice, index},
    shell::{Body, Question},
};

/// What a new time of day starts out with.
const EVENING: u16 = 22 * 60;
const MORNING: u16 = 7 * 60;

/// Reusing a deleted id would give a new scene the old scene's keys.
fn free_scene_id(core: &Core) -> String {
    let session = &core.session;
    let keys = core.keys.user.as_ref().and_then(|u| u.hands().ok()).map(|hands| hands.jobs());
    let taken = |id: &String| {
        session.scene(id).is_some() || session.scene_id_reserved(id) || keys.as_ref().is_some_and(|k| k.scenes.contains_key(id))
    };
    let proposed = scenes::free_id(session.scenes());
    if !taken(&proposed) {
        return proposed;
    }
    (1u64..).map(|i| format!("scene-{i}")).find(|id| !taken(id)).unwrap_or(proposed)
}

#[derive(Default)]
pub struct ScenesPage {
    /// The one whose page is open, and the one that was open last.
    open: Option<String>,
    last: Option<String>,
    list: (Rows<SceneRow>, Rows<Choice>),
    profiles: Rows<Choice>,
    cues: Rows<CueRow>,
    sensors: Rows<Choice>,
    settings: settings::SceneSettings,
}

impl ScenesPage {
    // What the user does

    /// Everything as usual, if the id is empty.
    pub fn choose(&mut self, cx: &mut Cx<'_>, id: &str) {
        cx.core.session.choose_scene(Some(id).filter(|id| !id.is_empty()));
    }

    pub fn open(&mut self, id: &str) {
        self.open = Some(id.into());
        self.last = Some(id.into());
    }

    pub fn back(&mut self) {
        self.open = None;
    }

    pub fn create(&mut self, cx: &mut Cx<'_>) {
        if !has_room(cx) {
            return;
        }
        let name = scenes::free_name(cx.core.session.scenes(), "My scene");
        ask_for_name(
            cx,
            "New scene",
            "It starts out with nothing different. You say what is, and when it comes up.",
            "Create",
            name,
            None,
            {
                |app, name| {
                    let id = free_scene_id(&app.core);
                    let scene = Scene { id: id.clone(), name, ..Default::default() };
                    app.change_scenes(move |all| all.push(scene));
                    app.scenes(|page, _| page.open(&id));
                }
            },
        );
    }

    /// A scene to begin with, for whoever has none yet.
    pub fn add_idea(&mut self, cx: &mut Cx<'_>, idea: &str) {
        if !has_room(cx) {
            return;
        }
        let id = free_scene_id(cx.core);
        let (now, session) = (cx.now(), &mut cx.core.session);
        let Some(mut scene) = scenes::idea(idea, session.usual_lighting(), session.screen_of(None)) else { return };
        (scene.id, scene.name) = (id, scenes::free_name(session.scenes(), &scene.name));
        self.open(&scene.id);
        session.change_scenes(Pace::Click, now, |all| all.push(scene));
        if idea == scenes::FOR_A_PROGRAM {
            self.add_program(cx);
        }
    }

    /// With everything that is different in it, but not with what brings it up: otherwise both would always be on.
    pub fn copy(&mut self, cx: &mut Cx<'_>) {
        let Some(scene) = self.opened(&cx.core.session).cloned().filter(|_| has_room(cx)) else { return };
        let all = cx.core.session.scenes();
        let copy =
            Scene { id: free_scene_id(cx.core), name: scenes::free_name(all, &format!("{} copy", scene.name)), cues: Vec::new(), ..scene };
        self.open(&copy.id);
        let now = cx.now();
        cx.core.session.change_scenes(Pace::Click, now, |all| all.push(copy));
    }

    pub fn rename(&mut self, cx: &mut Cx<'_>) {
        let Some(scene) = self.opened(&cx.core.session) else { return };
        let (id, name) = (scene.id.clone(), scene.name.clone());
        ask_for_name(cx, &format!("Rename {name}"), "", "Rename", name, Some(id.clone()), move |app, name| {
            app.change_scenes(move |all| {
                if let Some(scene) = all.iter_mut().find(|s| s.id == id) {
                    scene.name = name;
                }
            });
        });
    }

    pub fn delete(&mut self, cx: &mut Cx<'_>) {
        let Some(scene) = self.opened(&cx.core.session) else { return };
        let id = scene.id.clone();
        let text = "Everything that is different in it goes too. You can still undo this while the window is open.";
        cx.shell.ask(Question::new(format!("Delete {}?", scene.name), text, "Delete", move |app| {
            let now = app.core.now();
            app.core.session.delete_scene(&id, now);
            app.scenes(|page, _| page.back());
        }));
    }

    pub fn choose_profile(&mut self, cx: &mut Cx<'_>, id: &str) {
        let id = Some(id.to_string()).filter(|id| !id.is_empty());
        self.change(cx, Pace::Click, |scene| scene.profile_id = id);
    }

    /// The same as usual again.
    pub fn leave(&mut self, cx: &mut Cx<'_>, page: Page) {
        self.change(cx, Pace::Click, |scene| leave(scene, page));
    }

    pub fn forget_options(&mut self, cx: &mut Cx<'_>) {
        self.change(cx, Pace::Click, |scene| scene.options.clear());
    }

    pub fn add_cue(&mut self, cx: &mut Cx<'_>, cue: Cue) {
        self.change(cx, Pace::Click, |scene| {
            if scene.cues.len() < MAX_CUES {
                scene.cues.push(cue);
            }
        });
    }

    pub fn add_time(&mut self, cx: &mut Cx<'_>) {
        let Some(scene) = self.opened(&cx.core.session) else { return };
        let times = (0..24 * 4).map(|step| (EVENING + step * 15) % (24 * 60));
        if let Some(from) = times.filter(|from| *from != MORNING).find(|&from| !scene.cues.contains(&Cue::Daily { from, until: MORNING })) {
            self.add_cue(cx, Cue::Daily { from, until: MORNING });
        }
    }

    pub fn require_all(&mut self, cx: &mut Cx<'_>, all: bool) {
        self.change(cx, Pace::Click, |scene| scene.require_all = all);
    }

    pub fn toggle_day(&mut self, cx: &mut Cx<'_>, place: Option<usize>, bit: i32) {
        let Ok(bit) = u8::try_from(bit) else { return };
        if !bit.is_power_of_two() || bit > 64 {
            return;
        }
        self.change(cx, Pace::Click, |scene| {
            let Some(cue) = place.and_then(|i| scene.cues.get_mut(i)) else { return };
            let (from, until, days) = match *cue {
                Cue::Daily { from, until } => (from, until, 127),
                Cue::Weekly { from, until, days } => (from, until, days),
                _ => return,
            };
            let days = days ^ bit;
            match days {
                0 => {}
                127 => *cue = Cue::Daily { from, until },
                _ => *cue = Cue::Weekly { from, until, days },
            }
        });
    }

    pub fn add_sensor(&mut self, cx: &mut Cx<'_>) {
        let session = &cx.core.session;
        let Some(scene) = self.opened(session) else { return };
        let mut available = sensors::list(session, |_| true, "", Reader::Other);
        let first = available.first().map(|entry| entry.id.clone());
        let unused = available
            .drain(..)
            .find(|entry| !scene.cues.iter().any(|cue| matches!(cue, Cue::Sensor { id, .. } if id == entry.id.as_str())));
        if let Some(id) = unused.map(|entry| entry.id).or(first)
            && let Some(mut cue) = new_sensor(session, &id)
        {
            if scene.cues.contains(&cue)
                && let Cue::Sensor { above, .. } = &mut cue
            {
                *above = !*above;
            }
            self.add_cue(cx, cue);
        } else {
            cx.shell.complain("No sensors are available right now.");
        }
    }

    pub fn choose_sensor(&mut self, cx: &mut Cx<'_>, place: Option<usize>, id: &str) {
        let Some(new) = new_sensor(&cx.core.session, id) else { return };
        self.change(cx, Pace::Click, |scene| {
            if let Some(cue @ Cue::Sensor { .. }) = place.and_then(|i| scene.cues.get_mut(i))
                && !matches!(cue, Cue::Sensor { id: current, .. } if current == id)
            {
                *cue = new;
            }
        });
    }

    pub fn set_above(&mut self, cx: &mut Cx<'_>, place: Option<usize>, value: bool) {
        self.change(cx, Pace::Click, |scene| {
            if let Some(Cue::Sensor { above, .. }) = place.and_then(|i| scene.cues.get_mut(i)) {
                *above = value;
            }
        });
    }

    pub fn set_threshold(&mut self, cx: &mut Cx<'_>, place: Option<usize>, value: i32, gap: bool) {
        let session = &cx.core.session;
        let Some(Cue::Sensor { id, .. }) = self.opened(session).and_then(|scene| scene.cues.get(place?)) else { return };
        let fahrenheit = sensor_kind(session, id) == Some(SensorKind::Temperature) && session.fahrenheit();
        let value = if gap && fahrenheit { f64::from(value) * 5.0 / 9.0 } else { units::to_celsius(f64::from(value), fahrenheit) };
        let value = value.round() as i32;
        self.change(cx, Pace::Drag, |scene| {
            if let Some(Cue::Sensor { threshold, margin, .. }) = place.and_then(|i| scene.cues.get_mut(i)) {
                if gap {
                    *margin = value.clamp(0, i32::from(u16::MAX)) as u16;
                } else {
                    *threshold = value.clamp(-1000, 1_000_000);
                }
            }
        });
    }

    pub fn set_critical(&mut self, cx: &mut Cx<'_>, place: Option<usize>, value: bool) {
        self.change(cx, Pace::Click, |scene| {
            if let Some(Cue::Alert { critical }) = place.and_then(|i| scene.cues.get_mut(i)) {
                *critical = value;
            }
        });
    }

    pub fn add_program(&mut self, cx: &mut Cx<'_>) {
        if self.opened(&cx.core.session).is_none() {
            return;
        }
        cx.shell.ask(Question {
            title: "Which program?".into(),
            text: "The scene is on while this program is in front. The name of its file is in Task Manager, under Details.".into(),
            accept: "Add",
            body: Body::Name { label: "File name, such as game.exe", value: String::new(), problem: Box::new(problem_with_program) },
            then: Box::new(|app, body| {
                if let Body::Name { value, .. } = body {
                    app.scenes(|page, cx| page.add_cue(cx, Cue::Front(program(&value))));
                }
            }),
        });
    }

    pub fn remove_cue(&mut self, cx: &mut Cx<'_>, place: Option<usize>) {
        self.change(cx, Pace::Click, |scene| {
            if let Some(place) = place.filter(|i| *i < scene.cues.len()) {
                scene.cues.remove(place);
            }
        });
    }

    /// `change` gets the beginning and the end, in minutes after midnight.
    pub fn set_time(&mut self, cx: &mut Cx<'_>, place: Option<usize>, change: impl FnOnce(&mut u16, &mut u16)) {
        self.change(cx, Pace::Drag, |scene| {
            if let Some(Cue::Daily { from, until } | Cue::Weekly { from, until, .. }) = place.and_then(|i| scene.cues.get_mut(i)) {
                // Equal endpoints have no duration. Do not let a momentary overlap
                // while stepping the time erase a group of required conditions.
                let previous = (*from, *until);
                change(from, until);
                if *from == *until {
                    (*from, *until) = previous;
                }
            }
        });
    }

    /// Whether the program has to be in front, or only has to run.
    pub fn set_front(&mut self, cx: &mut Cx<'_>, place: Option<usize>, is_front: bool) {
        self.change(cx, Pace::Click, |scene| {
            if let Some(cue) = place.and_then(|i| scene.cues.get_mut(i))
                && let Cue::Front(program) | Cue::Running(program) = &*cue
            {
                let program = program.clone();
                *cue = if is_front { Cue::Front(program) } else { Cue::Running(program) };
            }
        });
    }

    /// Up or down in the list. Whichever is further down wins.
    pub fn move_by(&mut self, cx: &mut Cx<'_>, by: i32) {
        let Some(id) = self.open.clone() else { return };
        let now = cx.now();
        cx.core.session.change_scenes(Pace::Click, now, |all| {
            let at = all.iter().position(|s| s.id == id);
            if let Some((at, to)) = at.zip(at.and_then(|at| at.checked_add_signed(by as isize))).filter(|(_, to)| *to < all.len()) {
                all.swap(at, to);
            }
        });
    }

    fn change(&mut self, cx: &mut Cx<'_>, pace: Pace, change: impl FnOnce(&mut Scene)) {
        let now = cx.now();
        if let Some(id) = &self.open {
            let mut duplicate = false;
            cx.core.session.change_scene(id, pace, now, |scene| {
                let before = scene.cues.clone();
                change(scene);
                // The service removes duplicate conditions. Keep the row being edited in place.
                if scene.cues != before && scene.cues.iter().enumerate().any(|(i, cue)| scene.cues[..i].contains(cue)) {
                    scene.cues = before;
                    duplicate = true;
                }
            });
            if duplicate {
                cx.shell.complain("This scene already has that condition. Choose a different one.");
            }
        }
    }

    // What to show

    pub fn opened<'a>(&self, session: &'a Session) -> Option<&'a Scene> {
        session.scene(self.open.as_deref()?)
    }

    pub fn show(&mut self, core: &Core, window: &MainWindow) {
        let data = window.global::<SceneData>();
        let session = &core.session;
        if self.opened(session).is_none() {
            self.open = None;
        }
        show_list(core, &mut self.list, window);
        data.set_can_undo(session.can_undo_scenes());
        data.set_last(self.last.as_deref().unwrap_or_default().into());
        data.set_is_open(self.open.is_some());
        let Some(scene) = self.opened(session) else { return };

        data.set_name(scene.name.as_str().into());
        let is_on = session.scenes_on().any(|on| on.id == scene.id);
        data.set_is_on(is_on);
        data.set_when(when(core, scene, is_on));
        let list = session.cooling().into_iter().flat_map(|c| profiles::all(&*core.parts.profiles, c));
        let list = std::iter::once(choice("", "As usual", "")).chain(list.map(|p| choice(p.id.as_str(), p.name.as_str(), "")));
        data.set_profiles(self.profiles.choices(list, scene.profile_id.as_deref().unwrap_or_default()));
        data.set_has_lights(scene.lighting.is_some());
        let effect = |kind: EffectKind| format!("Its own: {}", kind.name());
        let lights = scene.lighting.as_ref().map(|l| if l.enabled { effect(l.effect.kind) } else { "Off".into() });
        data.set_lights(lights.unwrap_or_else(|| "As usual".into()));
        let has_screen = scene.screen.is_some() || !scene.screens.is_empty();
        data.set_has_screen(has_screen);
        let is_off = scene.screen.as_ref().is_some_and(|screen| !screen.enabled) && scene.screens.is_empty();
        data.set_screen(
            if is_off {
                "Off"
            } else if has_screen {
                "Its own"
            } else {
                "As usual"
            }
            .into(),
        );
        let options = scene.options.values().map(|options| options.len()).sum::<usize>();
        data.set_options(if options == 0 { String::new() } else { crate::logic::names::count(options, "device setting") });
        self.settings.show(session, scene, window);
        data.set_can_add(scene.cues.len() < MAX_CUES);
        data.set_require_all(scene.require_all);
        let mut readings = sensors::list(session, |_| true, "", Reader::Other);
        for cue in &scene.cues {
            if let Cue::Sensor { id, .. } = cue
                && !readings.iter().any(|entry| entry.id.as_str() == id)
            {
                readings.push(choice(id.as_str(), id.as_str(), "no reading"));
            }
        }
        data.set_cues(self.cues.show(scene.cues.iter().map(|cue| cue_row(cue, session, &readings))));
        data.set_sensors(self.sensors.show(readings));

        let at = session.scenes().iter().position(|s| s.id == scene.id).unwrap_or(0);
        let count = session.scenes().len();
        data.set_can_raise(at + 1 < count);
        data.set_can_lower(at > 0);
        data.set_order(scenes::order(session.scenes(), at));
    }
}

/// Every scene, and first of all everything as usual. The home page shows them as well.
pub fn show_list(core: &Core, (rows, brief): &mut (Rows<SceneRow>, Rows<Choice>), window: &MainWindow) {
    let (data, session) = (window.global::<SceneData>(), &core.session);
    let on: Vec<&Scene> = session.scenes_on().collect();
    let usual = SceneRow {
        name: "As usual".into(),
        what: "Everything the way it is set on the other pages".into(),
        when: if on.is_empty() { "On" } else { "" }.into(),
        is_on: on.is_empty(),
        spoken: "As usual".into(),
        ..Default::default()
    };
    let row = |scene: &Scene| {
        let is_on = on.iter().any(|on| on.id == scene.id);
        let profiles = session.cooling().into_iter().flat_map(|c| profiles::all(&*core.parts.profiles, c));
        let (what, when) = (scenes::what(scene, profiles), when(core, scene, is_on));
        SceneRow {
            id: scene.id.as_str().into(),
            name: scene.name.as_str().into(),
            spoken: format!("{}. {what}. {when}", scene.name),
            what,
            when,
            is_on,
        }
    };
    data.set_has_any(!session.scenes().is_empty());
    // What is on top says it.
    data.set_why(
        on.first().map(|scene| format!("{}: {}", scene.name, when(core, scene, true).replacen("On", "on", 1))).unwrap_or_default(),
    );
    data.set_scenes(rows.show(std::iter::once(usual).chain(session.scenes().iter().map(row))));
    let names = session.scenes().iter().map(|s| choice(s.id.as_str(), s.name.as_str(), ""));
    let top = on.first().map_or("", |scene| scene.id.as_str());
    data.set_brief(brief.choices(std::iter::once(choice("", "As usual", "")).chain(names), top));
}

fn when(core: &Core, scene: &Scene, is_on: bool) -> String {
    let is_chosen = core.session.chosen_scene().is_some_and(|chosen| chosen.id == scene.id);
    if let [Cue::Sensor { id, above, threshold, .. }] = scene.cues.as_slice()
        && !(is_on && is_chosen)
    {
        let name = core.session.names().sensor(id);
        let value = sensor_number(&core.session, id, *threshold, false);
        let how = if *above { "at least" } else { "at most" };
        let start = if is_on { "On while" } else { "While" };
        return format!("{start} {name} is {how} {} {}", value.value, value.unit).trim_end().into();
    }
    if !is_on {
        return scenes::when(scene);
    }
    let clock = (core.clock.wall)();
    scenes::why(scene, is_chosen, u16::from(clock.hour) * 60 + u16::from(clock.minute))
}

fn sensor_kind(session: &Session, id: &str) -> Option<SensorKind> {
    session.hardware()?.sensors.iter().find(|s| s.id == id).map(|s| s.kind)
}

fn new_sensor(session: &Session, id: &str) -> Option<Cue> {
    let (above, threshold, margin) = match sensor_kind(session, id)? {
        SensorKind::Temperature => (true, if id == ids::COOLANT || id.ends_with("/coolant") { 40 } else { 70 }, 2),
        SensorKind::Load => (true, 80, 5),
        SensorKind::Speed => (false, 500, 100),
        SensorKind::Power => (true, 150, 10),
        SensorKind::Clock => (true, 2000, 100),
        SensorKind::Voltage => (true, 12, 0),
        SensorKind::Current => (true, 10, 1),
        SensorKind::Battery => (false, 20, 2),
        SensorKind::Switch => (true, 1, 0),
    };
    Some(Cue::Sensor { id: id.into(), above, threshold, margin })
}

fn sensor_number(session: &Session, id: &str, value: i32, gap: bool) -> Number {
    let kind = sensor_kind(session, id);
    let fahrenheit = kind == Some(SensorKind::Temperature) && session.fahrenheit();
    let (unit, least, most, step) = match kind {
        Some(SensorKind::Temperature) => (units::symbol(session.fahrenheit()), -100, 200, 1),
        Some(SensorKind::Load | SensorKind::Battery) => ("%", 0, 100, 1),
        Some(SensorKind::Speed) => ("RPM", 0, 65_535, 50),
        Some(SensorKind::Power) => ("W", 0, 10_000, 1),
        Some(SensorKind::Clock) => ("MHz", 0, 100_000, 50),
        Some(SensorKind::Voltage) => ("V", -100, 1000, 1),
        Some(SensorKind::Current) => ("A", -100, 1000, 1),
        Some(SensorKind::Switch) => ("", 0, 1, 1),
        None => ("", -1000, 1_000_000, 1),
    };
    let shown = |value: i32| {
        if !fahrenheit {
            value
        } else if gap {
            (f64::from(value) * 9.0 / 5.0).round() as i32
        } else {
            units::from_celsius(f64::from(value), true).round() as i32
        }
    };
    let least = if gap { 0 } else { shown(least).min(shown(value)) };
    let most = shown(if gap { most.min(i32::from(u16::MAX)) } else { most }).max(shown(value));
    Number { value: shown(value), least, most, step, unit: unit.into(), ..Default::default() }
}

fn cue_row(cue: &Cue, session: &Session, readings: &[Choice]) -> CueRow {
    let time = |value: u16| Number { value: value.into(), least: 0, most: 24 * 60 - 1, step: 15, unit: "".into(), is_clock: true };
    match cue {
        Cue::Daily { from, until } | Cue::Weekly { from, until, .. } => {
            let days = if let Cue::Weekly { days, .. } = cue { i32::from(*days) } else { 127 };
            CueRow {
                text: if days == 127 { "Every day" } else { "Selected days" }.into(),
                is_daily: true,
                days,
                from: time(*from),
                until: time(*until),
                ..Default::default()
            }
        }
        Cue::Alert { critical } => CueRow { text: "Alert".into(), is_alert: true, critical: *critical, ..Default::default() },
        Cue::Sensor { id, above, threshold, margin } => CueRow {
            is_sensor: true,
            sensor: index(readings.iter().position(|entry| entry.id.as_str() == id)),
            above: *above,
            threshold: sensor_number(session, id, *threshold, false),
            margin: sensor_number(session, id, i32::from(*margin), true),
            ..Default::default()
        },
        Cue::Front(program) | Cue::Running(program) => {
            CueRow { text: program.as_str().into(), is_program: true, is_front: matches!(cue, Cue::Front(_)), ..Default::default() }
        }
        Cue::Locked | Cue::Dark => CueRow { text: says(cue), ..Default::default() },
    }
}

/// Back to what is usual, for what this page is about.
pub fn leave(scene: &mut Scene, page: Page) {
    match page {
        Page::Cooling => scene.profile_id = None,
        Page::Lighting => scene.lighting = None,
        Page::Screen => {
            scene.screen = None;
            scene.screens.clear();
        }
        _ => {}
    }
}

/// The name of a file, with the ending that people leave out.
fn program(typed: &str) -> String {
    let name = typed.trim().trim_matches('"');
    if name.to_ascii_lowercase().ends_with(".exe") { name.into() } else { format!("{name}.exe") }
}

fn problem_with_program(typed: &str) -> Option<&'static str> {
    let name = typed.trim().trim_matches('"');
    match () {
        () if name.is_empty() => Some("Give the name of its file."),
        () if name.contains(['/', '<', '>', '|', '?', '*', '"']) => Some("A file can't have such a name."),
        () => None,
    }
}

fn has_room(cx: &mut Cx<'_>) -> bool {
    let is_full = scenes::is_full(cx.core.session.scenes());
    if is_full {
        cx.shell.complain("There can be up to 50 scenes. Delete one first.");
    }
    !is_full && cx.core.session.can_change()
}

fn ask_for_name(
    cx: &mut Cx<'_>,
    title: &str,
    text: &str,
    accept: &'static str,
    value: String,
    except: Option<String>,
    then: impl FnOnce(&mut App, String) + 'static,
) {
    let taken: Vec<Scene> = cx.core.session.scenes().to_vec();
    cx.shell.ask(Question {
        title: title.into(),
        text: text.into(),
        accept,
        body: Body::Name { label: "Name", value, problem: Box::new(move |name| scenes::problem_with(&taken, name, except.as_deref())) },
        then: Box::new(move |app, body| {
            if let Body::Name { value, .. } = body {
                then(app, value.trim().to_string());
            }
        }),
    });
}

impl App {
    pub fn cleanup_scene_keys(&mut self) {
        if self.core.backups.busy() || self.core.keys.is_saving() {
            return;
        }
        let Some(user) = self.core.keys.user.clone() else { return };
        let retired = self.core.session.take_retired_scenes();
        if retired.is_empty() {
            return;
        }
        let mut ids: Vec<_> = self.core.session.scenes().iter().map(|scene| scene.id.clone()).collect();
        self.core.mail.run(
            move || {
                let hands = user.hands()?;
                // Never infer a deletion from a missing settings entry alone. In particular,
                // preserve any unrelated layers left by another client or a backup.
                ids.extend(hands.jobs().scenes.keys().filter(|id| !retired.contains(id)).cloned());
                hands.retain_scenes(&ids)
            },
            |app, result| {
                app.core.session.scene_keys_finished();
                if let Err(reason) = result {
                    app.complain(format!("Couldn't remove the deleted scene's key assignments. {reason}"));
                }
            },
        );
    }

    fn change_scenes(&mut self, change: impl FnOnce(&mut Vec<Scene>)) {
        let now = self.core.now();
        self.core.session.change_scenes(Pace::Click, now, change);
    }

    /// From the page of a scene to where its lights, its screen or its speeds are set.
    pub fn edit_scene(&mut self, page: Page) {
        let scene = self.open.as_ref().and_then(|open| open.scenes.opened(&self.core.session)).map(|scene| scene.id.clone());
        if let Some(id) = scene {
            self.go_to(page);
            self.core.session.set_whose(Whose::Scene(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_a_second_time_finds_a_free_slot_and_a_collision_keeps_both_rows() {
        let demo = crate::tests::scene(crate::demo::service::Case::Normal);
        demo.service.set_config(|c| c.scenes = crate::demo::data::scenes());
        // Deliver the new settings before opening the editor. Use separate UI events
        // so the first change reaches the service before trying to duplicate it.
        demo.catch_up();
        demo.window.global::<nocue_window::ShellData>().invoke_open(Page::Scenes);
        let scenes = demo.window.global::<SceneData>();
        scenes.invoke_open("night".into());
        scenes.invoke_add_time();
        demo.catch_up();
        assert_eq!(demo.service.config().scenes[0].cues.len(), 2);
        scenes.invoke_set_from(1, i32::from(EVENING));
        demo.act(|app| {
            app.scenes(|page, cx| page.add_cue(cx, Cue::Daily { from: EVENING, until: MORNING }));
        });
        assert_eq!(
            demo.service.config().scenes[0].cues,
            [Cue::Daily { from: EVENING, until: MORNING }, Cue::Daily { from: EVENING + 15, until: MORNING }]
        );
        assert!(demo.window.global::<nocue_window::ShellData>().get_notice().contains("already"));
    }

    #[test]
    fn a_new_scene_cannot_inherit_a_deleted_scenes_id_while_undo_is_open() {
        let demo = crate::tests::scene(crate::demo::service::Case::Normal);
        demo.service.set_config(|c| c.scenes.push(Scene { id: "scene-1".into(), name: "Old".into(), ..Default::default() }));
        demo.catch_up();
        demo.act(|app| {
            let now = app.core.now();
            app.core.session.delete_scene("scene-1", now);
        });
        assert_ne!(demo.ui.with(|app| free_scene_id(&app.core)), "scene-1");
    }

    #[test]
    fn a_program_is_known_by_its_file() {
        assert_eq!(
            (program(" game "), program("Game.EXE"), program(r#""C:\Games\game.exe""#)),
            ("game.exe".into(), "Game.EXE".into(), r"C:\Games\game.exe".into())
        );
        assert!(problem_with_program("game.exe").is_none() && problem_with_program(r"Some Game\game.exe").is_none());
        assert!(problem_with_program("  ").is_some() && problem_with_program("a|b").is_some());
    }
}
