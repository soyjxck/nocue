// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs,
    os::windows::fs::OpenOptionsExt,
    path::Path,
    process::Command,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::Instant,
};

use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, READ_CONTROL};

use super::{Place, ms};
use crate::{DataFolder, files, folder::PERMISSIONS, win};

fn permissions(path: &Path) -> win::Permissions {
    let options = |options: &mut fs::OpenOptions| options.access_mode(READ_CONTROL.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(path);
    win::permissions(&options(&mut fs::OpenOptions::new()).unwrap()).unwrap()
}

fn icacls(path: &Path, what: &[&str]) {
    assert!(Command::new("icacls").arg(path).args(what).output().unwrap().status.success());
}

/// Only an administrator could make the real one. This one belongs to whoever runs the test.
#[test]
fn a_folder_that_was_opened_to_others_is_closed_again() {
    let place = Place::new();
    let (path, owner) = (place.path("noCUE"), permissions(&place.0).owner);
    let wanted = format!("{owner}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{})", owner.trim_start_matches("O:"));
    let open = || DataFolder::open_protected(&path, &wanted, &[&owner]);
    let folder = open().unwrap();
    let file = folder.file("config.json");
    fs::write(&file, "{}").unwrap();
    drop(folder);
    let right = [&path, &file].map(|path| permissions(path));
    assert_eq!(right[0].rules, win::rules(&wanted).unwrap());
    let is_right = || [&path, &file].map(|path| permissions(path)) == right;
    // Explorer gives a user who insists every right for good. Somebody else may only look, or may not even do what noCUE does.
    let users = "*S-1-5-32-545";
    for change in [
        &["/grant", &format!("{users}:(OI)(CI)F")][..],
        &["/grant", &format!("{users}:(OI)(CI)R")],
        &["/deny", &format!("{users}:(OI)(CI)(WD)")],
        &["/inheritance:e"],
        &["/inheritance:r", "/grant", &format!("{users}:R")],
    ] {
        icacls(&path, change);
        assert!(!is_right(), "{change:?}");
        drop(open().unwrap());
        assert!(is_right(), "{change:?} {:?}", [&path, &file].map(|path| permissions(path)));
    }
    assert_eq!(fs::read(&file).unwrap(), b"{}");
}

#[test]
fn a_folder_that_somebody_put_there_before_is_refused_and_left_alone() {
    let place = Place::new();
    place.write("config.json", "{}");
    let (before, open) = (permissions(&place.0), |path: &Path| DataFolder::open_protected(path, PERMISSIONS, &["O:SY"]));
    let error = open(&place.0).unwrap_err();
    assert!(error.contains("not made by noCUE. Delete it"), "{error}");
    assert_eq!((place.names(), place.read("config.json").as_str()), (vec!["config.json".into()], "{}"));
    assert_eq!(permissions(&place.0), before);
    // A file in its place is no folder.
    assert!(open(&place.path("config.json")).is_err());
}

#[test]
fn a_link_is_refused_whatever_it_leads_to() {
    let place = Place::new();
    let (link, target, owner) = (place.path("link"), place.path("target"), permissions(&place.0).owner);
    fs::create_dir(&target).unwrap();
    let before = permissions(&target);
    let made = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&target).output().unwrap();
    assert!(made.status.success() && link.is_dir());
    assert!(DataFolder::open_protected(&link, PERMISSIONS, &[&owner]).unwrap_err().contains("Delete it"));
    assert_eq!((fs::read_dir(&target).unwrap().count(), permissions(&target)), (0, before));
    fs::remove_dir(&link).unwrap();
}

/// Without administrator rights this shows that nothing is left behind, with them that Windows gives the folder what we asked for.
#[test]
fn a_new_folder_is_protected_or_not_there() {
    let place = Place::new();
    let path = place.path("noCUE");
    let open = || DataFolder::open_protected(&path, PERMISSIONS, &["O:BA", "O:SY"]);
    match open() {
        Ok(folder) => {
            let lock = folder.lock().unwrap().unwrap();
            assert!(!permissions(&folder.file("running.lock")).rules.contains("U)"));
            assert!(open().unwrap().lock().unwrap_err().contains("running already"));
            drop(lock);
            folder.remove().unwrap();
        }
        Err(error) => assert!(error.contains("cannot be created"), "{error}"),
    }
    assert!(!path.exists());
}

/// Somebody has Windows wait for his answer before it opens a file for others, and does not answer.
#[test]
fn nobody_waits_for_ever() {
    struct Open(Arc<AtomicBool>);
    impl Drop for Open {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }
    let (closed, gate) = (Arc::<AtomicBool>::default(), Arc::new(Barrier::new(2)));
    let (file, wait) = (Open(closed.clone()), gate.clone());
    let start = Instant::now();
    let work = move || {
        wait.wait();
        file
    };
    assert!(files::in_time(ms(50), work).is_none() && start.elapsed() < ms(1000));
    assert!(!closed.load(SeqCst));
    // Whatever comes too late is closed, so that it is in nobody's way.
    gate.wait();
    while !closed.load(SeqCst) {
        assert!(start.elapsed() < ms(5000));
        thread::sleep(ms(1));
    }
    assert_eq!(files::in_time(ms(5000), || 7), Some(7));
}

#[test]
fn while_it_is_open_the_folder_stays_where_it_is() {
    let place = Place::new();
    let (above, path, other) = (place.path("above"), place.path("above/noCUE"), place.path("other"));
    let folder = DataFolder::at(&path).unwrap();
    assert!(fs::rename(&path, &other).is_err());
    assert!(fs::rename(&above, &other).is_err());
    assert!(fs::remove_dir(&path).is_err());
    // What is in it can be changed, also through a second one.
    let second = DataFolder::at(&path).unwrap();
    fs::write(second.file("a"), "1").unwrap();
    fs::rename(folder.file("a"), folder.file("b")).unwrap();
    fs::remove_file(folder.file("b")).unwrap();
    drop(folder);
    assert!(fs::rename(&path, &other).is_err());
    drop(second);
    fs::rename(&path, &other).unwrap();
}

#[test]
fn there_is_one_lock_and_it_is_free_as_soon_as_its_file_closes() {
    let place = Place::new();
    let folder = place.folder();
    let first = folder.lock().unwrap().unwrap();
    assert!(place.folder().lock().unwrap_err().contains("running already"));
    drop(first);
    let second = folder.lock().unwrap().unwrap();
    // The lock outlives the folder it came from.
    drop(folder);
    assert!(place.folder().lock().is_err());
    drop(second);

    // Somebody who only takes a look is not another noCUE.
    let look = fs::OpenOptions::new().read(true).share_mode(7).open(place.path("running.lock")).unwrap();
    thread::spawn(move || {
        thread::sleep(ms(150));
        drop(look);
    });
    let start = Instant::now();
    assert!(place.folder().lock().is_ok() && start.elapsed() >= ms(100));

    // Something else is in its place, so there is no lock, but nobody is in the way either.
    fs::remove_file(place.path("running.lock")).unwrap();
    fs::create_dir(place.path("running.lock")).unwrap();
    assert!(place.folder().lock().unwrap().is_none());
}

#[test]
fn purge_deletes_what_is_ours_and_only_that() {
    let place = Place::new();
    let id = "0123456789abcdef0123456789abcdef";
    let ours = ["config.json", "config.bak", "config.damaged", "service.log", "service.log.old", "running.lock"];
    let write = || {
        for name in ours.map(String::from).into_iter().chain([format!("{id}.media"), format!("{id}.tmp")]) {
            place.write(&name, "x");
        }
    };
    write();
    let folder = place.folder();
    let running = folder.lock().unwrap();
    assert!(DataFolder::at(&place.0).unwrap().remove().is_err());
    assert_eq!(place.names().len(), 8);
    drop((running, folder));
    // Without a lock that works nobody knows who is using it.
    fs::remove_file(place.path("running.lock")).unwrap();
    fs::create_dir(place.path("running.lock")).unwrap();
    assert!(DataFolder::at(&place.0).unwrap().remove().unwrap_err().contains("nothing was deleted"));
    assert_eq!(place.names().len(), 8);
    fs::remove_dir(place.path("running.lock")).unwrap();

    let foreign = ["config.json.txt", "letter.media", "0123.tmp"];
    for name in foreign {
        place.write(name, "x");
    }
    assert!(DataFolder::at(&place.0).unwrap().remove().is_err());
    let mut left = foreign.map(String::from);
    left.sort();
    assert_eq!(place.names(), left);

    for name in foreign {
        fs::remove_file(place.path(name)).unwrap();
    }
    write();
    DataFolder::at(&place.0).unwrap().remove().unwrap();
    assert!(!place.0.exists());
}

#[test]
fn ids_are_random_and_the_data_belongs_to_all_users() {
    let ids: std::collections::HashSet<String> = (0..1000).map(|_| win::random_id().unwrap()).collect();
    assert!(ids.len() == 1000 && ids.iter().all(|id| nocue_core::store::is_media_id(id)));
    assert_eq!(Some(win::program_data().unwrap().into_os_string()), std::env::var_os("ProgramData"));
}
