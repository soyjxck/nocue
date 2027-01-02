// SPDX-License-Identifier: GPL-3.0-or-later
// RGB packet layout from OpenLinkHub src/devices/cc/cc.go writeColor (GPL-3.0-or-later).
use crate::{data, model::Board};
use nocue_bragi::{File, Wire};
use nocue_core::option::{DeviceOption, OptionValue};
use nocue_core::{
    color::Rgb,
    device::{
        CoolingChannel, CoolingDevice, CoolingReading, Device, DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Duties, LedZone,
        LightingDevice,
    },
    limit::Limit,
};
use nocue_custody::Seat;
use std::{
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

struct State {
    software: bool,
    pending_fans: u8,
    first_probe: Option<usize>,
}

impl State {
    fn change_mode(&mut self, mode: DeviceMode) {
        self.software = mode == DeviceMode::Software;
        self.pending_fans = 0;
    }
}

pub(super) struct Commander {
    wire: Wire,
    seat: Seat,
    board: Board,
    options: Vec<DeviceOption>,
    identity: DeviceIdentity,
    channels: Vec<CoolingChannel>,
    zones: Vec<LedZone>,
    leds: usize,
    state: Mutex<State>,
    waiting: AtomicUsize,
    last_frame: Mutex<Option<FrameTime>>,
}

const FPS: u32 = 30;

#[derive(Clone, Copy)]
struct FrameTime {
    sent: Instant,
    due: Instant,
}

impl FrameTime {
    fn ready(self, now: Instant) -> bool {
        // Permit an early tick, but keep the accumulated lead under control if a caller
        // ignores max_fps. A minimum gap alone would allow a sustained 40 fps.
        now.duration_since(self.sent) >= Duration::from_millis(25) && self.due.saturating_duration_since(now) <= Duration::from_millis(40)
    }

    fn advance(previous: Option<Self>, sent: Instant) -> Self {
        let due = previous.map_or(sent, |p| p.due.max(sent)) + Duration::from_secs(1) / FPS;
        Self { sent, due }
    }
}

impl Commander {
    pub fn new(
        wire: Wire,
        seat: Seat,
        identity: DeviceIdentity,
        channels: Vec<CoolingChannel>,
        zones: Vec<LedZone>,
        board: Board,
        options: Vec<DeviceOption>,
    ) -> Self {
        let leds = zones.iter().map(|z| z.count).sum();
        let state = State { software: true, pending_fans: 0, first_probe: None };
        let (state, waiting, last_frame) = (Mutex::new(state), AtomicUsize::new(0), Mutex::new(None));
        Self { wire, seat, identity, channels, zones, leds, state, waiting, last_frame, board, options }
    }

    fn acquire(&self, limit: &Limit, lighting: bool) -> DeviceResult<Option<MutexGuard<'_, State>>> {
        let start = Instant::now();
        loop {
            self.wire.check(limit)?;
            if lighting && (self.waiting.load(Ordering::Acquire) != 0 || start.elapsed() >= Duration::from_millis(15)) {
                return Ok(None);
            }
            match self.state.try_lock() {
                Ok(state) => return Ok(Some(state)),
                Err(TryLockError::Poisoned(e)) => return Ok(Some(e.into_inner())),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }

    fn cooling(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, State>> {
        // Publish intent before blocking so the next lighting packet must yield.
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Release);
            }
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let _intent = Waiting(&self.waiting);
        self.acquire(limit, false)?.ok_or_else(|| DeviceError::timeout("The cooler is busy."))
    }
}

impl Device for Commander {
    fn options(&self) -> Vec<DeviceOption> {
        self.options.clone()
    }
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn close(&self) {
        // First, because closing a handle can take as long as Windows likes.
        self.seat.leave();
        self.wire.close();
    }
}

impl CoolingDevice for Commander {
    fn channels(&self) -> &[CoolingChannel] {
        &self.channels
    }

    fn is_unidentified_port(&self, index: u8) -> bool {
        if self.has_coolant() || !self.channels.iter().any(|c| c.index == index) {
            return false;
        }
        let id = format!("port{}.kind", usize::from(index) + 1);
        self.options.iter().any(|option| option.id == id && matches!(&option.value, OptionValue::Choice(value) if value == "unknown"))
    }

    fn has_coolant(&self) -> bool {
        self.board.has_coolant()
    }

    fn mode(&self, limit: &Limit) -> DeviceResult<DeviceMode> {
        let mut state = self.cooling(limit)?;
        let mode = self.wire.call(limit).mode()?;
        if state.software != (mode == DeviceMode::Software) {
            state.change_mode(mode);
        }
        Ok(mode)
    }

    fn set_mode(&self, mode: DeviceMode, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.cooling(limit)?;
        // Even a missing acknowledgement can mean the controller reset its endpoint handles.
        state.change_mode(DeviceMode::Onboard);
        match mode {
            DeviceMode::Software => self.seat.take(),
            // Whatever comes of it, this was the last command. From now on others may look after it.
            DeviceMode::Onboard => self.seat.leave(),
        }
        let stamp = self.seat.stamp();
        self.wire.call(limit).set_mode(mode)?;
        match mode {
            DeviceMode::Onboard => self.seat.confirm(stamp),
            DeviceMode::Software => state.software = true,
        }
        Ok(())
    }

    fn read(&self, limit: &Limit) -> DeviceResult<CoolingReading> {
        let mut state = self.cooling(limit)?;
        let State { pending_fans, first_probe, .. } = &mut *state;
        data::sample(&mut self.wire.call(limit), &self.channels, pending_fans, first_probe, self.board)
    }

    fn set_duties(&self, duties: &Duties, limit: &Limit) -> DeviceResult<Duties> {
        self.wire.check(limit)?;
        if self.channels.is_empty() && duties.is_empty() {
            return Ok(Duties::new());
        }
        let data = data::duties(&self.channels, duties)?;
        let _held = self.cooling(limit)?;
        self.wire.call(limit).passing(File::DUTIES, &data)?;
        Ok(duties.clone())
    }

    fn lights(self: Arc<Self>) -> Option<Arc<dyn LightingDevice>> {
        if self.leds == 0 { None } else { Some(self) }
    }
}

impl LightingDevice for Commander {
    fn zones(&self) -> &[LedZone] {
        &self.zones
    }
    fn led_count(&self) -> usize {
        self.leds
    }
    fn max_fps(&self) -> u32 {
        FPS
    }

    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        if frame.len() != self.leds {
            return Err(DeviceError::not_allowed(format!("Expected {} colours.", self.leds)));
        }
        let mut last = match self.last_frame.try_lock() {
            Ok(lock) => lock,
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
        };
        if last.is_some_and(|t| !t.ready(Instant::now())) {
            return Ok(());
        }

        let Some(held) = self.acquire(limit, true)? else { return Ok(()) };
        if !held.software {
            return Ok(());
        }
        drop(held);
        let bytes: Vec<_> = frame.iter().flat_map(|c| [c.r, c.g, c.b]).collect();
        let now = Instant::now();
        if self.wire.frame(File::RGB, &bytes, limit)? {
            *last = Some(FrameTime::advance(*last, now));
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn sustained_early_ticks_stay_at_thirty_fps_with_room_for_jitter() {
    let start = Instant::now();
    let mut last = None;
    let mut frames = 0;
    for tick in 0..400 {
        let now = start + Duration::from_millis(25 * tick);
        if last.is_none_or(|t: FrameTime| t.ready(now)) {
            last = Some(FrameTime::advance(last, now));
            frames += 1;
        }
    }
    assert!((300..=302).contains(&frames));
}
