// SPDX-License-Identifier: GPL-3.0-or-later
//! The real backup reader and writer, a test-only folder, an in-memory window, and no physical devices.
use super::*;
use nocue_core::ipc::{RESTORE_CONFLICT, Request};
use nocue_hands::Job;
use nocue_user::{BACKUP_NOTICE, User};
use nocue_window::{QuestionData, SettingsData};
use slint::Model;

fn desktop(folder: &Folder, path: Option<PathBuf>) -> (Scene, Arc<User>) {
    let desk = DemoDesk { files: path.into_iter().collect(), ..Default::default() };
    let s = scene_with(Case::Normal, Arc::new(desk));
    let user = Arc::new(User::start_in(s.service.clone(), folder.0.clone()));
    let attached = user.clone();
    s.act(move |app| app.core.keys.attach(Some(attached)));
    s.open(Page::Settings);
    (s, user)
}

#[test]
fn save_review_cancel_and_restore_with_or_without_keys() {
    let folder = Folder::new("backup");
    let path = folder.0.join("my settings.nocue");
    let (s, user) = desktop(&folder, Some(path.clone()));
    let settings = s.data::<SettingsData>();
    let question = s.data::<QuestionData>();
    let hands = user.hands().unwrap();
    let target = "https://example.org";
    hands.set_job("kb", "g1", Some(Job::Open(target.into()))).unwrap();
    let saved = hands.jobs();
    let old_unit = s.service.config().general.fahrenheit;
    assert!(settings.get_can_backup());
    assert_eq!(settings.get_backup_notice(), BACKUP_NOTICE);
    settings.invoke_save_backup();
    s.catch_up();
    assert!(nocue_user::is_backup(&path), "{}", s.notice());
    assert!(settings.get_backup_status().contains("Backup saved"));

    hands.set_job("kb", "g1", Some(Job::Nothing)).unwrap();
    let current = hands.jobs();
    settings.invoke_choose_unit(if old_unit { "c" } else { "f" }.into());
    s.wait(500);
    let current_settings = s.service.config();
    assert_ne!(current_settings.general.fahrenheit, old_unit);
    settings.invoke_restore_backup();
    s.catch_up();
    assert!(question.get_open(), "{}", s.notice());
    assert!(question.get_can_restore_keys() && !question.get_restore_keys());
    assert!(question.get_notes().iter().any(|line| line.contains(target)));
    question.invoke_tick_restore_keys(true);
    question.invoke_refused();
    assert_eq!(s.service.config(), current_settings);
    assert!(hands.jobs() == current);

    settings.invoke_restore_backup();
    s.catch_up();
    assert!(!question.get_restore_keys());
    question.invoke_accepted();
    s.catch_up();
    assert_eq!(s.service.config().general.fahrenheit, old_unit, "{}", s.notice());
    assert!(hands.jobs() == current);
    assert!(settings.get_can_backup());
    settings.invoke_restore_backup();
    s.catch_up();
    question.invoke_tick_restore_keys(true);
    assert!(question.get_restore_keys());
    question.invoke_accepted();
    s.catch_up();
    assert!(hands.jobs() == saved, "{}", s.notice());
    assert_eq!(s.service.take_asked().iter().filter(|r| matches!(r, Request::RestoreIfUnchanged(_))).count(), 2);
}

#[test]
fn preview_goes_stale_when_settings_or_keys_change() {
    let folder = Folder::new("backup-stale");
    let (s, user) = desktop(&folder, Some(folder.0.join("before.nocue")));
    let settings = s.data::<SettingsData>();
    let question = s.data::<QuestionData>();
    settings.invoke_save_backup();
    s.catch_up();
    settings.invoke_restore_backup();
    s.catch_up();
    assert!(question.get_open());
    s.service.set_config(|c| c.general.fahrenheit = !c.general.fahrenheit);
    s.catch_up();
    let newer = s.service.config();
    question.invoke_accepted();
    s.catch_up();
    assert_eq!(s.service.config(), newer);
    assert_eq!(s.notice(), RESTORE_CONFLICT);

    settings.invoke_restore_backup();
    s.catch_up();
    question.invoke_tick_restore_keys(true);
    let hands = user.hands().unwrap();
    hands.set_job("kb", "g1", Some(Job::Nothing)).unwrap();
    let assignments = hands.jobs();
    question.invoke_accepted();
    s.catch_up();
    assert!(hands.jobs() == assignments);
    assert!(!s.service.take_asked().iter().any(|r| matches!(r, Request::Restore(_) | Request::RestoreIfUnchanged(_))));
}

#[test]
fn damaged_files_are_refused_before_confirmation() {
    let folder = Folder::new("backup-broken");
    let path = folder.write("broken.nocue", b"broken");
    let (s, _user) = desktop(&folder, Some(path));
    let settings = s.data::<SettingsData>();
    settings.invoke_restore_backup();
    s.catch_up();
    assert!(!s.data::<QuestionData>().get_open());
    assert!(settings.get_can_backup());
    assert!(s.notice().contains("backup"), "{}", s.notice());
    assert!(!s.service.take_asked().iter().any(|r| matches!(r, Request::Restore(_) | Request::RestoreIfUnchanged(_))));
}

#[test]
fn cancelling_the_picker_does_not_touch_the_service() {
    let folder = Folder::new("backup-cancel");
    let (s, _user) = desktop(&folder, None);
    let settings = s.data::<SettingsData>();
    s.service.take_asked();
    settings.invoke_restore_backup();
    s.catch_up();
    settings.invoke_save_backup();
    s.catch_up();
    assert!(settings.get_can_backup() && settings.get_backup_status().is_empty());
    assert!(s.service.take_asked().is_empty());
}
