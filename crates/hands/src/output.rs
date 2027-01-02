// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;

use nocue_core::key::Press;

use crate::scan::{Code, code};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(target_os = "linux", allow(dead_code, reason = "noCUE presses no keys on Linux, so it never asks who is there"))]
pub(crate) enum Session {
    Away,
    Locked(u32),
    Active(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stroke {
    pub key: Code,
    pub down: bool,
}

pub(crate) trait Desktop: crate::remap::Hotkeys + Send + Sync {
    fn session(&self) -> Session;
    fn elevated_foreground(&self) -> bool;
    /// The number of events Windows accepted, in order.
    fn input(&self, strokes: &[Stroke]) -> usize;
    fn move_mouse(&self, x: i16, y: i16);
    fn volume(&self, press: Press);
    fn open(&self, target: &str);
}

pub(crate) fn volume(p: Press) -> bool {
    matches!(p, Press::Mute | Press::VolumeDown | Press::VolumeUp)
}

pub(crate) type Held = Vec<Code>;

pub(crate) struct Keyboard {
    pub desktop: Arc<dyn Desktop>,
    // A modifier may belong to more than one chord, even on different devices.
    owners: Vec<(Code, usize)>,
    // Windows may have switched desktops before we can send the final Up.
    pending: Vec<Code>,
}

impl Keyboard {
    pub fn new(desktop: Arc<dyn Desktop>) -> Self {
        Self { desktop, owners: vec![], pending: vec![] }
    }

    pub fn down(&mut self, held: &mut Held, press: Press) {
        let Some(key) = code(press) else { return };
        if volume(press) && self.desktop.elevated_foreground() {
            self.desktop.volume(press);
            return;
        }
        if let Some((_, count)) = self.owners.iter_mut().find(|(k, _)| *k == key) {
            *count += 1;
        } else {
            if self.desktop.input(&[Stroke { key, down: true }]) != 1 {
                // UIPI may deny input even if the foreground window just changed.
                if volume(press) {
                    self.desktop.volume(press);
                }
                return;
            }
            self.pending.retain(|old| *old != key);
            self.owners.push((key, 1));
        }
        held.push(key);
    }

    fn release(&mut self, key: Code) {
        if self.desktop.input(&[Stroke { key, down: false }]) != 1 && !self.pending.contains(&key) {
            self.pending.push(key);
        }
    }

    /// A repeat has no new owner. Only the original Down needs an Up.
    pub fn repeat_volume(&self, held: &Held, press: Press) {
        if let Some(&key) = held.first()
            && !self.desktop.elevated_foreground()
            && self.desktop.input(&[Stroke { key, down: true }]) == 1
        {
            return;
        }
        self.desktop.volume(press);
    }

    fn let_go(&mut self, key: Code) {
        if let Some(i) = self.owners.iter().position(|&(k, _)| k == key) {
            if self.owners[i].1 > 1 {
                self.owners[i].1 -= 1;
            } else {
                self.owners.remove(i);
                self.release(key);
            }
        }
    }

    pub fn up(&mut self, held: &mut Held, press: Press) {
        if let Some(key) = code(press)
            && let Some(i) = held.iter().rposition(|&k| k == key)
        {
            self.let_go(held.remove(i));
        }
    }

    pub fn release_keys(&mut self, held: &mut Held) {
        while let Some(key) = held.pop() {
            self.let_go(key);
        }
    }

    pub fn release_all(&mut self) {
        while let Some((key, _)) = self.owners.pop() {
            self.release(key);
        }
    }

    pub fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn retry(&mut self) {
        for key in std::mem::take(&mut self.pending) {
            self.release(key);
        }
    }

    pub fn click(&mut self, keys: &[Press]) {
        let mut held = Held::new();
        for &key in keys {
            self.down(&mut held, key);
        }
        self.release_keys(&mut held);
    }

    pub fn text(&mut self, text: &str) {
        // One batch keeps surrogate pairs and the down/up of each unit together.
        let strokes: Vec<_> = text
            .encode_utf16()
            .flat_map(|unit| {
                let key = Code::Unicode(unit);
                [Stroke { key, down: true }, Stroke { key, down: false }]
            })
            .collect();
        let accepted = self.desktop.input(&strokes);
        if accepted % 2 == 1
            && let Some(last) = strokes.get(accepted - 1)
        {
            self.release(last.key);
        }
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.release_all();
        self.retry();
    }
}
