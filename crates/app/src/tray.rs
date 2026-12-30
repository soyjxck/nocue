// SPDX-License-Identifier: GPL-3.0-or-later
//! What the icon by the clock says.

use nocue_window::Choice;

use crate::{
    app::Core,
    logic::{
        advice::{self, Mood},
        profiles, units,
    },
    rows::choice,
};

#[derive(Debug, PartialEq)]
pub struct TrayView {
    pub tip: String,
    pub is_alert: bool,
    pub profiles: Vec<Choice>,
    /// The id of the profile in use.
    pub active: String,
    /// Empty when there are none, or nobody to switch them.
    pub scenes: Vec<Choice>,
    /// The id of the one on top. Empty while everything is as usual.
    pub scene: String,
}

pub fn describe(core: &Core) -> TrayView {
    let session = &core.session;
    let headline = advice::headline(session.situation());
    let active = profiles::now(&*core.parts.profiles, session);
    let on = session.scenes_on().next();
    let mut lines = vec!["noCUE".to_string()];
    if let Some(coolant) = session.coolant() {
        lines.push(format!("Coolant {}", units::temperature(coolant, session.fahrenheit(), 1)));
    }
    if headline.mood != Mood::Good {
        lines.push(headline.title);
    } else if let Some(profile) = &active {
        lines.push(format!("Profile {}", profile.name));
        lines.extend(on.map(|scene| format!("Scene {}", scene.name)));
    }
    let list = session.cooling().filter(|_| session.can_change());
    TrayView {
        tip: lines.join("\n"),
        is_alert: matches!(headline.mood, Mood::Warning | Mood::Critical),
        profiles: list
            .into_iter()
            .flat_map(|c| profiles::all(&*core.parts.profiles, c))
            .map(|p| choice(p.id.as_str(), p.name.as_str(), ""))
            .collect(),
        active: active.map(|p| p.id).unwrap_or_default(),
        scenes: if session.can_change() {
            session.scenes().iter().map(|s| choice(s.id.as_str(), s.name.as_str(), "")).collect()
        } else {
            vec![]
        },
        scene: on.map(|scene| scene.id.clone()).unwrap_or_default(),
    }
}
