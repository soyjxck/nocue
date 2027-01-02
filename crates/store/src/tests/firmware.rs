// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

use nocue_core::firmware::{FirmwareStore, FirmwareTarget};

use super::Place;
#[cfg(windows)]
use crate::DataFolder;
use crate::FileFirmware;

fn target() -> FirmwareTarget {
    FirmwareTarget { id: "mouse:AB12345".into(), pid: 0x1BAC, version: "1.6.26".into() }
}

#[test]
fn restart_keeps_only_the_last_committed_decision() {
    let place = Place::new();
    let open = || FileFirmware::open(Some(place.folder()));
    let mouse = target();
    assert_eq!(open().load(), Ok(None));
    open().save(&mouse).unwrap();
    place.write("firmware.new", b"incomplete clear");
    assert_eq!(open().load().unwrap().as_ref(), Some(&mouse));
    open().clear_if(&mouse).unwrap();
    assert_eq!(open().load(), Ok(None));
    assert_eq!(place.names(), ["firmware.pause"]);
    let cleared = fs::read(place.path("firmware.pause")).unwrap();
    assert!(!cleared.windows(mouse.id.len()).any(|w| w == mouse.id.as_bytes()));
}

#[test]
fn no_folder_or_a_damaged_pause_never_means_resume() {
    let unavailable = FileFirmware::open(None);
    assert!(unavailable.load().is_err());
    assert!(unavailable.save(&target()).is_err());
    assert!(unavailable.clear_if(&target()).is_err());
    let place = Place::new();
    let store = FileFirmware::open(Some(place.folder()));
    store.save(&target()).unwrap();
    let mut altered = fs::read(place.path("firmware.pause")).unwrap();
    // The identity is still syntactically valid, but one letter of the serial changed.
    let index = altered.windows(7).position(|part| part == b"AB12345").unwrap();
    altered[index] = b'C';
    for data in [altered, vec![], vec![b'x'; 4097], b"null".to_vec()] {
        place.write("firmware.pause", &data);
        let error = store.load().unwrap_err();
        assert!(!error.contains("12345") && !error.contains("firmware.pause"));
        assert!(store.clear_if(&target()).is_err());
        assert!(store.save(&target()).is_err());
        assert_eq!(fs::read(place.path("firmware.pause")).unwrap(), data);
    }
}

#[test]
fn a_pause_cannot_be_replaced_by_another_device() {
    let place = Place::new();
    let store = FileFirmware::open(Some(place.folder()));
    let cooler = FirmwareTarget { pid: 0x0C32, ..target() };
    assert!(store.save(&cooler).is_err());
    assert_eq!(store.load(), Ok(None));
    store.save(&target()).unwrap();
    let other = FirmwareTarget { id: "mouse:BC12345".into(), ..target() };
    assert!(store.save(&other).is_err());
    assert!(store.clear_if(&other).is_err());
    assert!(store.clear_if(&FirmwareTarget { version: "1.6.27".into(), ..target() }).is_err());
    assert_eq!(store.load(), Ok(Some(target())));
    let second = FileFirmware::open(Some(place.folder()));
    second.clear_if(&target()).unwrap();
    assert!(store.clear_if(&target()).is_err());
    second.save(&other).unwrap();
    assert!(store.clear_if(&target()).is_err());
    assert_eq!(second.load(), Ok(Some(other)));
}

#[test]
fn a_failed_commit_preserves_the_existing_pause() {
    let place = Place::new();
    let store = FileFirmware::open(Some(place.folder()));
    store.save(&target()).unwrap();
    #[cfg(windows)]
    {
        let _held = fs::OpenOptions::new().read(true).share_mode(1).open(place.path("firmware.pause")).unwrap();
        assert!(store.clear_if(&target()).is_err());
    }
    #[cfg(target_os = "linux")]
    {
        // Linux permits rename over an open file. Fail the final replace only
        // after verifying that the new record was written beside the old one.
        let before = fs::read(place.path("firmware.pause")).unwrap();
        let committed = std::cell::Cell::new(false);
        let result = crate::firmware::publish_with(&place.folder(), b"replacement", |next, current| {
            assert_eq!(fs::read(current).unwrap(), before);
            assert!(fs::read(next).unwrap().starts_with(b"replacement"));
            committed.set(true);
            Err(std::io::ErrorKind::PermissionDenied.into())
        });
        assert!(committed.get() && result.is_err());
    }
    assert_eq!(store.load(), Ok(Some(target())));
    assert_eq!(place.names(), ["firmware.pause"]);
}

#[test]
fn a_stale_temporary_link_is_never_truncated_and_uninstall_owns_only_our_files() {
    let place = Place::new();
    place.write("keep", b"unrelated");
    fs::hard_link(place.path("keep"), place.path("firmware.new")).unwrap();
    FileFirmware::open(Some(place.folder())).save(&target()).unwrap();
    assert_eq!(place.names(), ["firmware.pause", "keep"]);
    assert_eq!(place.read("keep"), "unrelated");
    #[cfg(windows)]
    {
        place.write("firmware.new", b"incomplete");
        assert!(DataFolder::at(&place.0).unwrap().remove().is_err());
        assert_eq!(place.names(), ["keep"]);
        assert_eq!(place.read("keep"), "unrelated");
    }
}
