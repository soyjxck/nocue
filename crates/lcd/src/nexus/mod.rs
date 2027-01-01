// SPDX-License-Identifier: GPL-3.0-or-later
// Protocol from OpenLinkHub by Nikola Jurkovic, src/devices/devices.go and src/devices/nexus/nexus.go,
// renderImageToBytes, setupLCD, transfer and Stop (GPL-3.0-or-later).
// https://github.com/jurkovic-nikola/OpenLinkHub
mod dashboard;
mod design;
mod font;
mod layout;
mod touch;
mod widgets;

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Fault, Found, ScreenDevice},
    hid::{HidInfo, HidSystem},
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
    screen::WallClock,
    sensor::SensorSnapshot,
    state::DeviceKind,
};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crate::{
    CORSAIR, key,
    screen::packets,
    wire::{PACKET, Turn, Wire},
};

const PRODUCT: u16 = 0x1b8e;
const NAME: &str = "iCUE NEXUS";

struct Registration {
    identity: DeviceIdentity,
    present: AtomicBool,
    info: HidInfo,
    listener: AtomicBool,
    view: Mutex<layout::View>,
}

impl Registration {
    fn view(&self) -> std::sync::MutexGuard<'_, layout::View> {
        self.view.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

type OpenStrips = Arc<Mutex<HashMap<String, Arc<Registration>>>>;

/// A separate family so the status strip is independent of the round LCD controls.
/// Register this family or a clone for both screens and keys. Display and touch are separate opt-ins.
#[derive(Clone)]
pub struct NexusFamily {
    hid: Arc<dyn HidSystem>,
    paths: OpenStrips,
}

impl NexusFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self { hid, paths: Arc::default() }
    }

    fn look(&self) -> DeviceResult<Vec<(String, HidInfo)>> {
        let mut devices = self.hid.enumerate(CORSAIR)?;
        // Interface zero may also have an input-only touch collection. The output report
        // includes the leading ID. The firmware feature is 32 bytes plus a possible ID.
        devices.retain(|d| {
            d.vendor_id == CORSAIR
                && d.product_id == PRODUCT
                && d.interface.unwrap_or(0) == 0
                && d.output_len == PACKET
                && matches!(d.feature_len, 32 | 33)
        });
        devices.sort_by(|a, b| a.path.cmp(&b.path));
        devices.dedup_by(|a, b| a.path.eq_ignore_ascii_case(&b.path));
        let serials: Vec<_> = devices.iter().map(key).collect();
        Ok(devices
            .into_iter()
            .zip(&serials)
            .map(|(d, serial)| {
                // An opt-in must never follow the enumeration order of two identical strips.
                let id = if serial == "1B8E" || serials.iter().filter(|s| *s == serial).count() > 1 {
                    format!("nexus:{}", d.place())
                } else {
                    format!("nexus:{serial}")
                };
                (id, d)
            })
            .collect())
    }
}

impl Family<dyn ScreenDevice> for NexusFamily {
    fn name(&self) -> &str {
        NAME
    }

    fn products(&self) -> Vec<u16> {
        vec![PRODUCT]
    }

    fn is_status_display(&self) -> bool {
        true
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        // The idle strip does no I/O of its own. Use the host's regular enumeration to notice
        // an unplug. A new device at the same path must not inherit the old handle's opt-in.
        // Snapshot before the scan, so a handle opened during the scan isn't marked missing.
        let watching = self.paths.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let found = self.look()?;
        for (path, strip) in watching {
            if !found.iter().any(|(id, d)| id == &strip.identity.id && d.path.eq_ignore_ascii_case(&path) && d == &strip.info) {
                strip.present.store(false, Ordering::Release);
            }
        }
        Ok(found.into_iter().map(|(id, _)| Found { id, name: NAME.into(), parent: None, is_tested: false }).collect())
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn ScreenDevice>>> {
        limit.check()?;
        let Some((id, info)) = self.look()?.into_iter().find(|(k, _)| k == id) else { return Ok(None) };
        limit.check()?;
        let hid = self.hid.open(&info)?;
        if hid.info() != &info {
            hid.close();
            return Err(DeviceError::lost("The iCUE NEXUS display changed while connecting."));
        }
        let path = info.path.to_ascii_lowercase();
        let wire = Wire::new(hid, NAME, Arc::default());
        limit.check()?;
        let strip = Arc::new(Registration {
            identity: DeviceIdentity { id, name: NAME.into(), firmware: None, is_tested: false },
            present: AtomicBool::new(true),
            info,
            listener: AtomicBool::new(false),
            view: Mutex::new(layout::View::new(options)),
        });
        match self.paths.lock().unwrap_or_else(PoisonError::into_inner).entry(path.clone()) {
            Entry::Occupied(_) => return Err(DeviceError::not_allowed("The iCUE NEXUS display is already in use.")),
            Entry::Vacant(entry) => {
                entry.insert(strip.clone());
            }
        }
        Ok(Some(Arc::new(Nexus {
            strip,
            wire,
            paths: self.paths.clone(),
            path,
            active: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        })))
    }
}

struct Nexus {
    strip: Arc<Registration>,
    wire: Wire,
    paths: OpenStrips,
    path: String,
    // Changed only while holding a turn. Enabling without ever sending a frame needs no handback.
    active: AtomicBool,
    closing: AtomicBool,
}

impl Nexus {
    fn check(&self) -> DeviceResult<()> {
        if self.closing.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The iCUE NEXUS display was closed."));
        }
        if !self.strip.present.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The iCUE NEXUS display was disconnected."));
        }
        Ok(())
    }

    fn hand_back(&self, turn: &Turn<'_>, limit: &Limit) -> DeviceResult<()> {
        self.strip.view().invalidate();
        if !self.active.load(Ordering::Relaxed) || !self.strip.present.load(Ordering::Acquire) {
            return Ok(());
        }
        // Both commands belong to the same handback. A refusal of one must not prevent the other.
        let first = self.wire.set(turn, 0x0d, 1, limit);
        if matches!(&first, Err(e) if matches!(e.fault, Fault::ConnectionLost | Fault::Stopped)) {
            return first;
        }
        first.and(self.wire.set(turn, 0x01, 0x64, limit))?;
        self.active.store(false, Ordering::Relaxed);
        Ok(())
    }
}

impl Device for Nexus {
    fn identity(&self) -> &DeviceIdentity {
        &self.strip.identity
    }

    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Accessory)
    }

    fn options(&self) -> Vec<DeviceOption> {
        self.strip.view().options()
    }

    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let turn = self.wire.turn(limit)?;
        self.check()?;
        let enabled = {
            let mut view = self.strip.view();
            view.set(id, value)?;
            view.page.enabled
        };
        if !enabled {
            self.hand_back(&turn, limit)?;
        }
        Ok(())
    }

    fn close(&self) {
        if self.closing.swap(true, Ordering::AcqRel) {
            return;
        }
        self.strip.view().invalidate();
        let limit = Limit::time_only(Duration::from_millis(750));
        if let Ok(turn) = self.wire.turn(&limit) {
            let _ = self.hand_back(&turn, &limit);
        }
        self.wire.close();
        self.strip.present.store(false, Ordering::Release);
        self.paths.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.path);
    }
}

impl Drop for Nexus {
    fn drop(&mut self) {
        self.close();
    }
}

impl ScreenDevice for Nexus {
    fn size(&self) -> (u32, u32) {
        (dashboard::WIDTH as u32, dashboard::HEIGHT as u32)
    }

    fn max_fps(&self) -> u32 {
        1
    }

    fn show_status(&self, sample: &SensorSnapshot, clock: WallClock, fahrenheit: bool, limit: &Limit) -> DeviceResult<()> {
        let limit = limit.at_most(Duration::from_secs(1));
        let turn = self.wire.turn(&limit)?;
        self.check()?;
        let (page, revision, mut history) = {
            let mut view = self.strip.view();
            if !view.page.enabled {
                return Ok(());
            }
            (view.page.clone(), view.revision, std::mem::take(&mut view.history))
        };
        let frame = dashboard::draw(sample, clock, fahrenheit, &page, &mut history);
        limit.check()?;
        // Even a partial frame may have put the strip in software mode.
        self.active.store(true, Ordering::Relaxed);
        for packet in packets(&frame, 0x40) {
            self.check()?;
            if let Err(error) = self.wire.write(&turn, &packet, &limit) {
                self.strip.view().invalidate();
                return Err(error);
            }
        }
        let mut view = self.strip.view();
        // A swipe can select a different page while the old one is still being sent.
        view.ready = revision == view.revision;
        if view.ready {
            view.history = history;
        }
        Ok(())
    }

    fn show_jpeg(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        Err(DeviceError::not_allowed("Choose a dashboard page for the iCUE NEXUS."))
    }

    fn set_brightness(&self, percent: u8, limit: &Limit) -> DeviceResult<()> {
        // Dim the next RGBA frame. There is no verified transient backlight command.
        self.set_option(layout::BRIGHTNESS, &OptionValue::Number(percent.into()), limit)
    }

    fn release(&self, limit: &Limit) -> DeviceResult<()> {
        let turn = self.wire.turn(limit)?;
        self.check()?;
        self.hand_back(&turn, limit)
    }
}
