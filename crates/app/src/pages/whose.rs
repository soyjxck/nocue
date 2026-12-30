// SPDX-License-Identifier: GPL-3.0-or-later
//! What stands above the pages for the lights, the screen and the speeds once there are scenes: whether a change is for what is usual, or for a
//! scene, and for which.

use nocue_core::scene::Scene;
use nocue_window::{Choice, MainWindow, Page, WhoseData};
use slint::ComponentHandle;

use crate::{
    app::App,
    logic::session::{Pace, Session, Whose},
    pages::scenes::leave,
    rows::{Rows, choice},
};

const USUAL: &str = "*usual";

#[derive(Default)]
pub struct WhoseBar {
    choices: Rows<Choice>,
}

/// What a page is about, in the words of the bar.
struct About {
    has: fn(&Scene) -> bool,
    own: &'static str,
    usual: &'static str,
}

fn about(page: Page) -> Option<About> {
    Some(match page {
        Page::Lighting => About { has: |s| s.lighting.is_some(), own: "lights of its own", usual: "the usual lights" },
        Page::Screen => {
            About { has: |s| s.screen.is_some() || !s.screens.is_empty(), own: "a pump screen of its own", usual: "the usual pump screen" }
        }
        Page::Cooling => About { has: |s| s.profile_id.is_some(), own: "a cooling profile of its own", usual: "the usual cooling profile" },
        _ => return None,
    })
}

/// The scene that this page changes, or `None` for what is usual.
fn scene(session: &Session, page: Page) -> Option<&Scene> {
    match page {
        Page::Lighting => session.lighting_scene(),
        Page::Screen => session.screen_scene(),
        Page::Cooling | Page::Home => session.profile_scene(),
        _ => None,
    }
}

impl WhoseBar {
    pub fn show(&mut self, session: &Session, page: Page, window: &MainWindow) {
        let data = window.global::<WhoseData>();
        let about = about(page).filter(|_| !session.scenes().is_empty());
        data.set_is_needed(about.is_some());
        let Some(About { has, own, usual }) = about else { return };
        let scene = scene(session, page);
        // The one that decides at this moment, which may be another one.
        let deciding = session.scenes_on().find(|scene| has(scene));
        let has_own = scene.is_some_and(has);
        data.set_is_scene(scene.is_some());
        data.set_name(scene.map(|s| s.name.as_str()).unwrap_or_default().into());
        data.set_can_follow(has_own);
        let text = match (scene, deciding) {
            (Some(_), _) if has_own && page == Page::Cooling => {
                format!("This scene has {own}. Its curves are the same wherever that profile is used.")
            }
            (Some(_), _) if has_own => format!("This scene has {own}. What you change here is only for this scene."),
            (Some(_), _) if page == Page::Cooling => format!("This scene has {usual}. Choose another one, and it is only for this scene."),
            (Some(_), _) => format!("This scene has {usual}. Change something, and it gets its own."),
            (None, Some(on)) => {
                format!("This is {usual}. {} is on and has its own, so you won't see a change until that is over.", on.name)
            }
            (None, None) => format!("This is {usual}, for whenever no scene says otherwise."),
        };
        // "This is the usual lights" would be no English.
        data.set_text(text.replace("This is the usual lights", "These are the usual lights").into());
        let (label, id) = match (scene, deciding) {
            (Some(_), _) => ("Change what is usual".to_string(), USUAL.to_string()),
            (None, Some(on)) => (format!("Change {} instead", on.name), on.id.clone()),
            (None, None) => (String::new(), String::new()),
        };
        data.set_other_label(label.into());
        data.set_other(id.into());
        let all = session.scenes().iter().map(|s| choice(s.id.as_str(), s.name.as_str(), if has(s) { "Its own" } else { "" }));
        let all = std::iter::once(choice(USUAL, "Usual", "")).chain(all);
        data.set_choices(self.choices.choices(all, scene.map_or(USUAL, |s| &s.id)));
    }
}

impl App {
    /// From now on the pages change this scene, or what is usual.
    pub fn choose_whose(&mut self, id: &str) {
        self.core.session.set_whose(if id == USUAL { Whose::Usual } else { Whose::Scene(id.into()) });
    }

    /// The scene no longer differs in what the page on show is about.
    pub fn same_as_usual(&mut self) {
        let Some(page) = self.open.as_ref().map(|open| open.shell.page) else { return };
        let (now, id) = (self.core.now(), scene(&self.core.session, page).map(|scene| scene.id.clone()));
        if let Some(id) = id {
            self.core.session.change_scene(&id, Pace::Click, now, |scene| leave(scene, page));
            // It stays the one that is being changed, also when nothing of it counts now.
            self.core.session.set_whose(Whose::Scene(id));
        }
    }
}
