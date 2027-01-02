// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, path::PathBuf, time::Duration};

use nocue_core::{
    limit::Stop,
    screen::{Background, Design, Element, Framing, MediaInfo, MediaLoader},
    sensor::ids,
};

use super::files::{self, Frame, Gif, Random};
use crate::{Loader, canvas::Pixel, designs, load, pack, unpack};

fn open(file: &[u8]) -> Result<(Design, Option<Vec<u8>>), String> {
    let result = unpack(file, &Stop::new());
    if let Err(message) = &result {
        assert!(message.ends_with('.') && message.len() < 120, "{message}");
    }
    result
}

const SECRET: &[u8] = b"GPS 48.8584 N 2.2945 E, A PHONE";

fn secrets(file: &[u8]) -> usize {
    file.windows(3).filter(|part| part == b"GPS").count()
}

/// Files of every kind with a secret in every place where one can be, and how many that are.
fn photos(orientation: u8) -> [(&'static str, Vec<u8>, usize); 5] {
    let picture = files::stripes(90, 60);
    let exif = [files::exif(orientation).as_slice(), SECRET].concat();

    let jpeg = |is_progressive: bool| {
        let segment = |mark: u8, content: &[u8]| [&[0xFF, mark], (content.len() as u16 + 2).to_be_bytes().as_slice(), content].concat();
        let mut file = files::jpeg_with(&picture, 90, |encoder| {
            encoder.set_progressive(is_progressive);
            encoder.add_app_segment(1, exif.clone()).unwrap();
            encoder.add_app_segment(13, [b"Photoshop 3.0\0", SECRET].concat()).unwrap();
            encoder.add_icc_profile(&files::wide_profile()).unwrap();
        });
        // A comment, also between the passes over a progressive picture.
        let last = file.windows(2).rposition(|pair| pair == [0xFF, 0xDA]).unwrap();
        file.splice(last..last, segment(0xFE, SECRET));
        // The colours of 9 x 1 pixels: what the photo looked like before somebody cut something off.
        let small = [b"JFIF\0\x01\x01\0\0\x01\0\x01\x09\x01".as_slice(), &SECRET[..27]].concat();
        file.splice(2..2, [segment(0xE0, &small), segment(0xFE, SECRET)].concat());
        // And the film of a phone behind the end.
        file.extend([b"\0\0\0\x18ftypmp42", SECRET].concat());
        file
    };

    let mut png = Vec::new();
    let mut info = png::Info::with_size(90, 60);
    (info.color_type, info.bit_depth) = (png::ColorType::Rgba, png::BitDepth::Eight);
    info.exif_metadata = Some(exif[6..].to_vec().into());
    info.icc_profile = Some(files::wide_profile().into());
    info.uncompressed_latin1_text.push(png::text_metadata::TEXtChunk::new("Comment", String::from_utf8_lossy(SECRET)));
    let mut writer = png::Encoder::with_info(&mut png, info).unwrap().write_header().unwrap();
    writer.write_chunk(png::chunk::ChunkType(*b"prVt"), SECRET).unwrap();
    writer.write_image_data(&picture).unwrap();
    drop(writer);
    png.extend(SECRET);

    let gif = Gif::new(90, 60, &files::COLORS)
        .frame(Frame::all(90, 60), |x, _| (x / 30) as u8)
        .frame(Frame { delay: 25, ..Frame::all(90, 60) }, |_, y| (y / 20) as u8);
    let mut gif = gif.file();
    let block = |head: &[u8]| [head, &[SECRET.len() as u8], SECRET, &[0]].concat();
    let after_the_colors = 13 + 768;
    gif.splice(after_the_colors..after_the_colors, [block(b"\x21\xFE"), block(b"\x21\xFF\x0BXMP DataXMP")].concat());
    gif.extend(SECRET);

    let still = files::webp(&picture, 90);
    let mut webp = files::animated_webp(90, 60, &[(still.clone(), 50), (still, 50)]);
    webp.extend([files::chunk(b"EXIF", &exif[6..]), files::chunk(b"XMP ", SECRET), files::chunk(b"PRVT", SECRET)].concat());
    webp[20] |= 0x0C;
    let size = (webp.len() as u32 - 8).to_le_bytes();
    webp[4..8].copy_from_slice(&size);
    webp.extend(SECRET);

    [("jpeg", jpeg(false), 6), ("progressive jpeg", jpeg(true), 6), ("png", png, 4), ("gif", gif, 3), ("webp", webp, 4)]
}

fn photo() -> Vec<u8> {
    let [(_, jpeg, _), ..] = photos(1);
    jpeg
}

#[test]
fn a_design_survives_the_journey() {
    for design in designs() {
        let file = pack(&design, None).unwrap();
        assert!(file.len() < 8000, "{}: {} bytes", design.name, file.len());
        assert_eq!(open(&file).unwrap(), (design, None));
    }
    let mut design = designs().remove(3);
    design.background =
        Background { media_id: Some("0".repeat(32)), framing: Framing { zoom: 130, x: 5, y: -9, turn: 12 }, dim: 30, ..design.background };
    let picture = files::png(&files::stripes(60, 40), 60);
    let (opened, with) = open(&pack(&design, Some(&picture)).unwrap()).unwrap();
    // It gets an id of its own when it is put into the library over there.
    design.background.media_id = None;
    assert_eq!((opened, with), (design, Some(picture)));
}

/// The serial number of a cooler is as good as a name.
#[test]
fn nothing_about_the_user_goes_with_it() {
    let sensors = [
        ("commander-core:A1B2C3/coolant", ids::COOLANT),
        ("lcd:X9/probe", ids::COOLER_PROBE),
        ("psu:77/12v", "12v"),
        (ids::CPU_LOAD, ids::CPU_LOAD),
    ];
    let elements = sensors.iter().map(|(id, _)| Element { sensor_id: id.to_string(), ..Element::default() }).collect();
    let file = pack(&Design { elements, ..Design::default() }, Some(&photo())).unwrap();
    let text = String::from_utf8_lossy(&file);
    for private in ["A1B2C3", "X9", "77/", "GPS", "PHONE"] {
        assert!(!text.contains(private), "{private}");
    }
    let (design, _) = open(&file).unwrap();
    assert!(design.elements.iter().zip(sensors).all(|(element, (_, neutral))| element.sensor_id == neutral));
}

/// Everything that can be seen of a picture.
fn look(file: &[u8]) -> (MediaInfo, Vec<(usize, Duration)>, Vec<Vec<Pixel>>) {
    let (info, media) = load::read(file, Framing::default(), &Stop::new(), 96 << 20).unwrap();
    let frame = |i: usize| {
        let mut pixels = vec![[0; 4]; 480 * 480];
        assert!(media.read(i, &mut pixels));
        pixels
    };
    let when = (0..40).map(|i| media.at(Duration::from_millis(i * 13))).collect();
    (info, when, (0..info.frame_count).map(frame).collect())
}

#[test]
fn a_picture_looks_the_same_without_its_secrets() {
    for orientation in [1, 3, 6, 7] {
        for (kind, file, places) in photos(orientation) {
            assert_eq!(secrets(&file), places, "{kind}");
            let clean = open(&pack(&Design::default(), Some(&file)).unwrap()).unwrap().1.unwrap();
            assert_eq!(secrets(&clean), 0, "{kind}");
            assert!(look(&clean) == look(&file), "{kind}, orientation {orientation}");
            // There is nothing left to take out.
            assert!(open(&pack(&Design::default(), Some(&clean)).unwrap()).unwrap().1 == Some(clean));
        }
    }
}

/// Then nobody knows what else is in it, and the user has to decide.
#[test]
fn a_picture_that_cannot_be_checked_is_not_given_away() {
    let jpeg = photo();
    for bad in [b"".as_slice(), b"BM a bitmap", &jpeg[..2], &jpeg[..jpeg.len() / 2], &[b"\xFF\xD8\0", jpeg.as_slice()].concat()] {
        let message = pack(&Design::default(), Some(bad)).unwrap_err();
        assert!(message.contains("personal details") && message.ends_with('.') && message.len() < 120, "{message}");
    }
    // Whatever is wrong with a file, it ends one way or the other.
    for (_, good) in files::small_files().into_iter().chain(photos(6).map(|(kind, file, _)| (kind, file))) {
        let mut random = Random(good.len() as u64);
        for round in 0..200 {
            let _ = pack(&Design::default(), Some(&files::damaged(&good, round, &mut random)));
        }
    }
}

/// Real files, read where they are, because no test file is as strange as what cameras and programs write:
/// `NOCUE_REAL_PICTURES=folder|folder cargo test --release -p nocue-screen real_pictures -- --nocapture`.
#[test]
fn real_pictures_can_be_given_away_too() {
    let _alone = super::alone();
    let folders = std::env::var("NOCUE_REAL_PICTURES").unwrap_or_default();
    let mut folders: Vec<PathBuf> = folders.split('|').filter(|folder| !folder.is_empty()).map(PathBuf::from).collect();
    let (mut given, mut before, mut after) = (0, 0, 0);
    while let Some(folder) = folders.pop() {
        for path in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let kind = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            if !["png", "jpg", "jpeg", "gif", "webp"].contains(&kind.as_str()) {
                continue;
            }
            let file = fs::read(&path).unwrap();
            if let Err(message) = Loader.inspect(&file, &Stop::new()) {
                println!("{}: {message}", path.display());
                continue;
            }
            let packed = pack(&Design::default(), Some(&file)).unwrap_or_else(|message| panic!("{}: {message}", path.display()));
            let clean = open(&packed).unwrap().1.unwrap();
            assert!(look(&clean) == look(&file), "{}", path.display());
            (given, before, after) = (given + 1, before + file.len(), after + clean.len());
        }
    }
    println!("{given} real pictures look the same, with {after} bytes instead of {before}");
}

fn with_json(json: &str) -> Vec<u8> {
    [b"noCUE design\n", (json.len() as u32).to_le_bytes().as_slice(), json.as_bytes()].concat()
}

/// As another program may write it, or somebody by hand: with ids that only mean something on another PC.
#[test]
fn what_comes_from_elsewhere_fits_in_here() {
    let picture = "0".repeat(32);
    let elements = r#"[{"sensorId":"commander-core:A1B2C3/coolant"},{"sensorId":"psu:77/12v"}]"#;
    let json = format!(r#"{{"version":1,"design":{{"background":{{"mediaId":"{picture}","dim":255}},"elements":{elements}}}}}"#);
    let (design, _) = open(&with_json(&json)).unwrap();
    assert_eq!((design.background.media_id, design.background.dim), (None, 100));
    assert_eq!(design.elements.iter().map(|element| element.sensor_id.as_str()).collect::<Vec<_>>(), [ids::COOLANT, "12v"]);
}

#[test]
fn refuses_what_is_not_a_design() {
    let _alone = super::alone();
    assert_ne!(crate::EXTENSION, "nocue", "reserved for backups");
    assert!(open(b"").unwrap_err().contains(&format!(".{}.", crate::EXTENSION)));
    let good = pack(&designs()[0], None).unwrap();
    for (file, part) in [
        (b"".as_slice(), "not a noCUE design"),
        (b"{\"version\":1}", "not a noCUE design"),
        (b"noCUE design\n", "damaged"),
        (b"noCUE design\n\xFF\xFF\xFF\xFF{}", "damaged"),
        (&good[..good.len() - 1], "damaged"),
    ] {
        assert!(open(file).unwrap_err().contains(part));
    }
    assert!(open(&with_json(r#"{"version":2,"design":{"elements":"something new"}}"#)).unwrap_err().contains("Update noCUE"));
    assert!(open(&with_json(r#"{"design":{}}"#)).unwrap_err().contains("damaged"));
    assert!(
        open(&with_json(&format!(r#"{{"version":1,"design":{}{}}}"#, "[".repeat(50_000), "]".repeat(50_000))))
            .unwrap_err()
            .contains("damaged")
    );
    let too_long = format!(r#"{{"version":1,"x":"{}"}}"#, "x".repeat(300 << 10));
    assert!(open(&with_json(&too_long)).unwrap_err().contains("damaged"));
    // Something else in place of the picture, or a picture that breaks off.
    let picture = photo();
    for bad in [b"MZ\x90\0 a program".as_slice(), &picture[..picture.len() / 2]] {
        assert!(open(&[good.as_slice(), bad].concat()).is_err());
    }
    // More than the largest picture and all the rest together.
    let mut long = good;
    long.resize(33 << 20, 0);
    assert!(open(&long).unwrap_err().contains("too large"));
}

/// Every design that gets through is within the limits.
#[test]
fn damaged_files_do_no_harm() {
    let good = pack(&designs()[2], Some(&files::png(&files::stripes(30, 20), 30))).unwrap();
    let mut random = Random(1);
    let mut opened = 0;
    for round in 0..if cfg!(debug_assertions) { 300 } else { 4000 } {
        if let Ok((design, _)) = open(&files::damaged(&good, round, &mut random)) {
            assert_eq!(design.clone().within_limits(), design);
            opened += 1;
        }
    }
    assert!(opened > 0);
}

#[test]
fn a_stop_ends_it() {
    let stop = Stop::new();
    stop.request();
    let file = pack(&Design::default(), Some(&photo())).unwrap();
    assert_eq!(unpack(&file, &stop), Err("Stopped.".into()));
}
