// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from OpenLinkHub, src/devices/{m75WU,k70core,vanguard96}/*.go (backendListener, getListenerData) and
// src/devices/{slipstream/slipstream,slipstreamV2/slipstreamV2}.go (backendListener), by Nikola Jurkovic, GPL-3.0-or-later:
// https://github.com/jurkovic-nikola/OpenLinkHub
// Tilt codes from the same project's src/devices/{m65rgbultra,m65rgbultraWU,darkstarWU,slipstream}/*.go,
// backendListener, TriggerMousedKeyAssignment and the tilt entries in the default key assignments.
//! What a device says without being asked. That comes on a collection of its own, so nobody has to open the keyboard or the mouse itself, and
//! listening does not get in the way of a question.
//!
//! **These reports hold what the user types.** They are looked at here and forgotten. No message and no log may ever contain a byte of them.
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    hid::HidConnection,
    limit::Limit,
};

use crate::model::{Speech, Tilt};

/// One bit for each key or button, by its number. Set as long as it is down.
pub(crate) type Pressed = [u8; 20];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    Keys(Pressed),
    /// Steps of the dial, to the right if positive.
    Turned(i8),
    Tilted(Tilt),
    /// A property has changed by itself, such as the battery.
    Changed {
        property: u16,
        value: [u8; 2],
    },
}

/// Who says what: 0 for the device itself, otherwise its number behind the receiver.
pub(crate) fn understand(report: &[u8], speech: Speech) -> Option<(u8, Heard)> {
    let (id, report) = report.split_first()?;
    let device = *report.first()?;
    let start = match speech {
        Speech::First => 1,
        Speech::Session { .. } => 3,
    };
    let (kind, rest) = report.get(start..)?.split_first()?;
    let heard = match kind {
        1 => Heard::Changed { property: u16::from_le_bytes(*rest.first_chunk()?), value: *rest.get(2..)?.first_chunk()? },
        2 => Heard::Keys(*rest.first_chunk()?),
        5 => Heard::Turned(rest.get(2)?.cast_signed()),
        // Only these V1 mice, on the cable or behind SLIPSTREAM, use the four discrete codes.
        9 if speech == Speech::First && *id == 0 && report.len() == 64 => {
            let code = u32::from_le_bytes(*rest.get(1..)?.first_chunk()?);
            Heard::Tilted(match code {
                1 => Tilt::Forward,
                257 => Tilt::Back,
                513 => Tilt::Left,
                769 => Tilt::Right,
                _ => return None,
            })
        }
        _ => return None,
    };
    Some((device, heard))
}

pub(crate) trait Listener: Send + Sync {
    fn hear(&self, report: &[u8]);
    /// Several times a second, whether there is anything to hear or not.
    fn tick(&self);
    /// The device is gone.
    fn lost(&self);
}

/// A thread that listens until it is stopped, the device is gone or nobody is interested any more.
pub(crate) struct Ear {
    hid: Arc<dyn HidConnection>,
    is_done: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

const TURN: Duration = Duration::from_millis(100);

impl Ear {
    pub fn button_reports(&self) -> bool {
        let info = self.hid.info();
        (info.usage_page, info.usage, info.input_len) == (0xff42, 2, 65) && !self.is_done.load(SeqCst)
    }

    pub fn start(hid: Box<dyn HidConnection>, listener: Weak<dyn Listener>) -> DeviceResult<Self> {
        let hid: Arc<dyn HidConnection> = hid.into();
        let is_done = Arc::<AtomicBool>::default();
        let (ear, done) = (hid.clone(), is_done.clone());
        let thread = thread::Builder::new().name("noCUE keys".into()).spawn(move || listen(&*ear, &done, &listener));
        let thread = thread.map_err(|_| DeviceError::bad_reply("Windows has no thread left to listen to the buttons."))?;
        Ok(Self { hid, is_done, thread: Some(thread) })
    }

    /// Ends it, and waits for that unless it is the thread itself that wants to.
    pub fn stop(mut self, limit: &Limit) {
        self.end();
        let Some(thread) = self.thread.take().filter(|thread| thread.thread().id() != thread::current().id()) else { return };
        while !thread.is_finished() && !limit.remaining().is_zero() {
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn end(&self) {
        self.is_done.store(true, SeqCst);
        self.hid.close();
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        self.end();
    }
}

fn listen(hid: &dyn HidConnection, is_done: &AtomicBool, listener: &Weak<dyn Listener>) {
    let mut report = vec![0; hid.info().input_len];
    while !is_done.load(SeqCst) {
        let start = Instant::now();
        let heard = hid.read(&mut report, &Limit::time_only(TURN));
        // Only now, so that a device that nobody needs any more does not stay for the sake of its listener.
        let Some(listener) = listener.upgrade() else { break };
        match heard {
            Ok(count) => listener.hear(report.get(..count).unwrap_or_default()),
            Err(e) if e.is_lost() => {
                if !is_done.load(SeqCst) {
                    listener.lost();
                }
                break;
            }
            Err(e) => {
                let pause = if e.fault == Fault::Timeout { Duration::from_millis(1) } else { TURN };
                if start.elapsed() < pause {
                    thread::sleep(pause);
                }
            }
        }
        listener.tick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: Speech = Speech::Session { number: 1, has_login: true };

    #[test]
    fn reports_of_both_wrappings() {
        let mut keys = [0; 20];
        keys[0] = 0x80;
        // slipstream.go: data[1] is the kind, the keys follow. k70core.go: the dial at data[4].
        assert_eq!(understand(&[&[0, 2, 2], &keys[..], &[0; 40]].concat(), Speech::First), Some((2, Heard::Keys(keys))));
        assert_eq!(understand(&[0, 0, 5, 0, 0, 255, 0], Speech::First), Some((0, Heard::Turned(-1))));
        // m75WU.go: data[2] == 0x0f, the level at data[4].
        let battery = Heard::Changed { property: 0x0F, value: [0x20, 3] };
        assert_eq!(understand(&[0, 1, 1, 0x0F, 0, 0x20, 3, 0], Speech::First), Some((1, battery)));
        // vanguard96.go, slipstreamV2.go: everything two bytes later.
        assert_eq!(understand(&[&[0, 1, 1, 1, 2], &keys[..], &[0; 40]].concat(), NEW), Some((1, Heard::Keys(keys))));
        assert_eq!(understand(&[0, 0, 1, 0, 5, 0, 0, 1], NEW), Some((0, Heard::Turned(1))));
        let online = Heard::Changed { property: 0x36, value: [2, 0] };
        assert_eq!(understand(&[0, 0, 1, 2, 1, 0x36, 0, 2, 0], NEW), Some((0, online)));
    }

    #[test]
    fn anything_else_is_nothing() {
        for speech in [Speech::First, NEW] {
            for kind in 0..=255u8 {
                for len in 0..30usize {
                    let report: Vec<u8> = [0, 1, kind, kind, kind].into_iter().chain([0xFF; 30]).take(len).collect();
                    let heard = understand(&report, speech);
                    assert!(heard.is_none() || matches!(kind, 1 | 2 | 5));
                }
            }
        }
    }
}
