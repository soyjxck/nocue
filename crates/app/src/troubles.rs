// SPDX-License-Identifier: GPL-3.0-or-later
//! Remembers what went wrong in the app, for a bug report. Of a panic only the place in the code: messages can hold the names of files,
//! and those can hold the name of a person.

use std::{
    collections::VecDeque,
    panic,
    sync::{Mutex, PoisonError},
};

static RECENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
const KEPT: usize = 20;

pub fn watch() {
    let usual = panic::take_hook();
    panic::set_hook(Box::new(move |details| {
        if let Some(place) = details.location() {
            keep(format!("{}:{}", short(place.file()), place.line()));
        }
        usual(details);
    }));
}

/// For what the user can't see but a bug report should mention. It must not name anybody. The same thing is noted only once.
#[cfg(windows)]
pub fn note(problem: String) {
    let is_known = RECENT.lock().unwrap_or_else(PoisonError::into_inner).contains(&problem);
    if !is_known {
        keep(problem);
    }
}

fn keep(problem: String) {
    let mut recent = RECENT.lock().unwrap_or_else(PoisonError::into_inner);
    recent.push_back(problem);
    while recent.len() > KEPT {
        recent.pop_front();
    }
}

/// The last parts are enough to find a file. The ones before can hold the name of whoever built the program.
fn short(file: &str) -> String {
    let parts: Vec<_> = file.split(['/', '\\']).collect();
    parts[parts.len().saturating_sub(3)..].join("/")
}

/// Empty when there was no trouble.
pub fn report() -> String {
    let recent = RECENT.lock().unwrap_or_else(PoisonError::into_inner);
    if recent.is_empty() { String::new() } else { format!("App problems:\n{}", recent.iter().cloned().collect::<Vec<_>>().join("\n")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_name_nobody() {
        assert_eq!(short(r"C:\Users\somebody\.cargo\registry\src\index\example-1.2.3\src\api.rs"), "example-1.2.3/src/api.rs");
        assert_eq!(short("main.rs"), "main.rs");
    }
}
