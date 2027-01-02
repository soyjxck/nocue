// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/virtuosorgbXTWU/virtuosorgbXTWU.go transfer, headsetdongle/headsetdongle.go
// transferToDevice (GPL-3.0-or-later). Wired SE target verified in HeadsetControl USB test data.
use crate::{
    Handle, Headset, Role, Transport, events,
    events::Button,
    gone, lock,
    model::{MODELS, Model, Series},
};
use nocue_bragi::{SharedDevice, SoftwareMode, Wire, Wrapping};
use nocue_core::{
    device::{DeviceError, DeviceIdentity, DeviceResult, Family, Found, LightingDevice, MeterDevice},
    hid::{HidConnection, HidInfo, HidSystem},
    key::KeyDevice,
    limit::Limit,
    option::Options,
};
use nocue_hid::SharedMutex;
use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
const CORSAIR: u16 = 0x1b1c;

// A sleeping receiver can spend an entire probe waiting for a reply.
// Headset traffic must never take a cooler's turn, or another receiver's.
fn private_mutex() -> Arc<SharedMutex> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!(r"Local\noCUE headset {} {}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    Arc::new(SharedMutex::new(&name))
}

type Restores = HashMap<(String, String), Vec<Instant>>;

#[derive(Clone)]
pub struct HeadsetFamily {
    hid: Arc<dyn HidSystem>,
    mutex: Option<Arc<SharedMutex>>,
    restored: Arc<Mutex<Restores>>,
    connections: Arc<Mutex<HashMap<String, Weak<Headset>>>>,
}

pub struct ReceiverFamily(HeadsetFamily);

struct Seen {
    found: Found,
    info: HidInfo,
    model: Model,
}

fn key(info: &HidInfo) -> String {
    info.serial
        .as_deref()
        .map(str::trim)
        .filter(|s| (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_graphic() && !matches!(c, b'/' | b'\\' | b'@')))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{:04X}", info.product_id))
}

impl HeadsetFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self { hid, mutex: None, connections: Arc::default(), restored: Arc::default() }
    }
    pub fn with_mutex(hid: Arc<dyn HidSystem>, mutex: Arc<SharedMutex>) -> Self {
        Self { mutex: Some(mutex), ..Self::new(hid) }
    }

    // Count attempts, including refusals and failed readbacks. A wake or a
    // reconnect must not restart a loop writing the same nonvolatile setting.
    pub(super) fn may_restore(&self, device: &str, option: &str) -> bool {
        const WINDOW: Duration = Duration::from_secs(6 * 3600);
        const MAX_SETTINGS: usize = 4096;
        let mut restored = lock(&self.restored);
        let key = (device.to_owned(), option.to_owned());
        if restored.len() >= MAX_SETTINGS && !restored.contains_key(&key) {
            restored.retain(|_, times| times.last().is_some_and(|time| time.elapsed() < WINDOW));
            if restored.len() >= MAX_SETTINGS {
                return false;
            }
        }
        let times = restored.entry(key).or_default();
        times.retain(|time| time.elapsed() < WINDOW);
        if times.len() >= 4 {
            return false;
        }
        times.push(Instant::now());
        true
    }
    pub fn receivers(&self) -> ReceiverFamily {
        ReceiverFamily(self.clone())
    }

    fn existing(&self, path: &str) -> Option<Arc<Headset>> {
        lock(&self.connections).get(path).and_then(Weak::upgrade).filter(|dev| !dev.closed.load(Ordering::Acquire))
    }

    fn scan(&self, role: Role) -> DeviceResult<Vec<Seen>> {
        let mut entries = BTreeMap::new();
        for info in self.hid.enumerate(CORSAIR)? {
            if info.vendor_id != CORSAIR {
                continue;
            }
            let Some(&model) = MODELS.iter().find(|m| m.matches(&info)) else { continue };
            entries.insert(info.path.clone(), (info, model));
        }
        let mut found = vec![];
        for (info, model) in entries.values() {
            if role == Role::Receiver && !model.wireless() || role == Role::Lights && !model.lights() {
                continue;
            }
            let mut key_text = key(info);
            if entries.values().filter(|(d, _)| key(d) == key_text).count() > 1 {
                let mut hash = DefaultHasher::new();
                info.path.hash(&mut hash);
                key_text.push_str(&format!("@{:016x}", hash.finish()));
            }
            let receiver = format!("headset-receiver:{key_text}");
            let (id, name, parent) = if role == Role::Receiver {
                (receiver, format!("{} receiver", model.name), None)
            } else if model.wireless() {
                if !self.existing(&info.path).is_some_and(|dev| dev.online()) {
                    continue;
                }
                (format!("headset:{key_text}@{:04X}", model.radio), model.name.into(), Some(receiver))
            } else {
                (format!("headset:{key_text}"), model.name.into(), None)
            };
            found.push(Seen { found: Found { id, name, parent, is_tested: false }, model: *model, info: info.clone() });
        }
        Ok(found)
    }

    fn connect(&self, info: &HidInfo, model: Model, role: Role, limit: &Limit) -> DeviceResult<Arc<Headset>> {
        let busy = || DeviceError::not_allowed("This headset receiver is already open.");
        if let Some(dev) = self.existing(&info.path) {
            return if role == Role::Receiver { Err(busy()) } else { Ok(dev) };
        }
        if model.wireless() && role != Role::Receiver {
            return Err(gone());
        }
        let valid = if model.series == Series::Consumer {
            model.matches(info)
        } else if model.bragi() {
            info.input_len == 64 && info.output_len == 64
        } else {
            (5..=64).contains(&info.input_len) && (if model.lights() { 20 } else { 2 }..=64).contains(&info.output_len)
        };
        if !valid {
            return Err(DeviceError::bad_reply("Unexpected headset report size. Check the headset model."));
        }
        limit.check()?;
        let hid = self.hid.open(info)?;
        if hid.info() != info {
            hid.close();
            return Err(gone());
        }
        limit.check()?;
        let transport = if model.series == Series::Consumer {
            hid.discard_input()?;
            Transport::Consumer(hid)
        } else if model.bragi() {
            // Cable on SE 0A3D answers on 09. The other USB drivers address themselves.
            let target = u8::from(model.wireless() || model.usb == 0x0a3d);
            let wire = Wire::new(hid, Wrapping::ReportId(target), self.mutex.clone().unwrap_or_else(private_mutex))?;
            Transport::Bragi(SharedDevice::new(wire, SoftwareMode::Normal))
        } else {
            Transport::Classic(hid)
        };
        let dev = Arc::new(Headset {
            model,
            transport,
            stream: Mutex::default(),
            lights_open: AtomicBool::new(false),
            keys_open: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            generation: AtomicU64::new(u64::from(!model.wireless())),
        });
        let mut map = lock(&self.connections);
        map.retain(|_, w| w.strong_count() > 0);
        if let Some(other) = map.get(&info.path).and_then(Weak::upgrade).filter(|d| !d.closed.load(Ordering::Acquire)) {
            return if role == Role::Receiver { Err(busy()) } else { Ok(other) };
        }
        map.insert(info.path.clone(), Arc::downgrade(&dev));
        Ok(dev)
    }

    fn open_role(&self, id: &str, role: Role, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<Handle>>> {
        limit.check()?;
        let Some(seen) = self.scan(role)?.into_iter().find(|s| s.found.id == id) else { return Ok(None) };
        limit.check()?;
        let dev = self.connect(&seen.info, seen.model, role, limit)?;
        let generation = dev.generation.load(Ordering::Acquire);
        if role != Role::Receiver && generation % 2 == 0 {
            return Ok(None);
        }
        let firmware = dev.firmware(role, generation, limit)?;
        if role == Role::Lights && dev.lights_open.swap(true, Ordering::AcqRel) {
            return Err(DeviceError::not_allowed("The headset lights are already in use."));
        }
        let handle = Arc::new(Handle {
            identity: DeviceIdentity { id: seen.found.id, name: seen.found.name, firmware, is_tested: false },
            role,
            headset: Mutex::new(Some(dev.clone())),
            generation,
            zones: if role == Role::Lights { dev.model.zones() } else { vec![] },
            options: Arc::default(),
            events: if role == Role::Meter
                && (matches!(dev.model.series, Series::Virtuoso | Series::Se | Series::Max | Series::Xt) || dev.model.usb == 0x0a55)
            {
                self.listener(&seen.info, None, limit).ok().flatten()
            } else {
                None
            },
            mic_observed: AtomicBool::new(false),
        });
        handle.configure(self, &dev, options, limit)?;
        Ok(Some(handle))
    }
    fn list(&self, role: Role) -> DeviceResult<Vec<Found>> {
        Ok(self.scan(role)?.into_iter().map(|s| s.found).collect())
    }

    fn listener(&self, main: &HidInfo, button: Option<Button>, limit: &Limit) -> DeviceResult<Option<Box<dyn HidConnection>>> {
        limit.check()?;
        let list = self.hid.enumerate(CORSAIR)?;
        let info = match button {
            Some(button) => button.collection(main, &list),
            None if main.product_id == 0x0a55 => list.iter().find(|info| *info == main),
            None => events::matching(main, &list),
        };
        let Some(info) = info else { return Ok(None) };
        limit.check()?;
        let hid = self.hid.open(info)?;
        if hid.info() != info {
            hid.close();
            return Err(gone());
        }
        if let Err(e) = limit.check().and_then(|_| hid.discard_input()) {
            hid.close();
            return Err(e);
        }
        Ok(Some(hid))
    }
}

impl Family<dyn KeyDevice> for HeadsetFamily {
    fn name(&self) -> &str {
        "Headset buttons"
    }
    fn products(&self) -> Vec<u16> {
        MODELS.iter().filter(|m| Button::for_model(**m).is_some()).map(|m| m.usb).collect()
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        let children = self.scan(Role::Meter)?;
        if !children.iter().any(|s| Button::for_model(s.model).is_some()) {
            return Ok(vec![]);
        }
        let list = self.hid.enumerate(CORSAIR)?;
        Ok(children
            .into_iter()
            .filter(|s| Button::for_model(s.model).and_then(|b| b.collection(&s.info, &list)).is_some())
            .map(|s| s.found)
            .collect())
    }
    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn KeyDevice>>> {
        limit.check()?;
        let Some(seen) = self.scan(Role::Meter)?.into_iter().find(|s| s.found.id == id) else { return Ok(None) };
        let Some(button) = Button::for_model(seen.model) else { return Ok(None) };
        let Some(dev) = self.existing(&seen.info.path) else { return Ok(None) };
        let generation = dev.generation.load(Ordering::Acquire);
        if generation % 2 == 0 {
            return Ok(None);
        }
        let Some(hid) = self.listener(&seen.info, Some(button), limit)? else { return Ok(None) };
        if dev.keys_open.swap(true, Ordering::AcqRel) {
            hid.close();
            return Err(DeviceError::not_allowed("The headset button is already in use."));
        }
        let identity = DeviceIdentity { id: seen.found.id, name: seen.found.name, firmware: None, is_tested: false };
        Ok(Some(Arc::new(events::ButtonListener::new(identity, dev, generation, button, hid))))
    }
}
impl Family<dyn LightingDevice> for HeadsetFamily {
    fn products(&self) -> Vec<u16> {
        MODELS.iter().filter(|m| m.lights()).map(|m| m.usb).collect()
    }
    fn name(&self) -> &str {
        "Headset"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.list(Role::Lights)
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        Ok(self.open_role(id, Role::Lights, options, limit)?.map(|d| d as Arc<dyn LightingDevice>))
    }
}
impl Family<dyn MeterDevice> for HeadsetFamily {
    fn products(&self) -> Vec<u16> {
        MODELS.iter().map(|m| m.usb).collect()
    }
    fn name(&self) -> &str {
        "Headset"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.list(Role::Meter)
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        Ok(self.open_role(id, Role::Meter, options, limit)?.map(|d| d as Arc<dyn MeterDevice>))
    }
}
impl Family<dyn MeterDevice> for ReceiverFamily {
    fn products(&self) -> Vec<u16> {
        MODELS.iter().filter(|m| m.wireless()).map(|m| m.usb).collect()
    }
    fn name(&self) -> &str {
        "Headset receiver"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.0.list(Role::Receiver)
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        Ok(self.0.open_role(id, Role::Receiver, options, limit)?.map(|d| d as Arc<dyn MeterDevice>))
    }
}
