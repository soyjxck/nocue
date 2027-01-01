// SPDX-License-Identifier: GPL-3.0-or-later
use crate::logic::{advice::Notifications, alarms::Order};
pub struct Toasts;
impl Toasts {
    pub fn new(_: fn(&str)) -> Self {
        Self
    }
    pub fn state(&self) -> Notifications {
        Notifications::Refused
    }
    pub fn carry_out(&self, _: &Order) -> bool {
        false
    }
}
