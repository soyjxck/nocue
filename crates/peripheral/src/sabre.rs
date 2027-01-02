// SPDX-License-Identifier: GPL-3.0-or-later
// Read requests from OpenLinkHub, src/devices/{sabrev2proWU/sabrev2proWU,sabrev2prodongle/sabrev2prodongle}.go,
// getBatterLevel, monitorDevice, getDevices and transfer, by Nikola Jurkovic, GPL-3.0-or-later:
// https://github.com/jurkovic-nikola/OpenLinkHub
// Windows framing and setting readback checked against AtsoIkonen/corsair-debounce-tool src/{protocol,device}.rs,
// MIT: https://github.com/AtsoIkonen/corsair-debounce-tool. Report ID 08 is part of the 17 bytes on Windows.
// Battery payload and checksum confirmed on a receiver: https://lists.openwall.net/linux-kernel/2026/11/23/3425
// Stage count field and minimum spacing: https://github.com/azaek/hrtz/blob/main/docs/PROTOCOL.md (Compx).
//! The SABRE V2 PRO uses Compx. Never switch modes or replace profiles. Individual settings require a readable, checked value.
mod options;
use options::Field;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Fault, Found, Measured, MeterDevice},
    hid::{HidConnection, HidInfo},
    limit::Limit,
    option::{DeviceOption, OptionKind, OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};

use crate::unit::lock_within;

pub(crate) struct Model {
    pub product: u16,
    pub name: &'static str,
    receiver: bool,
}

pub(crate) const MODELS: &[Model] = &[
    Model { product: 0x2B28, name: "SABRE V2 PRO", receiver: false },
    Model { product: 0x2B29, name: "SABRE V2 PRO MG", receiver: false },
    Model { product: 0x2B25, name: "SABRE V2 PRO CF", receiver: false },
    Model { product: 0x2B2A, name: "SABRE V2 PRO receiver", receiver: true },
    Model { product: 0x2B34, name: "SABRE V2 PRO MG receiver", receiver: true },
    Model { product: 0x2B35, name: "SABRE V2 PRO CF receiver", receiver: true },
];

pub(crate) fn model(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.product == product)
}

const REPORT: usize = 17;
type Packet = [u8; REPORT];

fn check_byte(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0x55u8, |sum, &b| sum.wrapping_sub(b))
}

pub(crate) fn is_command_port(info: &HidInfo) -> bool {
    info.interface == Some(1) && info.usage_page == 0xFF02 && info.input_len == REPORT && info.output_len == REPORT
}

pub(crate) struct Meter {
    identity: DeviceIdentity,
    hid: Box<dyn HidConnection>,
    receiver: bool,
    closed: AtomicBool,
    state: Mutex<State>,
    restored: Arc<crate::Restores>,
}

struct State {
    next: Query,
    due: Instant,
    linked: Option<bool>,
    battery: Option<(u8, bool, u16)>,
    after: Instant,
    checked: bool,
    settings: Vec<(Field, DeviceOption)>,
    pending: Options,
}

#[derive(Clone, Copy)]
enum Query {
    Link,
    Battery,
}

impl Meter {
    pub fn new(found: Found, hid: Box<dyn HidConnection>, model: &Model, options: &Options, restored: Arc<crate::Restores>) -> Self {
        let identity = DeviceIdentity { id: found.id, name: found.name, is_tested: false, firmware: None };
        let next = if model.receiver { Query::Link } else { Query::Battery };
        let state = State {
            next,
            due: Instant::now(),
            linked: None,
            battery: None,
            after: Instant::now(),
            checked: false,
            settings: Vec::new(),
            pending: options.clone(),
        };
        Self { identity, hid, restored, receiver: model.receiver, closed: AtomicBool::new(false), state: Mutex::new(state) }
    }

    pub fn origin(&self) -> &str {
        &self.hid.info().path
    }

    pub fn is_open(&self) -> bool {
        !self.closed.load(SeqCst)
    }

    fn exchange(&self, state: &mut State, mut report: Packet, limit: &Limit) -> DeviceResult<Packet> {
        let wait = state.after.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            thread::sleep(wait.min(limit.remaining()));
        }
        limit.check()?;
        if !self.is_open() {
            return Err(DeviceError::lost("The SABRE V2 PRO was disconnected."));
        }
        report[0] = 8;
        // The reference's short toggle buffers put the trailer one byte early. Follow the actual Windows HID frame.
        report[16] = check_byte(&report[..16]);
        self.hid.discard_input()?;
        state.after = Instant::now() + Duration::from_millis(10);
        self.hid.write(&report, limit)?;
        for _ in 0..8 {
            limit.check()?;
            let mut reply = [0; REPORT];
            if self.hid.read(&mut reply, limit)? != REPORT || reply[0] != 8 || check_byte(&reply) != 0 {
                break;
            }
            if reply[1] == 0x0A {
                continue; // Unsolicited DPI or power event.
            }
            if reply[..5] != report[..5] || reply[5] > 10 || (report[1] == 7 && report != reply) {
                break;
            }
            return Ok(reply);
        }
        Err(DeviceError::bad_reply("Unexpected SABRE V2 PRO reply."))
    }

    fn ask(&self, state: &mut State, query: Query, limit: &Limit) -> DeviceResult<Packet> {
        let mut report = [0; REPORT];
        report[1] = match query {
            Query::Link => 3,
            Query::Battery => 4,
        };
        let reply = self.exchange(state, report, limit)?;
        if reply[5] < if matches!(query, Query::Battery) { 4 } else { 1 } {
            return Err(DeviceError::bad_reply("Incomplete SABRE V2 PRO reply."));
        }
        Ok(reply)
    }

    fn read_field(&self, state: &mut State, address: u8, len: u8, limit: &Limit) -> DeviceResult<Vec<u8>> {
        let mut request = [0; REPORT];
        request[1] = 8;
        request[4] = address;
        request[5] = len;
        let reply = self.exchange(state, request, limit)?;
        if reply[5] != len {
            return Err(DeviceError::bad_reply("Incomplete mouse setting."));
        }
        Ok(reply[6..6 + usize::from(reply[5])].to_vec())
    }

    fn discover(&self, state: &mut State, limit: &Limit) -> DeviceResult<()> {
        // OLH only sets the polling rate by cable. Sniper is a separate action, not a sixth ordinary DPI stage.
        let mut fields = vec![Field::Height, Field::Sync, Field::Angle, Field::Ripple, Field::Sleep];
        if !self.receiver {
            fields.push(Field::Rate);
        }
        if self.five_stages(state, limit)? {
            fields.extend((0..5).map(Field::Dpi));
            fields.push(Field::Stage);
        }
        // The debounce tool documents just the original PRO, cable and receiver.
        if matches!(self.hid.info().product_id, 0x2B28 | 0x2B2A) {
            fields.push(Field::Debounce);
        }
        fields.extend(options::BUTTONS.iter().map(|b| Field::Button(b.0)));
        for field in fields {
            // Another battery reading can finish discovery after a short deadline. Preserve the
            // original values and any user edits already confirmed during this connection.
            if state.settings.iter().any(|item| item.0 == field) {
                continue;
            }
            if field == Field::Stage && state.settings.iter().filter(|item| matches!(item.0, Field::Dpi(_))).count() != 5 {
                continue;
            }
            let Some((address, len)) = field.address() else { continue };
            let data = match self.read_field(state, address, len, limit) {
                Err(e) if e.fault == Fault::BadReply => continue,
                result => result?,
            };
            if let Some(option) = field.describe(&data) {
                state.settings.push((field, option));
            }
        }
        Ok(())
    }

    fn five_stages(&self, state: &mut State, limit: &Limit) -> DeviceResult<bool> {
        match self.read_field(state, 2, 2, limit) {
            Ok(count) => Ok(count == [5, 0x50]),
            Err(e) if e.fault == Fault::BadReply => Ok(false),
            Err(e) => Err(e),
        }
    }

    // The right + back shortcut can select another stage without a command from noCUE.
    // Only update the selector when the newly active stage also confirms a linked X/Y pair.
    fn refresh_stage(&self, state: &mut State, limit: &Limit) -> DeviceResult<()> {
        if !state.settings.iter().any(|item| item.0 == Field::Stage) || !self.five_stages(state, limit)? {
            return Ok(());
        }
        let stage = self.read_field(state, 4, 2, limit)?;
        let Some(selected) = Field::Stage.describe(&stage) else { return Ok(()) };
        let Some(&index) = stage.first() else { return Ok(()) };
        let active = Field::Dpi(index);
        let Some((address, size)) = active.address() else { return Ok(()) };
        let Some(dpi) = active.describe(&self.read_field(state, address, size, limit)?) else { return Ok(()) };
        for (field, option) in &mut state.settings {
            if *field == Field::Stage {
                option.value = selected.value.clone();
            } else if *field == active {
                option.value = dpi.value.clone();
            }
        }
        Ok(())
    }

    // Never replay a SET. On a later poll, change() checks the live link, the
    // original button mapping and the current value before it can issue another write.
    fn restore(&self, state: &mut State, limit: &Limit) -> DeviceResult<()> {
        let mut changes = Vec::new();
        for (field, option) in &state.settings {
            let Some(value) = state.pending.get(&option.id) else { continue };
            if !option.kind.fits(value) || value == &option.value {
                state.pending.remove(&option.id);
            } else {
                changes.push((*field, option.id.clone(), value.clone()));
            }
        }
        // A polling-rate change can reconnect the mouse.
        changes.sort_by_key(|(field, ..)| *field == Field::Rate);
        for (field, id, value) in changes {
            limit.check()?;
            if !self.restored.may_restore(&self.identity.id, &id) {
                continue;
            }
            match self.change(state, field, &value, limit) {
                Ok(()) => {
                    state.pending.remove(&id);
                    if let Some((_, option)) = state.settings.iter_mut().find(|item| item.0 == field) {
                        option.value = value;
                    }
                }
                Err(e) if e.fault == Fault::BadReply => continue,
                Err(e) if e.fault == Fault::NotAllowed => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Kept values, one changed field at a time. Never resend an uncertain packet.
    fn change(&self, state: &mut State, field: Field, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let invalid = || DeviceError::not_allowed("Choose a supported mouse setting.");
        let refused = || DeviceError::bad_reply("The mouse did not confirm that setting.");
        let (address, len) = field.address().ok_or_else(invalid)?;
        let wanted = field.encode(value).ok_or_else(invalid)?;
        if self.receiver && self.ask(state, Query::Link, limit)?[6] != 1 {
            return Err(DeviceError::not_allowed("Wake the mouse and try again."));
        }
        if matches!(field, Field::Stage | Field::Dpi(_)) && !self.five_stages(state, limit)? {
            return Err(refused());
        }
        if field == Field::Stage {
            let target = Field::Dpi(*wanted.first().ok_or_else(invalid)?);
            let (to, size) = target.address().ok_or_else(invalid)?;
            if target.describe(&self.read_field(state, to, size, limit)?).is_none() {
                return Err(refused());
            }
        }
        let current = self.read_field(state, address, len, limit)?;
        if current == wanted {
            return Ok(());
        }
        let before = field.describe(&current).ok_or_else(refused)?;
        // An intervening profile change must not leave the user without the original mapping to restore.
        if matches!(field, Field::Button(_)) && !state.settings.iter().any(|(f, o)| *f == field && o.value == before.value) {
            return Err(refused());
        }
        if wanted.len() != usize::from(len) {
            return Err(refused());
        }
        let mut request = [0; REPORT];
        request[1] = 7;
        request[4] = address;
        request[5] = len;
        request.get_mut(6..6 + wanted.len()).ok_or_else(invalid)?.copy_from_slice(&wanted);
        self.exchange(state, request, limit)?;
        if self.read_field(state, address, len, limit)? != wanted {
            return Err(refused());
        }
        Ok(())
    }
}

impl Device for Meter {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn kind(&self) -> Option<DeviceKind> {
        Some(if self.receiver { DeviceKind::Accessory } else { DeviceKind::Mouse })
    }

    fn options(&self) -> Vec<DeviceOption> {
        let state = crate::lock(&self.state);
        state
            .settings
            .iter()
            .map(|(field, option)| {
                let mut option = option.clone();
                if *field == Field::Stage
                    && let OptionKind::Choice(choices) = &mut option.kind
                {
                    for (n, choice) in (0u8..).zip(choices) {
                        if let Some((_, stage)) = state.settings.iter().find(|item| item.0 == Field::Dpi(n))
                            && let OptionValue::Number(dpi) = stage.value
                        {
                            choice.name = format!("{} ({dpi} DPI)", choice.id);
                        }
                    }
                }
                option
            })
            .collect()
    }

    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let mut state = lock_within(&self.state, limit)?;
        if !self.is_open() {
            return Err(DeviceError::lost("The SABRE V2 PRO was disconnected."));
        }
        let Some(field) = state.settings.iter().find(|(_, option)| option.id == id && option.kind.fits(value)).map(|item| item.0) else {
            return Err(DeviceError::not_allowed("Choose a supported mouse setting."));
        };
        state.pending.insert(id.into(), value.clone());
        self.change(&mut state, field, value, limit)?;
        state.pending.remove(id);
        if let Some((_, option)) = state.settings.iter_mut().find(|item| item.0 == field) {
            option.value = value.clone();
        }
        Ok(())
    }

    fn close(&self) {
        if !self.closed.swap(true, SeqCst) {
            self.hid.close();
        }
    }
}

impl MeterDevice for Meter {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut state = lock_within(&self.state, limit)?;
        if !self.is_open() {
            return Err(DeviceError::lost("The SABRE V2 PRO was disconnected."));
        }
        if Instant::now() >= state.due {
            let query = state.next;
            let reply = self.ask(&mut state, query, limit)?;
            let value = reply[6];
            match query {
                Query::Link => {
                    if value > 1 {
                        return Err(DeviceError::bad_reply("Unknown SABRE V2 PRO connection state."));
                    }
                    state.linked = Some(value == 1);
                    if value == 1 {
                        // Keep the two receiver requests apart without holding up other meters.
                        state.next = Query::Battery;
                        state.due = Instant::now() + Duration::from_millis(200);
                    } else {
                        state.battery = None;
                        state.checked = false;
                        state.settings.clear();
                        state.due = Instant::now() + Duration::from_secs(2);
                    }
                }
                Query::Battery => {
                    if value > 100 || reply[7] > 1 {
                        return Err(DeviceError::bad_reply("Unknown SABRE V2 PRO battery level."));
                    }
                    state.battery = Some((value, reply[7] == 1, u16::from_be_bytes([reply[8], reply[9]])));
                    if !state.checked {
                        // Up to 18 spaced reads, bounded by the meter's own deadline as well.
                        let result = self.discover(&mut state, &limit.at_most(Duration::from_millis(700)));
                        state.checked = result.is_ok();
                        result
                    } else {
                        self.refresh_stage(&mut state, &limit.at_most(Duration::from_millis(100)))
                    }
                    .or_else(|e| if matches!(e.fault, Fault::BadReply | Fault::Timeout) { Ok(()) } else { Err(e) })?;
                    if state.checked && !state.pending.is_empty() {
                        self.restore(&mut state, &limit.at_most(Duration::from_millis(700)))
                            .or_else(|e| if e.fault == Fault::Timeout { Ok(()) } else { Err(e) })?;
                    }
                    if self.receiver {
                        state.next = Query::Link;
                        state.due = Instant::now() + Duration::from_secs(1);
                    } else {
                        state.due = Instant::now() + Duration::from_secs(20);
                    }
                }
            }
        }
        let mut readings = Vec::new();
        if let Some(linked) = state.linked {
            readings.push(Measured {
                id: "linked".into(),
                name: "Mouse connected".into(),
                kind: SensorKind::Switch,
                value: f64::from(u8::from(linked)),
            });
        }
        if let Some((level, charging, voltage)) = state.battery {
            readings.push(Measured {
                id: "charging".into(),
                name: "Charging".into(),
                kind: SensorKind::Switch,
                value: f64::from(u8::from(charging)),
            });
            if (2000..=5000).contains(&voltage) {
                readings.push(Measured {
                    id: "battery.voltage".into(),
                    name: "Battery voltage".into(),
                    kind: SensorKind::Voltage,
                    value: f64::from(voltage) / 1000.0,
                });
            }
            readings.push(Measured { id: "battery".into(), name: "Battery".into(), kind: SensorKind::Battery, value: f64::from(level) });
        }
        Ok(readings)
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.close();
    }
}
