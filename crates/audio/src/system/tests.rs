// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::DIALOGUE;

const ID: &str = "{DCBA4321-11FF-22A1-0001-998877665544}";
const OTHER: &str = "{aaaa1111-2222-3333-4444-555566667777}";

#[test]
fn exactly_one_post_mix_section_preserves_original_bytes() {
    for base in ["", "\u{feff}# Théâtre\r\n", "Device: all\nInclude: example.txt", "# no trailing newline"] {
        let first = format!("{base}{}", Section::new(ID, DIALOGUE).unwrap().render());
        let (old, section) = inspect(&first).unwrap();
        let item = section.unwrap();
        assert_eq!(old, base);
        assert_eq!(item.name, "Dialogue");
        assert_eq!(item.guid, ID.to_ascii_lowercase());
        assert!(item.render().contains("Stage: post-mix\r\nChannel: all\r\nPreamp: -3 dB"));
        let second = format!("{old}{}", Section::new(OTHER, DIALOGUE).unwrap().render());
        assert_eq!(second.matches("Device: {").count(), 1);
        assert!(!second.contains(&item.guid));
        assert_eq!(inspect(&second).unwrap().0.as_bytes(), base.as_bytes());
    }
}

#[test]
fn malformed_names_guid_injection_and_arbitrary_commands_cannot_be_activated() {
    for bad in ["", "all", "headset", "{}", "{00000000-0000-0000-0000-000000000000}", &format!("{ID}; all"), &format!("{ID}\nInclude: foo")]
    {
        assert!(Section::new(bad, DIALOGUE).is_err());
    }
    for bad in [
        DIALOGUE.replace("Dialogue", "Headset\nDevice: all"),
        DIALOGUE.replace("post-mix", "capture"),
        format!("{DIALOGUE}Include: other.txt\n"),
        DIALOGUE.replace("Preamp: -3", "Preamp: 3"),
    ] {
        assert!(Section::new(ID, &bad).is_err());
    }
}

#[test]
fn a_modified_or_moved_section_cannot_be_removed() {
    let block = Section::new(ID, DIALOGUE).unwrap().render();
    for damaged in [
        format!("{block}{block}"),
        format!("{block}Preamp: -1 dB"),
        block.replace("post-mix", "capture"),
        block.replace(&ID.to_ascii_lowercase(), OTHER),
        block.replace("Dialogue", "Other"),
        block.replace(END, ""),
        block.replace(BEGIN, ""),
        block.replace("begin v1", "begin v2"),
        format!("# comment\0{block}"),
        "x".repeat(LIMIT + 1),
    ] {
        assert!(inspect(&damaged).is_err());
    }
}

#[test]
fn scratch_config_round_trip_preserves_both_backups_and_rejects_a_stale_preview() {
    // Only synthetic files under this project's target directory, never an installed audio configuration.
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target").join(format!("audio-test-{}-{stamp}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let path = folder.join("config.txt");
    let base = "\u{feff}Preamp: -2 dB\r\n# prior state";
    let next = format!("{base}{}", Section::new(ID, DIALOGUE).unwrap().render());
    fs::write(&path, base).unwrap();
    assert!(commit(&path, "stale", &next).is_err());
    assert!(commit(&path, base, &format!("{next}extra")).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), base);
    let first = commit(&path, base, &next).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), next);
    let second = commit(&path, &next, base).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), base);
    assert_eq!(fs::read_to_string(&first).unwrap(), base);
    assert_eq!(fs::read_to_string(&second).unwrap(), next);
    for own in [first, second, path] {
        fs::remove_file(own).unwrap()
    }
    fs::remove_dir(folder).unwrap();
}
