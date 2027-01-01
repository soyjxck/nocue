// SPDX-License-Identifier: GPL-3.0-or-later
//! The service gets only extra button IDs. Temporary Windows remaps and
//! everything a button should press stay in the signed-in user's session.
use std::sync::Arc;

use nocue_core::{
    key::Press,
    state::{DeviceKind, DeviceState},
};
use nocue_hands::{Job, Jobs, TypingMap, describe_shortcut as describe, parse_shortcut as parse};
use nocue_user::User;
use nocue_window::{Choice, DevicesData};

use crate::{
    app::{App, Core},
    rows::{Rows, choice},
    shell::{Body, Question},
};

#[derive(Default)]
pub struct Assignments {
    pub user: Option<Arc<User>>,
    preview: Jobs,
    typing_draft: String,
    failed: bool,
    saving: bool,
}

impl Assignments {
    pub fn is_saving(&self) -> bool {
        self.saving
    }

    pub fn attach(&mut self, user: Option<Arc<User>>) {
        self.failed = user.as_ref().is_some_and(|user| user.hands().is_err());
        self.typing_draft.clear();
        self.user = user;
    }

    fn job(&self, device: &str, key: &str) -> Option<Job> {
        let live = self.user.as_ref().and_then(|user| user.hands().ok()).map(|h| h.jobs());
        let jobs = live.as_ref().map_or(&self.preview, |b| &b.usual);
        jobs.get(device)?.get(key).cloned()
    }

    fn ready(&self) -> bool {
        !self.saving && !self.failed
    }
}

#[derive(Default)]
pub struct Editor {
    chosen: String,
    keys: Rows<Choice>,
    actions: Rows<Choice>,
}

const TYPING: &str = "@typing";

const ACTIONS: &[(&str, &str, Job)] = &[
    ("usual", "Original action", Job::Usual),
    ("play", "Play or pause", Job::Press(Press::PlayPause)),
    ("next", "Next track", Job::Press(Press::NextTrack)),
    ("previous", "Previous track", Job::Press(Press::PreviousTrack)),
    ("stop", "Stop playback", Job::Press(Press::StopMedia)),
    ("mute", "Mute or unmute", Job::Press(Press::Mute)),
    ("up", "Volume up", Job::Press(Press::VolumeUp)),
    ("down", "Volume down", Job::Press(Press::VolumeDown)),
    ("on", "Lights on", Job::Lights(true)),
    ("off", "Lights off", Job::Lights(false)),
    ("none", "Do nothing", Job::Nothing),
];

impl Editor {
    pub fn select(&mut self, key: String) {
        self.chosen = key;
    }

    pub fn show(&mut self, core: &Core, data: &DevicesData<'_>, device: Option<&DeviceState>) {
        let connected = device.filter(|d| d.connected);
        let keys = connected.map_or(&[][..], |d| d.keys.as_slice());
        let keyboard = connected.is_some_and(|d| d.kind == DeviceKind::Keyboard);
        let mut items = keys.iter().map(|k| choice(k.id.as_str(), k.name.as_str(), "")).collect::<Vec<_>>();
        if keyboard {
            items.push(choice(TYPING, "Typing keys in one app", ""));
        }
        if !items.iter().any(|c| c.id.as_str() == self.chosen) {
            self.chosen = items.first().map(|c| c.id.to_string()).unwrap_or_default();
        }
        data.set_keys(self.keys.choices(items, &self.chosen));
        data.set_can_assign(!self.chosen.is_empty() && core.keys.ready() && core.session.can_change());
        if self.chosen.is_empty() {
            return;
        }
        if self.chosen == TYPING {
            self.show_typing(core, data);
            return;
        }
        let job = device.and_then(|d| core.keys.job(&d.id, &self.chosen)).unwrap_or(Job::Usual);
        let current = ACTIONS.iter().find(|(_, _, j)| *j == job).map_or("custom", |a| a.0);
        let actions = ACTIONS.iter().map(|(id, label, _)| choice(*id, *label, "")).chain([
            choice("custom", "Shortcut or macro", ""),
            choice("record", "Open macro recorder", ""),
            choice("stop-macros", "Stop all macros", ""),
        ]);
        data.set_assignments(self.actions.choices(actions, current));
        data.set_key_help(
            if core.keys.failed {
                "Couldn’t start key assignments. Check your noCUE settings folder and restart the app."
            } else if core.keys.user.is_none() {
                "Demo only. These changes stay in memory and don’t press any keys."
            } else {
                "Saved for your Windows account. Keep noCUE in the tray for assignments to work."
            }
            .into(),
        );
        let detail = if current == "custom" {
            match describe(&job) {
                Some(text) if text.len() <= 96 => text,
                Some(_) => "Long sequence. Use the pencil to review or edit it.".into(),
                None => "Custom assignment. Editing replaces it.".into(),
            }
        } else if matches!(job, Job::Press(_)) {
            nocue_hands::MEDIA_NOTICE.into()
        } else {
            "Use the pencil to enter a shortcut or a sequence.".into()
        };
        data.set_key_detail(detail.into());
    }

    fn show_typing(&self, core: &Core, data: &DevicesData<'_>) {
        let hands = core.keys.user.as_ref().and_then(|user| user.hands().ok());
        let map = match hands {
            Some(hands) => hands.typing_map(),
            None if core.keys.typing_draft.is_empty() => Ok(None),
            None => TypingMap::parse(&core.keys.typing_draft).map(Some),
        };
        let on = matches!(map, Ok(Some(_)));
        let current = if on { "custom" } else { "usual" };
        let actions = [
            choice("usual", if on { "Turn off remaps" } else { "Remaps off" }, ""),
            choice("custom", if on { "Edit remaps" } else { "Set up remaps" }, ""),
        ];
        data.set_assignments(self.actions.choices(actions, current));
        data.set_key_help(
            if hands.is_none() {
                "Preview only. This won’t change what your keyboard does."
            } else {
                "One temporary map for all keyboards. Only plain key taps change."
            }
            .into(),
        );
        let detail = match map {
            Ok(Some(map)) if hands.is_none() => format!("Preview for {}.", map.program()),
            Ok(Some(map)) => format!("On for {}. Choose Turn off remaps to stop.", map.program()),
            Ok(None) => "Use the pencil to choose the app and keys.".into(),
            Err(error) => error.into(),
        };
        data.set_key_detail(detail.into());
    }
}

fn available(core: &Core, id: &str, key: &str) -> bool {
    core.keys.ready()
        && core.session.can_change()
        && core.session.hardware().is_some_and(|h| {
            h.devices.iter().any(|d| {
                d.connected && d.id == id && if key == TYPING { d.kind == DeviceKind::Keyboard } else { d.keys.iter().any(|k| k.id == key) }
            })
        })
}

fn remap(app: &mut App, device: String, value: Option<String>) {
    if !available(&app.core, &device, TYPING) {
        app.complain("Reconnect the keyboard to change remaps.");
        return;
    }
    let Ok(map) = value.as_deref().map(TypingMap::parse).transpose() else { return };
    let Some(user) = app.core.keys.user.clone() else {
        app.core.keys.typing_draft = value.unwrap_or_default();
        return;
    };
    app.core.keys.saving = true;
    app.core.mail.run(
        move || user.hands()?.set_typing_map(&device, map).map_err(String::from),
        move |app, answer| {
            app.core.keys.saving = false;
            if let Err(error) = answer {
                app.complain(error);
            } else if let Some(value) = value {
                app.core.keys.typing_draft = value;
            }
        },
    );
}

fn recorder(app: &mut App) {
    if app.core.keys.user.is_none() || cfg!(test) {
        app.complain("Open the keyboard editor from the local guide to record a macro.");
        return;
    }
    app.core.mail.run(
        move || {
            let folder = std::env::current_exe().map_err(|_| "Cannot find the noCUE folder.")?;
            let path = folder.with_file_name("integrations").join("keyboard/index.html");
            #[cfg(debug_assertions)]
            let path = if path.is_file() {
                path
            } else {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/keyboard/index.html")
            };
            Ok(path.is_file() && crate::desktop::open(&path))
        },
        |app, result| {
            if result != Ok(true) {
                app.complain("Cannot open the keyboard editor. Check your noCUE integrations folder.");
            } else if let Some(open) = &mut app.open {
                open.shell.tell("Choose Macros in the editor. Copy a sequence, then use the pencil to paste it here.", app.core.now());
            }
        },
    );
}

pub fn assign(app: &mut App, action: &str) {
    let Some(open) = &mut app.open else { return };
    let Some(device) = open.devices.opened().map(str::to_owned) else { return };
    let key = open.devices.keys.chosen.clone();
    if action == "stop-macros" {
        if let Some(hands) = app.core.keys.user.as_ref().and_then(|user| user.hands().ok()) {
            hands.stop_macros();
            open.shell.tell("Stopped all macros.", app.core.now());
        }
        return;
    }
    if !available(&app.core, &device, &key) {
        return;
    }
    if key == TYPING {
        match action {
            "usual" => remap(app, device, None),
            "custom" => open.shell.ask(Question {
                title: "Remap typing keys".into(),
                text: concat!(
                    "Try game.exe: J=Left, L=Right. Choose up to 16 letters, digits or arrows. ",
                    "This replaces the map for all keyboards while that app is in front. Shortcuts stay unchanged. ",
                    "Choose Turn off remaps or quit noCUE to stop. Nothing is saved."
                )
                .into(),
                accept: if app.core.keys.user.is_some() { "Turn on" } else { "Preview" },
                body: Body::Name {
                    label: "App and key pairs",
                    value: app.core.keys.typing_draft.clone(),
                    problem: Box::new(|text| TypingMap::parse(text).err()),
                },
                then: Box::new(move |app, body| {
                    if let Body::Name { value, .. } = body {
                        remap(app, device, Some(value));
                    }
                }),
            }),
            _ => {}
        }
        return;
    }
    if action == "record" {
        recorder(app);
        return;
    }
    if action != "custom" {
        if let Some((_, _, job)) = ACTIONS.iter().find(|a| a.0 == action) {
            save(app, device, key, (*job != Job::Usual).then(|| job.clone()));
        }
        return;
    }
    let value = app.core.keys.job(&device, &key).as_ref().and_then(describe).unwrap_or_default();
    open.shell.ask(Question {
        title: "Shortcut or macro".into(),
        text: concat!(
            "Try Ctrl+Shift+S or 3x: Ctrl+C, 200ms, Ctrl+V. Use Down A, Move 20 -5, Up A to move while holding A. ",
            "Start with hold: to repeat while pressed or toggle: to stop on the next press. Both stop after five minutes. ",
            "Keys use US positions."
        )
        .into(),
        accept: "Save",
        body: Body::Name { label: "Keys, pauses and mouse moves", value, problem: Box::new(|text| parse(text).err()) },
        then: Box::new(move |app, body| {
            if let Body::Name { value, .. } = body
                && let Ok(job) = parse(&value)
            {
                save(app, device, key, Some(job));
            }
        }),
    });
}

fn save(app: &mut App, device: String, key: String, job: Option<Job>) {
    if !available(&app.core, &device, &key) {
        if let Some(open) = &mut app.open {
            open.shell.complain("This button is no longer available. Reconnect the device and try again.");
        }
        return;
    }
    let Some(user) = app.core.keys.user.clone() else {
        let jobs = app.core.keys.preview.entry(device).or_default();
        if let Some(job) = job {
            jobs.insert(key, job);
        } else {
            jobs.remove(&key);
        }
        return;
    };
    app.core.keys.saving = true;
    app.core.mail.run(
        move || user.hands()?.set_job(&device, &key, job),
        |app, answer| {
            app.core.keys.saving = false;
            if let (Err(error), Some(open)) = (answer, &mut app.open) {
                open.shell.complain(error);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use nocue_window::{DevicesData, Page, QuestionData, ShellData};
    use slint::ComponentHandle;

    use crate::demo::{
        full::KEYBOARD,
        render::{NORMAL, Scene},
        service::{Case, Pc},
    };

    #[test]
    fn demo_previews_typing_keys_and_edits_advanced_macros_independently() {
        crate::headless::install().expect("the first window on this thread");
        let scene = Scene::new(Pc::Full, Case::Normal, NORMAL, 1.0).expect("a window in memory");
        scene.pass(5);
        scene.window.global::<ShellData>().invoke_open(Page::Devices);
        scene.catch_up();
        let data = scene.window.global::<DevicesData>();
        let question = scene.window.global::<QuestionData>();
        data.invoke_open(KEYBOARD.into());
        scene.catch_up();
        data.invoke_select_key(super::TYPING.into());
        scene.catch_up();
        assert!(data.get_can_assign());
        data.invoke_assign("custom".into());
        question.invoke_entry_edited("game.exe: Ctrl=Left".into());
        assert!(!question.get_can_accept());
        question.invoke_entry_edited("game.exe: J=Left".into());
        assert!(question.get_can_accept());
        question.invoke_accepted();
        scene.catch_up();
        assert_eq!(data.get_key_detail(), "Preview for game.exe.");
        data.invoke_select_key("mute".into());
        scene.catch_up();
        let sequence = "3x: Down Ctrl, 20ms, Move 5 -1, Up Ctrl";
        data.invoke_assign("custom".into());
        question.invoke_entry_edited(sequence.into());
        assert!(question.get_can_accept());
        question.invoke_accepted();
        scene.catch_up();
        assert_eq!(data.get_key_detail(), sequence);
        data.invoke_assign("custom".into());
        assert_eq!(question.get_entry(), sequence);
        question.invoke_entry_edited("hold: A".into());
        question.invoke_refused();
        scene.catch_up();
        assert_eq!(data.get_key_detail(), sequence);
    }
}
