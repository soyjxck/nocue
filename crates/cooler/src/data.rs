// SPDX-License-Identifier: GPL-3.0-or-later
// Cooler models and LED status handling from OpenLinkHub src/devices/cc/cc.go getDeviceType, getLedDevices, getDeviceData, setSpeed (GPL-3.0-or-later).
use crate::{model::Board, ports::port_kind};
use nocue_bragi::{Call, File, Property};
use nocue_core::device::{
    ChannelKind, ChannelReading, CoolingChannel, CoolingReading, DeviceError, DeviceIdentity, DeviceResult, Duties, Fault, LedShape,
    LedZone, MIN_PUMP_PERCENT,
};
use nocue_core::{
    device::Measured,
    option::{DeviceOption, Options},
    sensor::SensorKind,
};
use nocue_custody::Situation;
use std::io::Write;

const PORTS: usize = 7;

// Only cosmetic discovery can fail independently. Never swallow cancellation or loss of the handle.
pub(super) fn optional<T>(result: DeviceResult<T>, part: &str) -> DeviceResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if matches!(e.fault, Fault::BadReply | Fault::Timeout) => {
            let _ = writeln!(std::io::stderr(), "Commander Core {part} unavailable. {e}");
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub(super) fn identify(call: &mut Call<'_>, situation: &Situation<'_>, lcd: bool, board: Board) -> DeviceResult<DeviceIdentity> {
    let firmware = optional(call.firmware(), "firmware version")?
        .map(|[major, minor, lo, hi]| format!("{major}.{minor}.{}", u16::from_le_bytes([lo, hi])));
    let name = if board.has_coolant() {
        optional(aio_name(call, lcd), "model")?.unwrap_or_else(|| "Unknown AIO".into())
    } else {
        board.name.into()
    };
    Ok(DeviceIdentity { id: situation.id.into(), name, firmware, is_tested: situation.is_tested })
}

fn aio_name(call: &mut Call<'_>, lcd: bool) -> DeviceResult<String> {
    let pump = call.property(Property::PUMP)?[0];
    let [lo, hi] = call.property(Property::RADIATOR)?;
    let radiator = u16::from_le_bytes([lo, hi]);
    let series = match radiator {
        240 => "H100i",
        280 => "H115i",
        360 => "H150i",
        420 => "H170i",
        _ => "",
    };
    let known = match pump {
        1 => !lcd,
        2 => !lcd && matches!(radiator, 240 | 360),
        3 => radiator != 280,
        5 => true,
        6 => matches!(radiator, 240 | 360),
        _ => false,
    };
    let name = if known && !series.is_empty() {
        let cover = if lcd { "LCD" } else { "CAPELLIX" };
        let suffix = if pump >= 5 { " XT" } else { "" };
        format!("{series} ELITE {cover}{suffix}")
    } else {
        "Unknown AIO".into()
    };
    Ok(name)
}

pub(super) fn records<const N: usize>(data: &[u8], min: usize, max: usize) -> DeviceResult<&[[u8; N]]> {
    let invalid = || DeviceError::bad_reply("The cooler returned an invalid record count.");
    let (&count, bytes) = data.split_first().ok_or_else(invalid)?;
    let n = usize::from(count);
    if !(min..=max).contains(&n) {
        return Err(invalid());
    }
    bytes.as_chunks::<N>().0.get(..n).ok_or_else(invalid)
}

fn name(index: usize) -> String {
    if index == 0 { "Pump".into() } else { format!("Fan {index}") }
}

fn ports(data: &[u8], board: Board) -> DeviceResult<Vec<u8>> {
    let entries = records::<1>(data, board.ports, board.ports)?.as_flattened();
    if !board.has_coolant() && entries.iter().any(|&s| !board.connected(s) && !matches!(s, 0 | 1)) {
        // A corrupt map could otherwise leave a pump out of the full-speed packet.
        return Err(DeviceError::bad_reply("The controller returned an unknown fan port status."));
    }
    Ok(entries.to_vec())
}

pub(super) fn channels(data: &[u8], board: Board, saved: &Options, options: &mut Vec<DeviceOption>) -> DeviceResult<Vec<CoolingChannel>> {
    let map = ports(data, board)?;
    if board.has_coolant() && !board.connected(map[0]) {
        return Err(DeviceError::bad_reply("The cooler did not report a pump."));
    }
    let mut channels = Vec::new();
    for (index, status) in map.into_iter().enumerate() {
        let (kind, name) = if board.has_coolant() {
            (if index == 0 { ChannelKind::Pump } else { ChannelKind::Fan }, name(index))
        } else {
            port_kind(index + 1, saved, options)
        };
        if board.connected(status) {
            // Other hubs have the same duty write. No example of a live duty read from them was found.
            channels.push(CoolingChannel { index: index as u8, key: index.to_string(), kind, name, tells_duty: board.has_coolant() });
        }
    }
    Ok(channels)
}

pub(super) fn zones(data: &[u8]) -> DeviceResult<Vec<LedZone>> {
    let mut zones = Vec::new();
    let mut offset = 0;
    for (index, &[status, _, lo, hi]) in records::<4>(data, PORTS, PORTS)?.iter().enumerate() {
        // Firmware 2.0.19 uses 02 03 for the pump ring and 02 00 for the fans.
        if status != 2 {
            continue;
        }
        let count = usize::from(u16::from_le_bytes([lo, hi]));
        if !(1..=255).contains(&count) {
            return Err(DeviceError::bad_reply("The cooler reported an invalid LED count."));
        }
        let id = if index == 0 { "pump".into() } else { format!("fan{index}") };
        let shape = if count == 10 { LedShape::Strip } else { LedShape::Ring };
        zones.push(LedZone { id, name: name(index), shape, offset, count, places: vec![] });
        offset += count; // At most seven ports of 255 LEDs.
    }
    Ok(zones)
}

pub(super) fn duties(channels: &[CoolingChannel], requested: &Duties) -> DeviceResult<Vec<u8>> {
    if requested.len() != channels.len() || channels.is_empty() || channels.len() > PORTS {
        return Err(DeviceError::not_allowed("Specify each connected channel once."));
    }
    let mut data = vec![channels.len() as u8];
    for channel in channels {
        let min = if channel.kind == ChannelKind::Pump { MIN_PUMP_PERCENT } else { 0 };
        let &value = requested
            .get(&channel.index)
            .filter(|&&v| (min..=100).contains(&v))
            .ok_or_else(|| DeviceError::not_allowed(format!("Set {} to a value from {min} to 100%.", channel.name)))?;
        data.extend([channel.index, 0, value, 0]);
    }
    Ok(data)
}

pub(super) fn temperatures(data: &[u8]) -> DeviceResult<(Option<f64>, Option<f64>)> {
    let sensors = records::<3>(data, 1, 2)?;
    let temperature = |[status, lo, hi]: [u8; 3], min: i16, max: i16| {
        let tenths = i16::from_le_bytes([lo, hi]);
        (status == 0 && (min..=max).contains(&tenths)).then_some(f64::from(tenths) / 10.0)
    };
    Ok((temperature(sensors[0], 10, 990), sensors.get(1).and_then(|&s| temperature(s, -400, 1250))))
}

fn probes(data: &[u8]) -> DeviceResult<(Option<f64>, Option<f64>)> {
    let probes = records::<3>(data, 2, 2)?;
    let decode = |[status, lo, hi]: [u8; 3]| {
        let tenths = i16::from_le_bytes([lo, hi]);
        (status == 0 && (-400..=1250).contains(&tenths)).then_some(f64::from(tenths) / 10.0)
    };
    Ok((decode(probes[0]), decode(probes[1])))
}

fn speeds(data: &[u8], board: Board) -> DeviceResult<[Option<u16>; PORTS]> {
    let mut result = [None; PORTS];
    for (slot, pair) in result.iter_mut().zip(records::<2>(data, board.ports, board.ports)?) {
        let value = u16::from_le_bytes(*pair);
        *slot = (value <= 10_000).then_some(value);
    }
    Ok(result)
}

fn read_duties(data: &[u8], channels: &[CoolingChannel]) -> DeviceResult<[Option<u8>; PORTS]> {
    let entries = records::<4>(data, channels.len(), PORTS)?;
    let invalid = || DeviceError::bad_reply("The cooler returned a corrupt duty list.");
    if entries.len() != channels.len() && entries.len() != PORTS {
        return Err(invalid());
    }
    let mut seen = [false; PORTS];
    let mut result = [None; PORTS];
    for &[index, mode, value, pad] in entries {
        let i = usize::from(index);
        if i >= PORTS || seen[i] || mode != 0 || pad != 0 {
            return Err(invalid());
        }
        seen[i] = true;
        result[i] = (value <= 100).then_some(value);
    }
    if channels.iter().any(|c| seen.get(usize::from(c.index)) != Some(&true)) {
        return Err(invalid());
    }
    Ok(result)
}

/// Reads one part after the other. A part that did not arrive in one piece is missing, and so is everything after the connection broke or
/// somebody asked for a stop. Whatever was measured before that counts all the same: it may be the news that the coolant is too hot.
struct Parts<'a, 'b> {
    call: &'a mut Call<'b>,
    failure: Option<DeviceError>,
    broken: Option<DeviceError>,
    /// At least one part made sense, even if it says that nothing can be measured.
    has_answered: bool,
    has_coolant: bool,
}

impl Parts<'_, '_> {
    fn read<T>(&mut self, endpoint: File, decode: impl FnOnce(&[u8]) -> DeviceResult<T>) -> Option<T> {
        if self.broken.is_some() {
            return None;
        }
        let result = if self.has_coolant && endpoint == File::TEMPERATURES {
            self.call.temperatures(|data| temperatures(data).ok()?.0.map(|v| (v * 10.0).round() as i16))
        } else {
            self.call.measure(endpoint)
        };
        match result.and_then(|data| decode(&data)) {
            Ok(value) => {
                self.has_answered = true;
                return Some(value);
            }
            Err(e) if e.is_lost() || e.fault == Fault::Stopped => self.broken = Some(e),
            Err(e) => {
                self.failure.get_or_insert(e);
            }
        }
        None
    }
}

pub(super) fn sample(
    call: &mut Call<'_>,
    channels: &[CoolingChannel],
    pending_fans: &mut u8,
    first_probe: &mut Option<usize>,
    board: Board,
) -> DeviceResult<CoolingReading> {
    let previous = std::mem::take(pending_fans);
    let mut parts = Parts { call, failure: None, broken: None, has_answered: false, has_coolant: board.has_coolant() };
    let temps = parts.read(File::TEMPERATURES, if board.has_coolant() { temperatures } else { probes });
    let map = parts.read(File::PORTS, |data| ports(data, board));
    if let Some(ports) = &map {
        for (i, &status) in ports.iter().enumerate().skip(usize::from(board.has_coolant())) {
            if board.connected(status) && !channels.iter().any(|c| usize::from(c.index) == i) {
                let bit = 1u8 << i;
                if previous & bit != 0 {
                    parts.broken = Some(DeviceError::lost(format!("A fan appeared on port {i}. Reconnect to control it.")));
                }
                *pending_fans |= bit;
            }
        }
    }
    let rpm = parts.read(File::SPEEDS, |data| speeds(data, board));
    let duty = if board.has_coolant() { parts.read(File::DUTIES, |data| read_duties(data, channels)) } else { None };
    let (first, second) = temps.unwrap_or_default();
    let mut others = vec![];
    let (coolant, probe) = if board.has_coolant() {
        (first, second)
    } else {
        let values = [first, second];
        for (i, value) in values.into_iter().enumerate() {
            if let Some(value) = value {
                // Bind the unnumbered alias once. Losing that probe must trigger sensor fallback.
                first_probe.get_or_insert(i);
                let n = i + 1;
                others.push(Measured { id: format!("probe{n}"), name: format!("Probe {n}"), kind: SensorKind::Temperature, value });
            }
        }
        (None, first_probe.and_then(|i| values.get(i).copied().flatten()))
    };
    let channels: Vec<_> = channels
        .iter()
        .map(|channel| {
            let index = channel.index;
            let i = usize::from(index);
            // Status 02 can leave stale RPM in the speed slot. A genuine zero with status 07 matters.
            let rpm = map.as_ref().filter(|m| m.get(i) == Some(&board.spinning)).and_then(|_| rpm.as_ref()?.get(i).copied().flatten());
            let duty = duty.as_ref().and_then(|d| d.get(i).copied().flatten());
            ChannelReading { index, rpm, duty }
        })
        .collect();
    match parts {
        // A cooler that answers and has nothing to say is not a silent one. Its pump may stand still.
        Parts { has_answered: true, broken, .. } => Ok(CoolingReading { coolant, probe, channels, others, broken }),
        Parts { broken, failure, .. } => {
            Err(broken.or(failure).unwrap_or_else(|| DeviceError::bad_reply("The cooler returned no readings.")))
        }
    }
}
