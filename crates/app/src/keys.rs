// SPDX-License-Identifier: GPL-3.0-or-later
//! Only the extra buttons advertised by the driver are assignable. The service
//! gets their IDs. What to press stays in the signed-in user's session.
use std::sync::Arc;

use nocue_core::{key::Press, state::DeviceState};
use nocue_hands::{Job, Jobs, Play, Step};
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
    failed: bool,
    saving: bool,
}

impl Assignments {
    pub fn is_saving(&self) -> bool {
        self.saving
    }

    pub fn attach(&mut self, user: Option<Arc<User>>) {
        self.failed = user.as_ref().is_some_and(|user| user.hands().is_err());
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
        let keys = device.filter(|d| d.connected).map_or(&[][..], |d| d.keys.as_slice());
        if !keys.iter().any(|key| key.id == self.chosen) {
            self.chosen = keys.first().map(|key| key.id.clone()).unwrap_or_default();
        }
        data.set_keys(self.keys.choices(keys.iter().map(|k| choice(k.id.as_str(), k.name.as_str(), "")), &self.chosen));
        data.set_can_assign(!keys.is_empty() && core.keys.ready() && core.session.can_change());
        if keys.is_empty() {
            return;
        }
        let job = device.and_then(|d| core.keys.job(&d.id, &self.chosen)).unwrap_or(Job::Usual);
        let current = ACTIONS.iter().find(|(_, _, j)| *j == job).map_or("custom", |a| a.0);
        let actions =
            ACTIONS.iter().map(|(id, label, _)| choice(*id, *label, "")).chain(std::iter::once(choice("custom", "Shortcut or macro", "")));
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
            describe(&job).unwrap_or_else(|| "Custom assignment. Editing replaces it.".into())
        } else if matches!(job, Job::Press(_)) {
            nocue_hands::MEDIA_NOTICE.into()
        } else {
            "Use the pencil to enter a shortcut or a sequence.".into()
        };
        data.set_key_detail(detail.into());
    }
}

fn available(core: &Core, id: &str, key: &str) -> bool {
    core.keys.ready()
        && core.session.can_change()
        && core
            .session
            .hardware()
            .is_some_and(|h| h.devices.iter().any(|d| d.connected && d.id == id && d.keys.iter().any(|k| k.id == key)))
}

pub fn assign(app: &mut App, action: &str) {
    let Some(open) = &mut app.open else { return };
    let Some(device) = open.devices.opened().map(str::to_owned) else { return };
    let key = open.devices.keys.chosen.clone();
    if !available(&app.core, &device, &key) {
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
            "Join keys with + and separate steps with commas. Try Ctrl+Shift+S or Ctrl+C, 200ms, Ctrl+V. ",
            "Letters use US key positions. A sequence plays once."
        )
        .into(),
        accept: "Save",
        body: Body::Name { label: "Keys and pauses", value, problem: Box::new(|text| parse(text).err()) },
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

// Physical USB keyboard positions, restricted to keys the editor can round trip.
fn names() -> impl Iterator<Item = (&'static str, Press)> {
    let ranges = [
        (4u8, "A B C D E F G H I J K L M N O P Q R S T U V W X Y Z 1 2 3 4 5 6 7 8 9 0 Enter Esc Backspace Tab Space"),
        (58, "F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12"),
        (73, "Insert Home PageUp Delete End PageDown Right Left Down Up"),
        (104, "F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24"),
        (224, "Ctrl Shift Alt Win"),
    ];
    ranges.into_iter().flat_map(|(start, names)| names.split_ascii_whitespace().zip(start..=u8::MAX).map(|(s, n)| (s, Press::Key(n))))
}

fn parse(text: &str) -> Result<Job, &'static str> {
    if text.len() > 4096 {
        return Err("Use a shorter sequence.");
    }
    let mut steps = Vec::new();
    for step in text.split(',').map(str::trim) {
        if let Some(ms) = step.to_ascii_lowercase().strip_suffix("ms") {
            steps.push(Step::Pause(ms.trim().parse().map_err(|_| "Enter a pause in milliseconds, like 200ms.")?));
            continue;
        }
        let keys = step
            .split('+')
            .map(|s| {
                names()
                    .find(|(name, _)| name.eq_ignore_ascii_case(s.trim()))
                    .map(|(_, p)| p)
                    .ok_or("Use letters, numbers, F1–F24, arrows or keys such as Ctrl, Shift, Alt, Win, Esc and Enter.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        steps.push(match keys.as_slice() {
            [key] => Step::Press(*key),
            _ => Step::Combination(keys),
        });
    }
    if steps.iter().all(|s| matches!(s, Step::Pause(_))) {
        return Err("Add at least one key.");
    }
    let job = match steps.as_slice() {
        [Step::Press(key)] => Job::Press(*key),
        [Step::Combination(keys)] => Job::Combination(keys.clone()),
        _ => Job::Macro { steps, play: Play::Once },
    };
    job.validate()?;
    Ok(job)
}

fn describe(job: &Job) -> Option<String> {
    fn chord(keys: &[Press]) -> Option<String> {
        let parts = keys.iter().map(|k| names().find(|(_, p)| p == k).map(|a| a.0)).collect::<Option<Vec<_>>>()?;
        Some(parts.join("+"))
    }
    match job {
        Job::Press(k) => chord(&[*k]),
        Job::Combination(keys) => chord(keys),
        Job::Macro { steps, play: Play::Once } => {
            let parts = steps
                .iter()
                .map(|step| match step {
                    Step::Press(k) => chord(&[*k]),
                    Step::Combination(keys) => chord(keys),
                    Step::Pause(ms) => Some(format!("{ms}ms")),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            Some(parts.join(", "))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_and_sequences_round_trip() {
        for (name, press) in names() {
            assert!(parse(name).ok() == Some(Job::Press(press)), "{name}");
        }
        for text in ["ctrl + shift + s", "Ctrl+C, 200MS, ctrl+v", "Alt+Tab", "0", "F12", "Win+Left"] {
            let job = parse(text).expect("valid keys");
            assert!(parse(&describe(&job).expect("editable")).ok() == Some(job));
        }
        for invalid in ["", "20ms", "Shift+shift", "Ctrl++S", "F25", "a, 60001ms", "Alt,", "Alt+, B", "cmd.exe"] {
            assert!(parse(invalid).is_err());
        }
        assert!(parse(&("a,".repeat(256) + "a")).is_err());
    }
}
