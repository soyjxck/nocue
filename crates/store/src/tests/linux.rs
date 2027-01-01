// SPDX-License-Identifier: GPL-3.0-or-later
use std::{collections::HashSet, fs, os::unix::fs::PermissionsExt};

use nocue_core::store::{CoolerMemory, is_media_id};

use super::Place;
use crate::{DataFolder, allowed, win};

#[test]
fn there_is_one_lock_and_it_is_free_as_soon_as_its_file_closes() {
    let place = Place::new();
    let folder = place.folder();
    let first = folder.lock().unwrap();
    assert_eq!(place.folder().lock().unwrap_err(), "Another noCUE is running already.");
    drop(first);
    let second = folder.lock().unwrap();
    // The lock outlives the folder it came from, and somebody who only takes a look is not another noCUE.
    drop(folder);
    assert!(place.folder().lock().is_err());
    drop(second);
    let _look = fs::File::open(place.path("service.lock")).unwrap();
    assert!(place.folder().lock().unwrap().is_some());
    // A lock that cannot work is no reason to start without one.
    fs::remove_file(place.path("service.lock")).unwrap();
    fs::create_dir(place.path("service.lock")).unwrap();
    assert!(place.folder().lock().unwrap_err().contains("cannot be locked"));
}

#[test]
fn a_folder_that_others_can_open_is_named_and_left_alone() {
    let place = Place::new();
    let path = place.path("state/nocue");
    DataFolder::at(&path).unwrap();
    let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(), 0o700);
    for open in [0o750, 0o705, 0o701] {
        fs::set_permissions(&path, fs::Permissions::from_mode(open)).unwrap();
        let error = DataFolder::at(&path).unwrap_err();
        assert!(error.contains("state/nocue") && error.contains("0700"), "{error}");
        assert_eq!(mode(), open);
    }
    place.write("file", "x");
    assert!(DataFolder::at(&place.path("file")).unwrap_err().contains("file"));
}

#[test]
fn nobody_else_can_read_what_is_saved() {
    let place = Place::new();
    let folder = place.folder();
    allowed::write_to(&folder, &CoolerMemory::default()).unwrap();
    drop(folder.lock().unwrap());
    for name in place.names() {
        assert_eq!(fs::metadata(place.path(&name)).unwrap().permissions().mode() & 0o777, 0o600, "{name}");
    }
}

#[test]
fn consent_is_kept_and_damage_is_an_error_and_not_nothing() {
    let place = Place::new();
    let folder = place.folder();
    assert_eq!(allowed::read_from(&folder), Ok(CoolerMemory::default()));
    let mut memory = CoolerMemory { allowed: [("link-hub:1".to_owned(), true), ("x".to_owned(), false)].into(), ..Default::default() };
    memory.pending.insert("x".into());
    allowed::write_to(&folder, &memory).unwrap();
    assert_eq!(allowed::read_from(&place.folder()).as_ref(), Ok(&memory));
    assert_eq!(place.names(), ["consent.json"]);
    // What would be too long to read again is refused, and the last good answer stays.
    let long = CoolerMemory { allowed: [("x".repeat(256 * 1024), true)].into(), ..Default::default() };
    assert!(allowed::write_to(&folder, &long).is_err());
    assert_eq!(allowed::read_from(&folder), Ok(memory));
    for damaged in ["", "{", "[]", r#"{"allowed":7}"#] {
        place.write("consent.json", damaged);
        assert!(allowed::read_from(&folder).is_err(), "{damaged}");
    }
}

#[test]
fn ids_are_random() {
    let ids: HashSet<String> = (0..1000).map(|_| win::random_id().unwrap()).collect();
    assert!(ids.len() == 1000 && ids.iter().all(|id| is_media_id(id)));
}
