// SPDX-License-Identifier: GPL-3.0-or-later
//! Which coolers noCUE may control, once more and apart from the settings: in the registry, where it can be read at once, and also when the data
//! folder is gone or damaged. Whoever frees the coolers after a crash goes by it.
use nocue_core::store::CoolerMemory;
use std::io;

use crate::win::{Root, delete_value, read_text, write_text};

/// Setup keeps something there as well.
const KEY: &str = r"SOFTWARE\noCUE";
const COOLERS: &str = "Coolers";
/// Of UTF-16. Far more than the settings have room for.
const MAX_BYTES: usize = 256 * 1024;

/// The service keeps it for the whole PC. Somebody who only tries noCUE in console mode may have no right to do that, and then it is theirs alone.
const ROOTS: [Root; 2] = [Root::Machine, Root::User];

/// Empty if there never was one. Errors are for the log.
pub fn read() -> Result<CoolerMemory, String> {
    read_from(&ROOTS, KEY)
}

/// In one step: whoever reads it meanwhile gets all of the old ones or all of these.
pub fn write(allowed: &CoolerMemory) -> Result<(), String> {
    write_to(&ROOTS, KEY, allowed)
}

/// For whoever deletes everything that noCUE has kept.
pub fn forget() -> Result<(), String> {
    forget_in(&ROOTS, KEY)
}

fn failed(error: &io::Error) -> String {
    format!("The registry cannot be used: {error}")
}

fn decode(text: &str) -> Result<CoolerMemory, String> {
    // Earlier services wrote just the map of explicit answers.
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(text).map(|allowed| CoolerMemory { allowed, ..Default::default() }))
        .map_err(|_| "What the registry says about the coolers is damaged.".into())
}

fn read_from(roots: &[Root], key: &str) -> Result<CoolerMemory, String> {
    for &root in roots {
        if let Some(text) = read_text(root, key, COOLERS, MAX_BYTES).map_err(|e| failed(&e))? {
            return decode(&text);
        }
    }
    Ok(CoolerMemory::default())
}

fn write_to(roots: &[Root], key: &str, allowed: &CoolerMemory) -> Result<(), String> {
    let text = serde_json::to_string(allowed).map_err(|e| e.to_string())?;
    if text.encode_utf16().count() >= MAX_BYTES / 2 {
        return Err("Too many coolers to keep the recovery record.".into());
    }
    let mut result = Err("There is no registry.".into());
    for &root in roots {
        result = write_text(root, key, COOLERS, &text).map_err(|e| failed(&e));
        if result.is_ok() {
            break;
        }
    }
    result
}

fn forget_in(roots: &[Root], key: &str) -> Result<(), String> {
    // In every place, also after one where it did not work.
    let results: Vec<_> = roots.iter().map(|&root| delete_value(root, key, COOLERS).map_err(|e| failed(&e))).collect();
    results.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::delete_key;

    #[test]
    fn recovery_format_keeps_old_answers_and_separates_revoked_control() {
        let mut record = decode(r#"{"a":true,"b":false}"#).unwrap();
        assert_eq!(record.allowed, [("a".into(), true), ("b".into(), false)].into());
        assert!(record.pending.is_empty());
        record.pending.insert("b".into());
        assert_eq!(decode(&serde_json::to_string(&record).unwrap()).unwrap(), record);
        for broken in ["[]", "{}", r#"{"allowed":{},"pending":false}"#, r#"{"pending":["a"]}"#] {
            assert_eq!(decode(broken).is_ok(), broken == "{}");
        }
    }

    /// A key of its own, below the one of the user who runs the tests.
    struct Key(String);
    impl Key {
        fn new() -> Self {
            Self(format!(r"SOFTWARE\noCUE.Tests\{}", crate::win::random_id().unwrap()))
        }
    }
    impl Drop for Key {
        fn drop(&mut self) {
            let _ = delete_key(Root::User, &self.0);
            // Only if no other test is running.
            let _ = delete_key(Root::User, r"SOFTWARE\noCUE.Tests");
        }
    }

    #[test]
    fn it_is_kept_and_forgotten() {
        let (key, user) = (Key::new(), [Root::User]);
        assert_eq!(read_from(&user, &key.0), Ok(CoolerMemory::default()));
        let allowed = [("commander-pro:ÄB\"C".to_owned(), true), ("link-hub:1".to_owned(), false)].into();
        let mut allowed = CoolerMemory { allowed, ..Default::default() };
        for n in 0..300 {
            allowed.allowed.insert(format!("{n}{}", "x".repeat(200)), n % 2 == 0);
            if n % 50 == 0 {
                assert_eq!(write_to(&user, &key.0, &allowed), Ok(()));
                assert_eq!(read_from(&user, &key.0).as_ref(), Ok(&allowed));
            }
        }
        assert_eq!(write_to(&user, &key.0, &CoolerMemory::default()), Ok(()));
        assert_eq!(read_from(&user, &key.0), Ok(CoolerMemory::default()));
        write_text(Root::User, &key.0, "Of somebody else", "stays").unwrap();
        assert_eq!((forget_in(&user, &key.0), forget_in(&user, &key.0)), (Ok(()), Ok(())), "also if there is nothing to forget");
        assert!(read_text(Root::User, &key.0, COOLERS, MAX_BYTES).unwrap().is_none());
        assert_eq!(read_text(Root::User, &key.0, "Of somebody else", MAX_BYTES).unwrap().as_deref(), Some("stays"));
    }

    /// An empty answer would mean that noCUE may never have had any.
    #[test]
    fn what_cannot_be_read_is_an_error_and_not_nothing() {
        let (key, user) = (Key::new(), [Root::User]);
        for damaged in ["", "{", "[]", r#"{"a":1}"#, &format!("{{{}}}", " ".repeat(MAX_BYTES))] {
            write_text(Root::User, &key.0, COOLERS, damaged).unwrap();
            assert!(read_from(&user, &key.0).is_err(), "{damaged:.20}");
        }
        crate::win::write_number(Root::User, &key.0, COOLERS, 7).unwrap();
        assert!(read_from(&user, &key.0).is_err());
    }

    /// Whoever has no right to write for the whole PC writes for himself.
    #[test]
    fn the_first_that_works_is_used() {
        let (key, allowed) = (Key::new(), CoolerMemory { allowed: [("a".to_owned(), true)].into(), ..Default::default() });
        // Not even an administrator can write there.
        let roots = [Root::Nowhere, Root::User];
        assert!(write_to(&roots[..1], &key.0, &allowed).is_err());
        assert_eq!(write_to(&roots, &key.0, &allowed), Ok(()));
        assert_eq!(read_from(&[Root::User], &key.0), Ok(allowed));
    }
}
