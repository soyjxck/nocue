// SPDX-License-Identifier: GPL-3.0-or-later
use crate::app::{App, Core};
#[derive(Default)]
pub struct Updates {
    pub due: Option<std::time::Duration>,
    pub message: String,
    pub starting_setup: bool,
}
impl Updates {
    pub fn enabled(&self) -> bool {
        false
    }
    pub fn mode(&self) -> &'static str {
        "off"
    }
    pub fn previews(&self) -> bool {
        false
    }
    pub fn available(&self) -> bool {
        false
    }
    pub fn action(&self) -> String {
        String::new()
    }
    pub fn change(_: &mut Core, _: Option<&str>, _: Option<bool>) {}
    pub fn poll(_: &mut Core) {}
    pub fn check(_: &mut Core, _: bool) {}
    pub fn install(_: &mut App) {}
    pub fn explicit_quit(&mut self) {}
    pub fn on_exit(&self) -> Result<(), String> {
        Ok(())
    }
}
