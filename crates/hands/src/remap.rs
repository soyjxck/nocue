// SPDX-License-Identifier: GPL-3.0-or-later
//! Session-only, unmodified key taps. Register only selected Windows hotkeys
//! while the requested program is in front. No typing goes through the service,
//! job storage, macro recorder or an input hook.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

use crate::{
    lock,
    output::{Desktop, Session, Stroke},
    scan::Code,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypingMap {
    program: String,
    keys: BTreeMap<u16, u16>,
}

fn ordinary(text: &str) -> Result<u16, &'static str> {
    let text = text.trim().to_ascii_uppercase();
    match text.as_bytes() {
        [n @ (b'A'..=b'Z' | b'0'..=b'9')] => Ok((*n).into()),
        b"LEFT" => Ok(0x25),
        b"UP" => Ok(0x26),
        b"RIGHT" => Ok(0x27),
        b"DOWN" => Ok(0x28),
        _ => Err("Use A–Z, 0–9 or arrow names on both sides."),
    }
}

impl TypingMap {
    /// A program name and a list of one-way mappings, for example game.exe: J=Left, L=Right.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const PROGRAM: &str = "Use a program name and keys, like game.exe: A=B.";
        if text.len() > 512 {
            return Err("Use a shorter map.");
        }
        let (program, rules) = text.split_once(':').ok_or(PROGRAM)?;
        let program = program.trim().to_ascii_lowercase();
        if program.len() > 255
            || !program.ends_with(".exe")
            || program.len() <= 4
            || program.starts_with('.')
            || program.contains(['<', '>', '"', '/', '\\', '|', '?', '*'])
            || program.chars().any(char::is_control)
            || matches!(program.as_str(), "nocue.exe" | "explorer.exe" | "winlogon.exe" | "logonui.exe" | "consent.exe")
        {
            return Err("Choose an app by its .exe name, without the path.");
        }
        let mut keys = BTreeMap::new();
        for rule in rules.split(',') {
            let (source, target) = rule.split_once('=').ok_or(PROGRAM)?;
            let (source, target) = (ordinary(source)?, ordinary(target)?);
            if keys.insert(source, target).is_some() {
                return Err("Choose each input key only once.");
            }
            if keys.len() > 16 {
                return Err("Choose up to 16 input keys.");
            }
        }
        // A simulated key must never be able to trigger another registration.
        if keys.values().any(|key| keys.contains_key(key)) {
            return Err("An output key cannot also be an input. Remove any swaps or chains.");
        }
        Ok(Self { program, keys })
    }

    pub fn program(&self) -> &str {
        &self.program
    }
}

/// Operations on the registration thread only. A callback receives just the
/// virtual key of a matching, unmodified hotkey. No keyboard stream is needed.
pub(crate) trait Hotkeys {
    fn in_front(&self, program: &str) -> bool;
    fn register(&self, key: u16) -> bool;
    fn unregister(&self, key: u16) -> bool;
    fn next_hotkey(&self) -> Result<Option<u16>, ()>;
    fn modified(&self) -> bool;
}

pub(crate) struct Remaps {
    pub owner: String,
    pub map: TypingMap,
    enabled: Arc<AtomicBool>,
    error: Arc<Mutex<Option<&'static str>>>,
    worker: JoinHandle<()>,
}

impl Remaps {
    pub fn start(owner: String, map: TypingMap, desktop: Arc<dyn Desktop>) -> Result<Self, &'static str> {
        let enabled = Arc::new(AtomicBool::new(true));
        let error = Arc::new(Mutex::new(None));
        let on = enabled.clone();
        let issue = error.clone();
        let rules = map.clone();
        let worker = thread::Builder::new()
            .name("typing keys".into())
            .spawn(move || {
                if let Err(message) = run(&*desktop, &on, &rules) {
                    *lock(&issue) = Some(message);
                }
                on.store(false, Ordering::Release);
            })
            .map_err(|_| "Windows could not start key remapping.")?;
        Ok(Self { owner, map, enabled, error, worker })
    }

    pub fn status(&self) -> Result<bool, &'static str> {
        if let Some(message) = *lock(&self.error) {
            return Err(message);
        }
        Ok(self.enabled.load(Ordering::Acquire) && !self.worker.is_finished())
    }

    pub fn stop(&self) {
        self.enabled.store(false, Ordering::Release);
    }

    pub fn finish(self) {
        self.stop();
        let _ = self.worker.join();
    }
}

struct Registered<'a> {
    desk: &'a dyn Desktop,
    keys: Vec<u16>,
}

impl Registered<'_> {
    fn clear(&mut self) -> Result<(), &'static str> {
        while let Some(key) = self.keys.pop() {
            if !self.desk.unregister(key) {
                // Thread exit also removes every registration Windows still owns.
                return Err("Windows could not release a key. Remapping stopped.");
            }
        }
        Ok(())
    }
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

fn run(desk: &dyn Desktop, enabled: &AtomicBool, map: &TypingMap) -> Result<(), &'static str> {
    let session = desk.session();
    let mut active = Registered { desk, keys: Vec::new() };
    let on = || enabled.load(Ordering::Acquire);
    while on() && matches!(session, Session::Active(_)) && desk.session() == session {
        if desk.in_front(&map.program) {
            if active.keys.is_empty() {
                for &key in map.keys.keys() {
                    if !on() {
                        return Ok(());
                    }
                    if !desk.register(key) {
                        return Err("A key is already in use. Remapping stopped. Choose another input.");
                    }
                    active.keys.push(key);
                }
            }
        } else {
            active.clear()?;
        }
        let Some(key) = desk.next_hotkey().map_err(|_| "Windows stopped sending shortcuts. Remapping stopped.")? else { continue };
        let Some(&target) = map.keys.get(&key) else { continue };
        // A queued hotkey belongs to its old window. Never replay it into
        // another program or turn a key into a system shortcut on a late modifier.
        if active.keys.is_empty() || !on() || desk.session() != session || !desk.in_front(&map.program) || desk.modified() {
            continue;
        }
        let key = Code::Virtual(target);
        let up = Stroke { key, down: false };
        match desk.input(&[Stroke { key, down: true }, up]) {
            2 => {}
            n => {
                if n == 1 {
                    desk.input(&[up]);
                }
                return Err("Windows blocked a key press. Remapping stopped.");
            }
        }
    }
    Ok(())
}
