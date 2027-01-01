// SPDX-License-Identifier: GPL-3.0-or-later
// USB ID and report lengths from OpenLinkHub src/devices/devices.go and
// src/devices/xeneonedge/xeneonedge.go, Init and transfer (GPL-3.0-or-later).
// The reference writes panel settings without a confirmed readback. Never open the HID
// connection. Windows drives the monitor. The browser applies these options only while following this dashboard.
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
const COLUMNS: &[(&str, &str)] = &[("auto", "Automatic"), ("2", "Two"), ("3", "Three"), ("6", "Six")];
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
            dashboard: Mutex::new(dashboard(options)),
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

fn dashboard(saved: &Options) -> Vec<DeviceOption> {
    let option = |id: &str, name: &str, kind: OptionKind, usual: OptionValue| DeviceOption {
        id: id.into(),
        name: name.into(),
        group: "XENEON EDGE · Browser dashboard only".into(),
        value: saved.get(id).filter(|value| kind.fits(value)).unwrap_or(&usual).clone(),
        kind,
        usual,
        is_kept: false,
        reopens: false,
    };
    let choices =
        |items: &[(&str, &str)]| OptionKind::Choice(items.iter().map(|&(id, name)| Choice { id: id.into(), name: name.into() }).collect());
    let percent = |min, max| OptionKind::Number { min, max, step: 1, unit: "%".into() };
    vec![
        option(DASHBOARD, "Dashboard layout", choices(PRESETS), OptionValue::Choice("none".into())),
        option("edge.columns", "Dashboard columns", choices(COLUMNS), OptionValue::Choice("auto".into())),
        option("edge.brightness", "Dashboard brightness", percent(10, 100), OptionValue::Number(100)),
        option("edge.contrast", "Dashboard contrast", percent(50, 150), OptionValue::Number(100)),
        option("edge.charts", "Show dashboard charts", OptionKind::Switch, OptionValue::Switch(true)),
    ]
}

struct Edge {
    identity: DeviceIdentity,
    place: String,
    closed: AtomicBool,
    dashboard: Mutex<Vec<DeviceOption>>,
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
        self.dashboard.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.read(limit)?;
        let mut options = self.dashboard.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(option) = options.iter_mut().find(|o| o.id == id && o.kind.fits(value)) else {
            return Err(DeviceError::not_allowed("Choose a listed XENEON EDGE dashboard setting."));
        };
        option.value = value.clone();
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
