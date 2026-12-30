// SPDX-License-Identifier: GPL-3.0-or-later
// USB ID and report lengths from OpenLinkHub src/devices/devices.go and
// src/devices/xeneonedge/xeneonedge.go, Init and transfer (GPL-3.0-or-later).
// The reference writes panel settings without a confirmed readback. Never open the HID
// connection. Windows drives the monitor and the dashboard selection is local to noCUE.
use crate::{CORSAIR, key};
use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    hid::HidSystem,
    limit::Limit,
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
    state::DeviceKind,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

const PRODUCT: u16 = 0x1d0d;
const NAME: &str = "XENEON EDGE (2560 × 720)";
const DASHBOARD: &str = "edge.dashboard";
const PRESETS: &[(&str, &str)] =
    &[("none", "Off"), ("system", "System"), ("cooling", "Cooling"), ("performance", "Performance"), ("custom", "Custom")];

pub struct EdgeFamily {
    hid: Arc<dyn HidSystem>,
    live: Mutex<BTreeMap<String, Weak<Edge>>>,
}

impl EdgeFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self { hid, live: Mutex::default() }
    }

    fn look(&self) -> DeviceResult<BTreeMap<String, String>> {
        let mut devices = self.hid.enumerate(CORSAIR)?;
        devices.retain(|d| {
            d.vendor_id == CORSAIR
                && d.product_id == PRODUCT
                && d.interface.unwrap_or(0) == 0
                && matches!(d.output_len, 64 | 65)
                && matches!(d.input_len, 64 | 65)
        });
        let keys: Vec<_> = devices.iter().map(key).collect();
        Ok(devices
            .iter()
            .zip(&keys)
            .map(|(d, serial)| {
                let stable = if serial == "1D0D" || keys.iter().filter(|s| *s == serial).count() > 1 { d.place() } else { serial.clone() };
                (format!("edge:{stable}"), d.place())
            })
            .collect())
    }
}

impl Family<dyn MeterDevice> for EdgeFamily {
    fn name(&self) -> &str {
        NAME
    }
    fn products(&self) -> Vec<u16> {
        vec![PRODUCT]
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        let watching = self.live.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let found = self.look()?;
        for (id, weak) in watching {
            if let Some(device) = weak.upgrade()
                && found.get(&id) != Some(&device.place)
            {
                device.close();
            }
        }
        Ok(found.into_keys().map(|id| Found { id, name: NAME.into(), parent: None, is_tested: false }).collect())
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let Some(place) = self.look()?.remove(id) else { return Ok(None) };
        limit.check()?;
        let device = Arc::new(Edge {
            identity: DeviceIdentity { id: id.into(), name: NAME.into(), firmware: None, is_tested: false },
            place,
            closed: AtomicBool::new(false),
            preset: Mutex::new(options.get(DASHBOARD).and_then(preset).unwrap_or("none")),
        });
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        live.retain(|_, weak| weak.upgrade().is_some_and(|d| !d.closed.load(Ordering::Acquire)));
        if live.contains_key(id) {
            return Err(DeviceError::not_allowed("The XENEON EDGE dashboard is already open."));
        }
        live.insert(id.into(), Arc::downgrade(&device));
        Ok(Some(device))
    }
}

fn preset(value: &OptionValue) -> Option<&'static str> {
    let OptionValue::Choice(id) = value else { return None };
    PRESETS.iter().find(|(key, _)| *key == id).map(|(key, _)| *key)
}

struct Edge {
    identity: DeviceIdentity,
    place: String,
    closed: AtomicBool,
    preset: Mutex<&'static str>,
}

impl Device for Edge {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Accessory)
    }
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
    fn options(&self) -> Vec<DeviceOption> {
        vec![DeviceOption {
            id: DASHBOARD.into(),
            name: "Dashboard layout".into(),
            group: "XENEON EDGE · 2560 × 720".into(),
            kind: OptionKind::Choice(PRESETS.iter().map(|&(id, name)| Choice { id: id.into(), name: name.into() }).collect()),
            value: OptionValue::Choice((*self.preset.lock().unwrap_or_else(PoisonError::into_inner)).into()),
            usual: OptionValue::Choice("none".into()),
            is_kept: false,
            reopens: false,
        }]
    }
    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.read(limit)?;
        let (DASHBOARD, Some(mode)) = (id, preset(value)) else {
            return Err(DeviceError::not_allowed("Choose a XENEON EDGE dashboard layout."));
        };
        *self.preset.lock().unwrap_or_else(PoisonError::into_inner) = mode;
        Ok(())
    }
}

impl MeterDevice for Edge {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        limit.check()?;
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The XENEON EDGE was disconnected."));
        }
        // It has no verified HID measurements. Never represent the preset or resolution as a sensor.
        Ok(vec![])
    }
}
