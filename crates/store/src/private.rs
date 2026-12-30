// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps private text out of the log, which users attach to bug reports.
//!
//! What `Log::keep_out` was told is hidden wherever it turns up. The rest is a second net for messages of Windows and of drivers: paths,
//! accounts, addresses and serial numbers, recognised by their looks. It would rather hide too much than too little.

const HIDDEN: &str = "[hidden]";

/// Shorter ones are hidden only as words, or a user called Al would take half the log away.
const SHORT: usize = 4;

/// One line, whatever was in it.
pub fn clean<'a>(line: &str, private: impl IntoIterator<Item = &'a String>) -> String {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let mut text: String = line.chars().map(|c| if breaks(c) { ' ' } else { c }).collect();
    // The longest first, or a serial number that begins like another one would only be hidden in part.
    let mut secrets: Vec<&String> = private.into_iter().collect();
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in secrets {
        text = hide(&text, secret);
    }
    hide_by_looks(&text).trim().into()
}

fn hide(text: &str, secret: &str) -> String {
    let is_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let short = secret.chars().count() < SHORT;
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars();
    while !rest.as_str().is_empty() {
        let found = after(rest.as_str(), secret);
        match found.filter(|after| !short || !(is_word(out.chars().next_back()) || is_word(after.chars().next()))) {
            Some(after) => {
                out.push_str(HIDDEN);
                rest = after.chars();
            }
            None => out.extend(rest.next()),
        }
    }
    out
}

/// What follows `secret` if `text` begins with it, in capitals or not.
fn after<'a>(text: &'a str, secret: &str) -> Option<&'a str> {
    let mut rest = text.chars();
    secret
        .chars()
        .all(|wanted| rest.next().is_some_and(|c| c == wanted || c.to_lowercase().eq(wanted.to_lowercase())))
        .then_some(rest.as_str())
}

fn hide_by_looks(text: &str) -> String {
    let (text, path) = match path_start(text) {
        // It may contain spaces, so there is no telling where it ends.
        Some(at) => (text.get(..at).unwrap_or_default(), HIDDEN),
        None => (text, ""),
    };
    let mut value_follows = false;
    let words = text.split(' ').map(|word| {
        let kind = kind_of(word, value_follows);
        value_follows = matches!(kind, Word::Label);
        if matches!(kind, Word::Private) { HIDDEN } else { word }
    });
    words.collect::<Vec<_>>().join(" ") + path
}

/// `C:\`, `\\server` or `\\?\hid#...`, `/home/` and `/users/`.
fn path_start(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let is_drive = |&(at, three): &(usize, &[u8])| {
        let inside_a_word = at.checked_sub(1).and_then(|before| bytes.get(before)).is_some_and(u8::is_ascii_alphanumeric);
        matches!(three, [b'a'..=b'z', b':', b'\\' | b'/']) && !inside_a_word
    };
    let drive = bytes.windows(3).enumerate().find(is_drive).map(|(at, _)| at);
    [r"\\", "/home/", "/users/"].iter().filter_map(|start| lower.find(start)).chain(drive).min()
}

enum Word {
    Plain,
    /// Announces a value: "serial", "user:".
    Label,
    Private,
}

fn kind_of(word: &str, value_follows: bool) -> Word {
    let lower = word.to_ascii_lowercase();
    let word = lower.trim_start_matches(|c: char| !c.is_alphanumeric());
    if value_follows && !word.is_empty() && !matches!(word, "number" | "number:" | "no" | "no." | "is") {
        return Word::Private;
    }
    if value_follows {
        return Word::Label;
    }
    // "user" alone is an everyday word. A serial number needs no colon.
    for (label, alone) in [("serialnumber", true), ("serial", true), ("s/n", true), ("username", false), ("user", false)] {
        let Some(rest) = word.strip_prefix(label) else { continue };
        let value = rest.trim_start_matches([':', '=', '#']);
        if value.len() < rest.len() {
            return if value.is_empty() { Word::Label } else { Word::Private };
        }
        if rest.is_empty() && alone {
            return Word::Label;
        }
    }
    let is_address = word.split_once('@').is_some_and(|(name, place)| !name.is_empty() && !place.is_empty());
    let is_account = word.contains('\\') || word.starts_with("s-1-");
    let is_device = ["commander-core:", "lcd:", "hid:"].iter().any(|kind| word.split_once(kind).is_some_and(|(_, id)| !id.is_empty()));
    let is_number = |part: &str| part.len() >= 12 && part.bytes().all(|byte| byte.is_ascii_hexdigit());
    if is_address || is_account || is_device || word.split(|c: char| !c.is_alphanumeric()).any(is_number) {
        Word::Private
    } else {
        Word::Plain
    }
}
