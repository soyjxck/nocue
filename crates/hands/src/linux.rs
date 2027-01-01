// SPDX-License-Identifier: GPL-3.0-or-later
//! No synthetic input or global hotkeys in Linux sessions.
use crate::{
    output::{Desktop, Session, Stroke},
    remap::Hotkeys,
};
use nocue_core::key::Press;
pub(crate) struct Platform;
impl Hotkeys for Platform {
    fn in_front(&self, _: &str) -> bool {
        false
    }
    fn register(&self, _: u16) -> bool {
        false
    }
    fn unregister(&self, _: u16) -> bool {
        false
    }
    fn next_hotkey(&self) -> Result<Option<u16>, ()> {
        Err(())
    }
    fn modified(&self) -> bool {
        false
    }
}
impl Desktop for Platform {
    fn session(&self) -> Session {
        Session::Away
    }
    fn elevated_foreground(&self) -> bool {
        false
    }
    fn input(&self, _: &[Stroke]) -> usize {
        0
    }
    fn move_mouse(&self, _: i16, _: i16) {}
    fn volume(&self, _: Press) {}
    fn open(&self, _: &str) {}
}
