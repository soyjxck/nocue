// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go getDevices, getLedDevices, parseV2DeviceModel,
// maxChannelId, setSpeed and updateDeviceSpeed (GPL-3.0-or-later).
use crate::catalog::{Model, Role};
use nocue_bragi::{File, Wire, Wrapping};
use nocue_core::device::{ChannelKind, CoolingChannel, DeviceError, DeviceResult, Duties, MIN_PUMP_PERCENT};
use nocue_core::limit::Limit;
use nocue_core::option::{Choice, DeviceOption, OptionKind, OptionValue, Options};

#[derive(Clone)]
pub(super) struct Item {
    pub index: u8,
    pub key: String,
    pub model: Model,
    pub variant: u8,
    pub name: String,
    pub leds: u16,
    pub lcd: bool,
    pub unidentified: bool,
}

pub(super) struct Chain {
    pub items: Vec<Item>,
    pub channels: Vec<CoolingChannel>,
    pub old: bool,
}

/// A stable, non-secret FNV-1a identifier. Do not put the serial or USB position in settings or diagnostics.
fn key(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3));
    format!("link-{hash:016x}")
}
fn invalid() -> DeviceError {
    DeviceError::bad_reply("The LINK hub reported an invalid device list.")
}
fn take<'a>(data: &mut &'a [u8], n: usize) -> DeviceResult<&'a [u8]> {
    let (head, rest) = data.split_at_checked(n).ok_or_else(invalid)?;
    *data = rest;
    Ok(head)
}
impl Chain {
    pub fn parse(mut data: &[u8], old: bool) -> DeviceResult<Self> {
        let n = take(&mut data, 1)?[0];
        // 0x19 is the dedicated supply address. No other device may occupy it.
        let max = if old { 14 } else { 24 };
        if n > max && n != 25 {
            return Err(invalid());
        }
        let mut items: Vec<Item> = Vec::new();
        for index in 1..=n {
            let head = take(&mut data, 8)?;
            let id = take(&mut data, usize::from(head[7]))?;
            if id.is_empty() {
                continue;
            }
            let model = Model::lookup(head[2], head[3])?;
            if index > max && !(index == 25 && model.role == Role::Supply) {
                return Err(invalid());
            }
            let id = id.strip_suffix(&[0]).unwrap_or(id);
            if id.is_empty() || id.iter().any(|v| !v.is_ascii_graphic()) {
                return Err(invalid());
            }
            let key = key(id);
            if items.iter().any(|other| other.key == key) {
                return Err(DeviceError::bad_reply("Two LINK devices have the same identifier."));
            }
            items.push(Item {
                index,
                key,
                model,
                variant: head[3],
                name: model.name.into(),
                leds: model.leds,
                lcd: false,
                unidentified: false,
            });
        }
        if items.is_empty() {
            return Err(invalid());
        }
        let mut chain = Self { items, channels: vec![], old };
        chain.channels = chain.motors();
        Ok(chain)
    }

    pub fn max_index(&self) -> u8 {
        self.items.iter().filter(|i| i.model.role != Role::Supply).map(|i| i.index).max().unwrap_or(0)
    }
    pub fn motors(&self) -> Vec<CoolingChannel> {
        self.items
            .iter()
            .filter_map(|item| {
                let kind = item.model.channel()?;
                Some(CoolingChannel { index: item.index, key: item.key.clone(), kind, name: item.name.clone(), tells_duty: false })
            })
            .collect()
    }
    pub fn port_options(&mut self, saved: &Options) -> Vec<DeviceOption> {
        let mut options = Vec::new();
        for port in self.items.iter_mut().filter(|i| i.model.role == Role::Duo) {
            let id = format!("{}.kind", port.key);
            let kind = OptionKind::Choice(
                [("unknown", "Unsure (at least 50%)"), ("pump", "Pump"), ("fan", "Fan")]
                    .map(|(id, name)| Choice { id: id.into(), name: name.into() })
                    .into(),
            );
            let usual = OptionValue::Choice("unknown".into());
            let value = saved.get(&id).filter(|v| kind.fits(v)).cloned().unwrap_or_else(|| usual.clone());
            port.unidentified = value == usual;
            if let Some(channel) = self.channels.iter_mut().find(|c| c.index == port.index) {
                if matches!(&value, OptionValue::Choice(v) if v == "fan") {
                    channel.kind = ChannelKind::Fan;
                }
                channel.name = format!("{} on channel {}", port.name, port.index);
            }
            options.push(DeviceOption {
                id,
                name: "What's connected".into(),
                group: format!("{} on channel {}", port.name, port.index),
                kind,
                usual,
                value,
                is_kept: false,
                reopens: true,
            });
        }
        options
    }

    pub fn verify(&self, data: &[u8]) -> DeviceResult<()> {
        let current = Self::parse(data, self.old)?;
        let signature = |i: &Item| (i.index, i.key.clone(), i.model.kind, i.variant);
        if !current.items.iter().map(signature).eq(self.items.iter().map(signature)) {
            return Err(DeviceError::lost("The LINK chain changed. Reconnect the hub before setting speeds."));
        }
        Ok(())
    }

    pub fn identify(&mut self, wire: &Wire, leds: &[u8], limit: &Limit) -> DeviceResult<()> {
        let (&n, records) = leds.split_first().ok_or_else(invalid)?;
        if n == 0 || n > 26 {
            return Err(invalid());
        }
        let slots = records.as_chunks::<4>().0;
        // One cover marker denotes an AIO ring. A reservoir display is a separate marker.
        // Guessing which of several pump heads owns one would shift all following lights.
        let covers = self.items.iter().filter(|i| i.model.role == Role::Cover).count();
        let pumps = self.items.iter().filter(|i| i.model.role == Role::Aio).count();
        if covers != 0 && covers != pumps {
            return Err(DeviceError::bad_reply("The LINK pump and LCD counts do not agree."));
        }
        for item in &mut self.items {
            limit.check()?;
            if item.model.kind == 26 {
                let addressed = wire.at(Wrapping::Link(item.index))?;
                // The catalog already supplied the role, name and standard LED count.
                let detail = addressed.call(limit).discover(File::MODEL).and_then(|bytes| model_info(&bytes));
                if let Some((name, leds)) = crate::lighting::optional(detail)? {
                    item.name = name;
                    item.leds = leds;
                }
            }
            if item.model.role == Role::Duo {
                let &[a, b, lo, hi] = slots.get(usize::from(item.index)).filter(|_| item.index <= n).ok_or_else(invalid)?;
                if [a, b] == [2, 0] {
                    item.leds = u16::from_le_bytes([lo, hi]).min(50);
                }
            }
            if covers > 0 && item.model.role == Role::Aio {
                if item.leds < 20 {
                    return Err(invalid());
                }
                item.leds += 24;
                item.lcd = true;
                item.name.push_str(" LCD");
            }
        }
        self.channels = self.motors();
        Ok(())
    }
}

/// The data starts at payload offset 4. File 40 has its own header. The name is field 3.
/// Field 12 contains one entry per LED. Its *length* is the count.
fn model_info(data: &[u8]) -> DeviceResult<(String, u16)> {
    let mut data = data.get(4..).ok_or_else(invalid)?;
    let header = take(&mut data, 2)?;
    let mut tlvs = take(&mut data, usize::from(u16::from_le_bytes([header[0], header[1]])))?;
    let (mut name, mut leds) = (None, None);
    while !tlvs.is_empty() {
        let h = take(&mut tlvs, 2)?;
        let field = take(&mut tlvs, usize::from(h[1]))?;
        match h[0] {
            3 if name.is_none() => {
                let text = std::str::from_utf8(field).map_err(|_| invalid())?.trim_end_matches('\0').trim();
                if text.is_empty() || text.len() > 96 || text.chars().any(char::is_control) {
                    return Err(invalid());
                }
                name = Some(text.to_owned());
            }
            12 if leds.is_none() => leds = Some(u16::from(h[1])),
            3 | 12 => return Err(invalid()),
            _ => {}
        }
    }
    name.zip(leds).ok_or_else(invalid)
}

pub(super) fn duties(channels: &[CoolingChannel], requested: &Duties) -> DeviceResult<(Duties, Vec<u8>)> {
    let invalid = || DeviceError::not_allowed("Specify a valid duty for each LINK fan and pump.");
    if requested.len() != channels.len() {
        return Err(invalid());
    }
    let mut held = Duties::new();
    let mut packet = vec![u8::try_from(channels.len()).map_err(|_| invalid())?];
    for c in channels {
        let &value = requested.get(&c.index).ok_or_else(invalid)?;
        if value > 100 || (c.kind == ChannelKind::Pump && value < MIN_PUMP_PERCENT) {
            return Err(invalid());
        }
        // No reliable zero-RPM capability in the chain descriptor. Use the conservative spinning floor.
        let value = value.max(20);
        held.insert(c.index, value);
        packet.extend([c.index, 0, value, 0]);
    }
    Ok((held, packet))
}
