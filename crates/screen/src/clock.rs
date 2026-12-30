// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use nocue_core::screen::WallClock;

/// The time as it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock {
    pub time: String,
    /// "AM" or "PM", or nothing for 24 hours.
    pub half_day: &'static str,
    pub date: String,
    pub second: u8,
}

impl Clock {
    pub fn new(now: WallClock, is_24_hour: bool) -> Self {
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let day = DAYS[usize::from(now.weekday) % 7];
        let month = MONTHS[(usize::from(now.month) + 11) % 12];
        let hour = if now.hour.is_multiple_of(12) { 12 } else { now.hour % 12 };
        Self {
            time: if is_24_hour { format!("{:02}:{:02}", now.hour, now.minute) } else { format!("{hour}:{:02}", now.minute) },
            half_day: if is_24_hour {
                ""
            } else if now.hour < 12 {
                "AM"
            } else {
                "PM"
            },
            date: format!("{day} {} {month}", now.day),
            second: now.second.min(59),
        }
    }
}

pub fn until_next_second(now: WallClock) -> Duration {
    Duration::from_secs(1).saturating_sub(Duration::from_millis(now.millisecond.into())).max(Duration::from_millis(1))
}

pub fn until_next_minute(now: WallClock) -> Duration {
    until_next_second(now) + Duration::from_secs(u64::from(59 - now.second.min(59)))
}
