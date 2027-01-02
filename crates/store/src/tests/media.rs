// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::{
    any::Any,
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    ipc::{MAX_MEDIA_BYTES, MediaItem},
    limit::Stop,
    screen::{MediaInfo, MediaLoader, ScreenMedia},
    store::{MediaLibrary, is_media_id},
};

use super::{Gate, Place, ms, no_log, until};
use crate::{
    FileMedia,
    media::{Limits, is_file},
};

const GOOD: u8 = 1;
const BAD: u8 = 2;
const CRASHES: u8 = 3;
/// Takes until somebody asks it to stop.
const ENDLESS: u8 = 4;
/// Takes until the gate opens, and does not listen.
const STUBBORN: u8 = 5;

/// Decides by the first byte.
#[derive(Default)]
pub(super) struct Loader {
    gate: Gate,
    at_work: AtomicUsize,
    most_at_work: AtomicUsize,
}

impl MediaLoader for Loader {
    fn load(&self, _: &[u8], _: &Stop) -> Result<Arc<dyn ScreenMedia>, String> {
        unreachable!()
    }

    fn inspect(&self, file: &[u8], stop: &Stop) -> Result<MediaInfo, String> {
        self.most_at_work.fetch_max(self.at_work.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        match file[0] {
            ENDLESS => _ = stop.wait(super::LONG),
            STUBBORN => self.gate.pass(),
            _ => thread::sleep(ms(1)),
        }
        self.at_work.fetch_sub(1, Ordering::SeqCst);
        match file[0] {
            BAD => Err("This picture is damaged.".into()),
            CRASHES => panic!("a mistake in a decoder"),
            _ => Ok(MediaInfo { width: 10, height: 20, frame_count: 3 }),
        }
    }
}

fn _object_safe(media: &dyn ScreenMedia) -> &dyn Any {
    media.as_any()
}

const LIMITS: Limits = Limits { pictures: 256, bytes: 1 << 30, check: Duration::from_secs(10), patience: Duration::from_secs(10) };

fn open_with(place: &Place, limits: Limits) -> (FileMedia, Arc<Loader>) {
    let loader = Arc::new(Loader::default());
    (FileMedia::with(Some(place.folder()), loader.clone(), no_log(), limits), loader)
}

fn open(place: &Place) -> FileMedia {
    open_with(place, LIMITS).0
}

fn add(media: &FileMedia, name: &str, content: &[u8]) -> Result<MediaItem, String> {
    media.add(name, content.to_vec(), &Stop::new())
}

#[test]
fn pictures_come_back_as_they_were_and_in_order() {
    let place = Place::new();
    let media = open(&place);
    assert_eq!(media.list().unwrap(), []);
    let large: Vec<u8> = [GOOD].into_iter().chain((0..3_000_000u32).map(|n| (n % 253) as u8)).collect();
    let contents = [vec![GOOD, 7], vec![GOOD, 9], large, vec![GOOD]];
    let items = contents.clone().map(|content| add(&media, "picture.png", &content).unwrap());
    assert_eq!((items[0].width, items[0].height, items[0].frame_count, items[0].bytes), (10, 20, 3, 2));
    assert!(items.iter().all(|item| is_media_id(&item.id)) && items[0].id != items[1].id);

    media.remove(&items[1].id).unwrap();
    let kept = [items[0].clone(), items[2].clone(), items[3].clone()];
    for media in [media, open(&place)] {
        assert_eq!(media.list().unwrap(), kept);
        for (item, content) in items.iter().zip(&contents) {
            let found = media.get(&item.id);
            if item.id == items[1].id {
                assert!(found.unwrap_err().contains("not in the library"));
            } else {
                assert!(found.unwrap() == *content);
            }
        }
        assert!(media.remove(&items[1].id).is_err());
    }
    // One more after a restart comes last.
    let media = open(&place);
    let last = add(&media, "last.gif", &[GOOD]).unwrap();
    assert_eq!(open(&place).list().unwrap().last(), Some(&last));
    let mut names: Vec<String> = kept.iter().chain([&last]).map(|item| item.id.clone() + ".media").collect();
    names.sort();
    assert_eq!(place.names(), names);
}

#[test]
fn nothing_a_user_writes_becomes_a_path() {
    let place = Place::new();
    let media = open(&place);
    let real = add(&media, "Mein Bild \u{1F408} (1).png", &[GOOD]).unwrap();
    let names = ["../config.json", r"C:\Temp\a.png", r"\\server\share\file", "picture.png:stream", "..", ".", "", "  ", "a\nb", "a\0b"];
    for name in names.map(String::from).into_iter().chain(["x".repeat(151)]) {
        assert!(add(&media, &name, &[GOOD]).unwrap_err().contains("Rename"), "{name}");
        assert!(media.get(&name).is_err() && media.remove(&name).is_err());
    }
    let id = &real.id;
    for near in [id.to_uppercase(), format!("{id}.media"), format!("{id} "), format!("./{id}"), id[..31].into()] {
        assert!(media.get(&near).is_err() && media.remove(&near).is_err(), "{near}");
        assert!(!is_media_id(&near));
    }
    for (name, ours) in
        [(format!("{id}.media"), true), (format!("{id}.tmp"), true), (format!("{id}.txt"), false), ("a.media".into(), false)]
    {
        assert_eq!(is_file(&name), ours, "{name}");
    }
    assert_eq!((media.list().unwrap(), place.names()), (vec![real.clone()], vec![format!("{id}.media")]));
}

#[test]
fn what_the_loader_refuses_leaves_nothing_behind() {
    let place = Place::new();
    let (media, loader) = open_with(&place, Limits { pictures: 1, ..LIMITS });
    for (content, reason) in
        [(vec![BAD], "damaged"), (vec![CRASHES], "cannot read"), (vec![], "32 MB"), (vec![GOOD; MAX_MEDIA_BYTES + 1], "32 MB")]
    {
        let error = add(&media, "a.png", &content).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    assert!(place.names().is_empty() && media.list().unwrap().is_empty());
    // The only place in this library is still free.
    let largest = vec![GOOD; MAX_MEDIA_BYTES];
    let item = add(&media, "a.png", &largest).unwrap();
    assert!(media.get(&item.id).unwrap() == largest);
    assert_eq!(loader.at_work.load(Ordering::SeqCst), 0);
}

#[test]
fn a_loader_that_takes_long_or_never_ends_holds_up_nobody_else() {
    let place = Place::new();
    let (media, loader) = open_with(&place, Limits { check: ms(300), patience: ms(300), pictures: 3, ..LIMITS });
    let first = add(&media, "first", &[GOOD, 1]).unwrap();
    let second = add(&media, "second", &[GOOD, 2]).unwrap();
    thread::scope(|scope| {
        let stubborn = scope.spawn(|| add(&media, "third", &[STUBBORN]));
        until("the loader", || loader.at_work.load(Ordering::SeqCst) == 1);
        let start = Instant::now();
        assert_eq!(media.list().unwrap().len(), 2);
        assert_eq!(media.get(&first.id).unwrap(), [GOOD, 1]);
        media.remove(&second.id).unwrap();
        assert!(start.elapsed() < ms(200), "{:?}", start.elapsed());
        assert!(stubborn.join().unwrap().unwrap_err().contains("too long"));
    });
    // It is still at work, although nobody waits for it, so the next picture has to wait. For a while.
    assert_eq!(loader.at_work.load(Ordering::SeqCst), 1);
    assert!(add(&media, "fourth", &[GOOD]).unwrap_err().contains("another picture"));
    loader.gate.open();
    until("the loader", || loader.at_work.load(Ordering::SeqCst) == 0);
    assert!(add(&media, "fifth", &[GOOD]).is_ok() && add(&media, "sixth", &[GOOD]).is_ok());
    assert!(add(&media, "seventh", &[GOOD]).unwrap_err().contains("full"));
}

#[test]
fn a_stop_ends_the_wait_for_a_picture() {
    let place = Place::new();
    let (media, loader) = open_with(&place, LIMITS);
    let stop = Stop::new();
    thread::scope(|scope| {
        let add = || scope.spawn(|| media.add("a", vec![ENDLESS], &stop));
        let both = [add(), add()];
        until("the loader", || loader.at_work.load(Ordering::SeqCst) == 1);
        let start = Instant::now();
        stop.request();
        for call in both {
            assert!(call.join().unwrap().unwrap_err().contains("stopping"));
        }
        assert!(start.elapsed() < Duration::from_secs(2));
    });
    until("the loader", || loader.at_work.load(Ordering::SeqCst) == 0);
    assert!(place.names().is_empty());
}

#[test]
fn a_full_library_stays_within_its_limits_however_many_come_at_once() {
    for limits in [Limits { pictures: 5, ..LIMITS }, Limits { bytes: 549, ..LIMITS }] {
        let place = Place::new();
        let (media, loader) = open_with(&place, limits);
        let added: usize = thread::scope(|scope| {
            let calls: Vec<_> = (0..12).map(|_| scope.spawn(|| add(&media, "a", &[GOOD; 100]))).collect();
            calls.into_iter().map(|call| call.join().unwrap()).filter(Result::is_ok).count()
        });
        assert_eq!((added, media.list().unwrap().len(), place.names().len()), (5, 5, 5));
        assert_eq!(loader.most_at_work.load(Ordering::SeqCst), 1);
        media.remove(&media.list().unwrap()[0].id).unwrap();
        assert!(add(&media, "a", &[GOOD; 100]).is_ok());
        assert!(add(&media, "a", &[GOOD; 100]).unwrap_err().contains("full"));
    }
}

#[test]
fn a_damaged_file_is_left_out_and_left_alone() {
    let place = Place::new();
    let media = open(&place);
    let items: Vec<MediaItem> = (0..7).map(|n| add(&media, &format!("{n}"), &[GOOD, n]).unwrap()).collect();
    drop(media);
    let path = |n: usize| place.path(&(items[n].id.clone() + ".media"));
    let content = fs::read(path(0)).unwrap();
    fs::write(path(1), &content[..content.len() - 1]).unwrap();
    fs::write(path(2), [&content[..], b"more"].concat()).unwrap();
    fs::write(path(3), b"").unwrap();
    // The right content under a wrong name, and a head that promises too much.
    fs::write(path(4), &content).unwrap();
    fs::write(path(5), [&content[..8], &[0xFF; 4], &content[12..]].concat()).unwrap();
    place.write("fedcba9876543210fedcba9876543210.tmp", "half a picture");
    place.write("notes.txt", "not ours");
    let media = open(&place);
    assert_eq!(media.list().unwrap(), [items[0].clone(), items[6].clone()]);
    until("the cleaning", || !place.names().iter().any(|name| name.ends_with(".tmp")));
    assert_eq!(place.names().len(), 8);

    // Damage and loss while the library is open.
    fs::write(path(0), b"noCUE-1\n").unwrap();
    assert!(media.get(&items[0].id).unwrap_err().contains("could not be read"));
    fs::remove_file(path(6)).unwrap();
    assert!(media.get(&items[6].id).unwrap_err().contains("not in the library"));
    media.remove(&items[6].id).unwrap();
    assert!(add(&media, "new", &[GOOD]).is_ok());
}

#[test]
fn a_picture_that_cannot_be_deleted_is_not_hidden() {
    let place = Place::new();
    let media = open(&place);
    let items = [add(&media, "a", &[GOOD]).unwrap(), add(&media, "b", &[GOOD]).unwrap()];
    let name = items[0].id.clone() + ".media";
    #[cfg(windows)]
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(place.path(&name)).unwrap();
    #[cfg(target_os = "linux")]
    let held = place.block(&name);
    assert!(media.remove(&items[0].id).unwrap_err().contains("could not be deleted"));
    assert_eq!(media.list().unwrap(), items);
    drop(held);
    media.remove(&items[0].id).unwrap();
    assert_eq!(media.list().unwrap(), items[1..]);
}

#[test]
fn a_place_is_free_only_when_the_picture_is_really_gone() {
    let place = Place::new();
    let media = open_with(&place, Limits { pictures: 1, ..LIMITS }).0;
    let item = add(&media, "a", &[GOOD]).unwrap();
    let name = item.id.clone() + ".media";
    #[cfg(windows)]
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(place.path(&name)).unwrap();
    #[cfg(target_os = "linux")]
    let held = place.block(&name);
    thread::scope(|scope| {
        let removing = scope.spawn(|| media.remove(&item.id));
        while !removing.is_finished() {
            assert!(add(&media, "b", &[GOOD]).unwrap_err().contains("full"));
        }
        assert!(removing.join().unwrap().is_err());
    });
    assert_eq!(media.list().unwrap(), std::slice::from_ref(&item));
    drop(held);
    media.remove(&item.id).unwrap();
    assert!(add(&media, "b", &[GOOD]).is_ok());
}

#[test]
#[cfg(windows)]
fn pictures_in_use_at_the_start_are_not_left_out() {
    let place = Place::new();
    let media = open(&place);
    let items: Vec<MediaItem> = (0..4).map(|n| add(&media, &format!("{n}"), &[GOOD, n]).unwrap()).collect();
    drop(media);
    let hold = |item: &MediaItem| fs::OpenOptions::new().read(true).share_mode(0).open(place.path(&(item.id.clone() + ".media"))).unwrap();
    let held = [hold(&items[0]), hold(&items[2])];
    let media = open(&place);
    thread::sleep(ms(300));
    drop(held);
    assert_eq!(media.list().unwrap(), items);
}

#[test]
fn without_a_folder_there_is_no_library() {
    let media = FileMedia::open(None, Arc::new(Loader::default()), no_log());
    for error in [media.list().unwrap_err(), add(&media, "a", &[GOOD]).unwrap_err(), media.get("a").unwrap_err()] {
        assert!(error.contains("not available"), "{error}");
    }
}
