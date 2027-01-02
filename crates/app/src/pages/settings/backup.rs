// SPDX-License-Identifier: GPL-3.0-or-later
//! Keep a validated file open from review to restore. Only the user can decide to import key assignments.
use std::{path::PathBuf, sync::Arc};

use nocue_core::{config::NoCueConfig, ipc::RESTORE_CONFLICT, limit::Stop};
use nocue_hands::Bindings;
use nocue_user::{BACKUP_EXTENSION, BACKUP_NOTICE, Backup};
use nocue_window::{Page, SettingsData};

use crate::{
    app::{App, Core},
    desktop::WindowId,
    logic::names::count,
    shell::{Body, Question},
};

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Choosing,
    Saving,
    Restoring,
}

/// Stays with the tray so closing and reopening Settings cannot start a second transfer.
#[derive(Default)]
pub(crate) struct Transfers {
    phase: Phase,
    status: String,
}

impl Transfers {
    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn writing(&self) -> bool {
        matches!(self.phase, Phase::Saving | Phase::Restoring)
    }
}

fn ready(core: &Core, importing: bool) -> bool {
    !importing
        && !core.backups.busy()
        && core.keys.user.is_some()
        && !core.keys.is_saving()
        && core.session.can_change()
        && core.session.is_settled()
}

pub(super) fn show(core: &Core, importing: bool, data: &SettingsData) {
    data.set_can_backup(ready(core, importing));
    data.set_backup_notice(BACKUP_NOTICE.into());
    data.set_backup_status(if core.keys.user.is_none() { "Backups are unavailable in the demo." } else { &core.backups.status }.into());
}

struct Review {
    settings: Arc<NoCueConfig>,
    keys: Option<Arc<Bindings>>,
}

impl Review {
    fn capture(core: &Core) -> Option<Self> {
        let settings = core.session.snapshot()?;
        let keys = core.keys.user.as_ref()?.hands().ok().map(|hands| hands.jobs());
        Some(Self { settings, keys })
    }

    fn current(&self, app: &mut App, keys: bool) -> bool {
        available(app)
            && app.core.session.stored() == Some(&self.settings)
            && (!keys || app.core.keys.user.as_ref().and_then(|u| u.hands().ok()).map(|h| h.jobs()) == self.keys)
    }
}

fn available(app: &mut App) -> bool {
    !app.quitting()
        && !app.is_saving()
        && app.open.as_mut().is_some_and(|open| {
            open.shell.page == Page::Settings
                && open.shell.question().is_none()
                && open.devices.next_wake().is_none()
                && ready(&app.core, open.settings.is_importing)
        })
}

enum File {
    Save(PathBuf),
    Review(Box<Backup>),
}

pub(crate) fn choose(app: &mut App, owner: Option<WindowId>, save: bool) {
    if !available(app) {
        return;
    }
    let Some(review) = Review::capture(&app.core) else { return };
    let desk = app.core.desk.clone();
    app.core.backups.phase = Phase::Choosing;
    app.core.backups.status = if save { "Choose where to save the backup…" } else { "Choosing and checking a backup…" }.into();
    app.core.mail.run(
        move || {
            let Some(path) = desk.choose_backup(owner, save)? else { return Ok(None) };
            if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case(BACKUP_EXTENSION)) {
                return Err("Choose a backup file ending in .nocue.".into());
            }
            Ok(Some(if save { File::Save(path) } else { File::Review(Box::new(Backup::open(&path, &Stop::new())?)) }))
        },
        move |app, result| {
            app.core.backups = Transfers::default();
            let file = match result {
                Ok(None) => return,
                Ok(Some(file)) => file,
                Err(error) => return failed(app, error),
            };
            if !review.current(app, true) {
                return failed(app, RESTORE_CONFLICT.into());
            }
            match file {
                File::Save(path) => write(app, Phase::Saving, move |user| {
                    let result = user.save_backup(&path, &Stop::new(), &mut |_, _| {})?;
                    Ok((format!("Backup saved with {}.", count(result.pictures, "picture")), result.problems))
                }),
                File::Review(backup) => ask(app, review, backup),
            }
        },
    );
}

fn ask(app: &mut App, review: Review, backup: Box<Backup>) {
    let Some(open) = &mut app.open else { return };
    let info = backup.contents();
    let migration = backup.is_migration();
    let mut notes = if migration {
        let mut lines =
            vec![format!("The file contains {}. Only pictures required by these scenes are added.", count(info.scenes, "scene"))];
        lines.extend(backup.scene_names().map(|name| format!("• {name}")));
        lines
    } else {
        vec![format!(
            "Includes {}, {}, {}, {} and {}.",
            count(info.profiles, "profile"),
            count(info.groups, "fan group"),
            count(info.scenes, "scene"),
            count(info.devices, "device"),
            count(info.pictures, "picture")
        )]
    };
    if !info.made.is_empty() {
        notes.push(format!("Created {}.", info.made));
    }
    let keys = (backup.has_keys() && review.keys.is_some()).then_some(false);
    if keys.is_some() {
        notes.push(if info.keys == 0 {
            "The backup has no assignments. Replacing keys will clear all your assignments and macros.".into()
        } else {
            format!("{} in this backup. Imported macros can type text and run commands.", count(info.keys, "key assignment"))
        });
        notes.extend(info.opens.iter().map(|target| format!("A key opens {target}")));
    } else if backup.has_keys() {
        notes.push("Your current key assignments could not be read. They will stay as they are.".into());
    }
    notes.extend(info.problems.iter().cloned());
    open.shell.ask(Question {
        title: if migration { "Replace all your scenes?" } else { "Replace your noCUE settings?" }.into(),
        text: if migration {
            "This migration replaces all scenes. Your current selection and other settings stay in place. Choose the new scene manually."
        } else {
            "This replaces cooling, lights, screens, devices, scenes and general settings. Pictures are added to the library. Cooler permissions stay local."
        }.into(),
        accept: if migration { "Replace scenes" } else { "Replace settings" },
        body: Body::Review { notes, keys },
        then: Box::new(move |app, body| {
            let Body::Review { keys, .. } = body else { return };
            let keys = keys.unwrap_or(false);
            if !review.current(app, keys) {
                return failed(app, RESTORE_CONFLICT.into());
            }
            write(app, Phase::Restoring, move |user| {
                let result = user.restore_checked(&backup, backup.review_parts(keys), &review.settings, review.keys.as_deref(),
                    &Stop::new(), &mut |_, _| {})?;
                let changed = if migration { "Scenes" } else { "Settings" };
                let jobs = if keys { "replaced" } else { "kept" };
                Ok((format!("{changed} restored. Key assignments {jobs}. Added {}.", count(result.pictures, "picture")), result.problems))
            });
        }),
    });
}

fn write(app: &mut App, phase: Phase, work: impl FnOnce(&nocue_user::User) -> Result<(String, Vec<String>), String> + Send + 'static) {
    let Some(user) = app.core.keys.user.clone() else { return };
    let restoring = phase == Phase::Restoring;
    app.core.backups.phase = phase;
    app.core.backups.status = if restoring { "Restoring your backup…" } else { "Saving your backup…" }.into();
    app.core.session.begin_transfer();
    app.core.mail.run(
        move || work(&user),
        move |app, result| {
            let now = app.core.now();
            app.core.session.end_transfer(restoring && result.is_ok(), now);
            app.core.backups.phase = Phase::Idle;
            if restoring {
                app.screen(|page, _| page.forget_library());
            }
            match result {
                Err(reason) => failed(app, reason),
                Ok((message, problems)) => {
                    if let Some(first) = problems.first() {
                        return failed(app, format!("{message} {}. {first}", count(problems.len(), "warning")));
                    }
                    app.core.backups.status.clone_from(&message);
                    if let Some(open) = &mut app.open {
                        open.shell.tell(message, now);
                    }
                }
            }
        },
    );
}

fn failed(app: &mut App, message: String) {
    app.core.backups.status.clone_from(&message);
    app.backup_failed(message);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo::service::Case, headless, tests::scene};
    use nocue_window::ShellData;
    use std::time::Duration;

    #[test]
    fn closing_with_a_picker_or_slow_transfer_open_keeps_the_window_and_work_alive() {
        let s = scene(Case::Normal);
        for phase in [Phase::Choosing, Phase::Saving, Phase::Restoring] {
            s.ui.act(move |app| app.core.backups.phase = phase);
            s.ui.request_quit();
            headless::pass(Duration::from_secs(5));
            assert!(s.ui.with(|app| app.open.is_some() && !app.quitting() && !app.ready_to_quit()));
            let shell = s.window.global::<ShellData>();
            assert!(shell.get_notice_is_problem() && shell.get_notice().contains("backup"));
        }
        s.ui.act(|app| app.core.backups.phase = Phase::Idle);
        s.ui.request_quit();
        assert!(s.ui.with(|app| app.ready_to_quit()));
    }

    #[test]
    fn tray_quit_waits_for_the_transfer_before_starting_the_exit_deadline() {
        let s = scene(Case::Normal);
        s.ui.act(|app| app.core.backups.phase = Phase::Restoring);
        s.ui.close_window();
        s.ui.request_quit();
        headless::pass(Duration::from_secs(5));
        assert!(s.ui.with(|app| app.open.is_none() && !app.ready_to_quit()));
        s.ui.act(|app| app.core.backups.phase = Phase::Idle);
        assert!(s.ui.with(|app| app.ready_to_quit()));
    }

    #[test]
    fn a_backup_error_cancels_deferred_quit_and_survives_reopening() {
        let s = scene(Case::Normal);
        s.ui.act(|app| app.core.backups.phase = Phase::Saving);
        s.ui.close_window();
        s.ui.request_quit();
        s.ui.act(|app| {
            app.core.backups.phase = Phase::Idle;
            failed(app, "The drive is full.".into());
        });
        assert!(s.ui.with(|app| !app.quitting()));
        let window = s.ui.make_window().expect("a second window");
        assert_eq!(window.global::<ShellData>().get_notice(), "The drive is full.");
    }
}
