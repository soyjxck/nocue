// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenes: one click switches to another, and each has a page that says what is different in it and what brings it up by itself.

use nocue_core::{
    config::EffectKind,
    scene::{Cue, MAX_CUES, Scene},
};
use nocue_window::{Choice, CueRow, MainWindow, Number, Page, SceneData, SceneRow};
use slint::ComponentHandle;

use crate::{
    app::{App, Core, Cx},
    logic::{
        profiles,
        scenes::{self, says},
        session::{Pace, Session, Whose},
    },
    rows::{Rows, choice},
    shell::{Body, Question},
};

/// What a new time of day starts out with.
const EVENING: u16 = 22 * 60;
const MORNING: u16 = 7 * 60;

#[derive(Default)]
pub struct ScenesPage {
    /// The one whose page is open, and the one that was open last.
    open: Option<String>,
    last: Option<String>,
    list: (Rows<SceneRow>, Rows<Choice>),
    profiles: Rows<Choice>,
    cues: Rows<CueRow>,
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
                    let id = scenes::free_id(app.core.session.scenes());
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
        let (now, session) = (cx.now(), &mut cx.core.session);
        let Some(mut scene) = scenes::idea(idea, session.usual_lighting(), session.screen_of(None)) else { return };
        (scene.id, scene.name) = (scenes::free_id(session.scenes()), scenes::free_name(session.scenes(), &scene.name));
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
            Scene { id: scenes::free_id(all), name: scenes::free_name(all, &format!("{} copy", scene.name)), cues: Vec::new(), ..scene };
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
            app.change_scenes(move |all| all.retain(|s| s.id != id));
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
            if scene.cues.len() < MAX_CUES && !scene.cues.contains(&cue) {
                scene.cues.push(cue);
            }
        });
    }

    pub fn add_time(&mut self, cx: &mut Cx<'_>) {
        self.add_cue(cx, Cue::Daily { from: EVENING, until: MORNING });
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
            if let Some(Cue::Daily { from, until }) = place.and_then(|i| scene.cues.get_mut(i)) {
                change(from, until);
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
            cx.core.session.change_scene(id, pace, now, change);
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
        data.set_when(if is_on { why(core, scene) } else { scenes::when(scene) }.into());
        let list = session.cooling().into_iter().flat_map(|c| profiles::all(&*core.parts.profiles, c));
        let list = std::iter::once(choice("", "As usual", "")).chain(list.map(|p| choice(p.id.as_str(), p.name.as_str(), "")));
        data.set_profiles(self.profiles.choices(list, scene.profile_id.as_deref().unwrap_or_default()));
        data.set_has_lights(scene.lighting.is_some());
        let effect = |kind: EffectKind| format!("Its own: {}", kind.name());
        let lights = scene.lighting.as_ref().map(|l| if l.enabled { effect(l.effect.kind) } else { "Off".into() });
        data.set_lights(lights.unwrap_or_else(|| "As usual".into()).into());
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
        data.set_options(if options == 0 { String::new() } else { crate::logic::names::count(options, "device setting") }.into());
        data.set_can_add(scene.cues.len() < MAX_CUES);
        data.set_cues(self.cues.show(scene.cues.iter().map(cue_row)));

        let at = session.scenes().iter().position(|s| s.id == scene.id).unwrap_or(0);
        let count = session.scenes().len();
        data.set_can_raise(at + 1 < count);
        data.set_can_lower(at > 0);
        data.set_order(scenes::order(session.scenes(), at).into());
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
        let (what, when) = (scenes::what(scene, profiles), if is_on { why(core, scene) } else { scenes::when(scene) });
        SceneRow {
            id: scene.id.as_str().into(),
            name: scene.name.as_str().into(),
            spoken: format!("{}. {what}. {when}", scene.name).into(),
            what: what.into(),
            when: when.into(),
            is_on,
        }
    };
    data.set_has_any(!session.scenes().is_empty());
    // What is on top says it.
    data.set_why(
        on.first().map(|scene| format!("{}: {}", scene.name, why(core, scene).replacen("On", "on", 1))).unwrap_or_default().into(),
    );
    data.set_scenes(rows.show(std::iter::once(usual).chain(session.scenes().iter().map(row))));
    let names = session.scenes().iter().map(|s| choice(s.id.as_str(), s.name.as_str(), ""));
    let top = on.first().map_or("", |scene| scene.id.as_str());
    data.set_brief(brief.choices(std::iter::once(choice("", "As usual", "")).chain(names), top));
}

fn why(core: &Core, scene: &Scene) -> String {
    let clock = (core.clock.wall)();
    let is_chosen = core.session.chosen_scene().is_some_and(|chosen| chosen.id == scene.id);
    scenes::why(scene, is_chosen, u16::from(clock.hour) * 60 + u16::from(clock.minute))
}

fn cue_row(cue: &Cue) -> CueRow {
    let time = |value: u16| Number { value: value.into(), least: 0, most: 24 * 60 - 1, step: 15, unit: "".into(), is_clock: true };
    match cue {
        Cue::Daily { from, until } => {
            CueRow { text: "Every day".into(), is_daily: true, from: time(*from), until: time(*until), ..Default::default() }
        }
        Cue::Front(program) | Cue::Running(program) => {
            CueRow { text: program.as_str().into(), is_program: true, is_front: matches!(cue, Cue::Front(_)), ..Default::default() }
        }
        Cue::Locked | Cue::Dark => CueRow { text: says(cue).into(), ..Default::default() },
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
    fn a_program_is_known_by_its_file() {
        assert_eq!(
            (program(" game "), program("Game.EXE"), program(r#""C:\Games\game.exe""#)),
            ("game.exe".into(), "Game.EXE".into(), r"C:\Games\game.exe".into())
        );
        assert!(problem_with_program("game.exe").is_none() && problem_with_program(r"Some Game\game.exe").is_none());
        assert!(problem_with_program("  ").is_some() && problem_with_program("a|b").is_some());
    }
}
