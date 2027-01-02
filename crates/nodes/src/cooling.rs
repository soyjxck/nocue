// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl driver/commander_pro.py (_initialize_directly, _get_status_directly, set_fixed_speed),
// Marshall Asch and contributors, GPL-3.0-or-later. OpenLinkHub src/devices/cpro/cpro.go
// (getDeviceData, setSpeed), Nikola Jurkovic, GPL-3.0-or-later.
// Linux drivers/hwmon/corsair-cpro.c (get_data, ccp_read, set_pwm), Marius Zachmann, GPL-2.0-or-later.
use nocue_core::{
    device::{ChannelKind, ChannelReading, CoolingChannel, CoolingReading, DeviceError, DeviceResult, Duties, Fault, Measured},
    limit::Limit,
    sensor::SensorKind,
};

use crate::{
    protocol::{Reply, Turn, Wire},
    settings::Control,
};

pub(super) fn firmware(turn: &Turn<'_>, limit: &Limit) -> DeviceResult<String> {
    let [major, minor, build, ..] = turn.ask(&[0x02], limit)?;
    if [major, minor, build] == [0; 3] || [major, minor, build] == [0xff; 3] {
        return Err(DeviceError::bad_reply("The fan controller reported invalid firmware. Check its connection."));
    }
    Ok(format!("{major}.{minor}.{build}"))
}

pub(super) type FanMap = [u8; 6];

fn fans(data: Reply) -> DeviceResult<FanMap> {
    let [a, b, c, d, e, f, ..] = data;
    let map = [a, b, c, d, e, f];
    if map.iter().any(|&kind| kind > 2) {
        return Err(DeviceError::bad_reply("The controller reported an unknown fan type."));
    }
    Ok(map)
}

pub(super) fn connected(turn: &Turn<'_>, limit: &Limit) -> DeviceResult<FanMap> {
    let map = fans(turn.ask(&[0x20], limit)?)?;
    if map == [0; 6] {
        // An empty ACK also looks like six disconnected fans. Some cold starts give all
        // zeroes, even for firmware (liquidctl issue 538). Never let that certify a handback.
        firmware(turn, limit)?;
        return fans(turn.ask(&[0x20], limit)?);
    }
    Ok(map)
}

pub(super) fn check_map(turn: &Turn<'_>, expected: FanMap, limit: &Limit) -> DeviceResult<()> {
    if connected(turn, limit)? == expected {
        Ok(())
    } else {
        // A queued writer must not use the previous port roles after a change.
        turn.disconnect();
        Err(DeviceError::lost("The connected fans changed. Reconnect the controller."))
    }
}

fn unconfirmed() -> DeviceError {
    DeviceError::bad_reply("A fan did not confirm its speed setting.")
}

fn active_ports(map: FanMap) -> impl Iterator<Item = (u8, u8)> {
    (0..6).zip(map).filter(|&(_, kind)| kind != 0)
}

// Linux ccp_is_visible exposes 22 for both fan types. It documents 12 for RPM or curve
// control. The family survey also expects it on a 3-pin fan. Probe after a fixed 23 and
// require every channel that can answer to confirm, including 3-pin outputs.
fn reports_full(turn: &Turn<'_>, port: u8, kind: u8, limit: &Limit) -> DeviceResult<bool> {
    match turn.fixed_duty(port, limit)? {
        Some(100) => Ok(true),
        None if kind == 1 => Ok(false),
        _ => Err(unconfirmed()),
    }
}

pub(super) fn start(turn: &Turn<'_>, map: FanMap, limit: &Limit) -> DeviceResult<Vec<CoolingChannel>> {
    let ports: Vec<_> = active_ports(map).collect();
    write_full(turn, ports.iter().map(|&(port, _)| port), limit)?;
    let mut channels = Vec::new();
    for (port, kind) in ports {
        let tells_duty = reports_full(turn, port, kind, limit)?;
        // The settings and sensors use the numbers printed on the controller. The wire starts at zero.
        let index = port + 1;
        channels.push(CoolingChannel { index, key: index.to_string(), kind: ChannelKind::Fan, name: format!("Fan {index}"), tells_duty });
    }
    Ok(channels)
}

pub(super) fn confirms(turn: &Turn<'_>, channels: &[CoolingChannel], duties: &Duties, limit: &Limit) -> DeviceResult<()> {
    for fan in channels.iter().filter(|c| c.tells_duty) {
        let actual = turn.fixed_duty(fan.index - 1, limit)?.ok_or_else(unconfirmed)?;
        if Some(&actual) != duties.get(&fan.index) {
            return Err(unconfirmed());
        }
    }
    Ok(())
}

fn terminal(e: &DeviceError) -> bool {
    matches!(e.fault, Fault::ConnectionLost | Fault::Stopped)
}

/// Send every safety write before waiting for readback. Even with a deaf USB endpoint,
/// reserve a share of the time for every remaining fan. A refusal on one cannot skip another.
fn write_full(turn: &Turn<'_>, ports: impl ExactSizeIterator<Item = u8>, limit: &Limit) -> DeviceResult<()> {
    let mut result = Ok(());
    let count = ports.len();
    for (i, port) in ports.enumerate() {
        let slice = limit.at_most(limit.remaining() / (count - i + 1) as u32);
        if let Err(e) = turn.ask(&[0x23, port, 100], &slice) {
            if terminal(&e) {
                return Err(e);
            }
            result = Err(e);
        }
    }
    result
}

pub(super) fn ensure_full(turn: &Turn<'_>, channels: &[CoolingChannel], limit: &Limit) -> DeviceResult<()> {
    let duties = channels.iter().map(|fan| (fan.index, 100)).collect();
    set(turn, &duties, limit)?;
    confirms(turn, channels, &duties, limit)
}

/// A fresh handle knows nothing about the ports. Write every output before any queries.
/// A bare ACK can belong to another writer, so read back every connected fan that can report.
pub(super) fn rescue(turn: &Turn<'_>, limit: &Limit) -> DeviceResult<bool> {
    write_full(turn, 0..6, limit)?;
    for (port, kind) in active_ports(connected(turn, limit)?) {
        reports_full(turn, port, kind, limit)?;
    }
    Ok(true)
}

pub(super) fn set(turn: &Turn<'_>, duties: &Duties, limit: &Limit) -> DeviceResult<()> {
    // The whole map was validated before taking the wire. No fan mode or profile writes.
    if duties.values().all(|&d| d == 100) {
        return write_full(turn, duties.keys().map(|index| index - 1), limit);
    }
    for (&index, &percent) in duties {
        if let Err(e) = turn.ask(&[0x23, index - 1, percent], limit) {
            if !terminal(&e) {
                // There is no atomic six-output write. Don't strand an early channel at
                // a low duty when a later one refuses.
                write_full(turn, duties.keys().map(|index| index - 1), limit)?;
            }
            return Err(e);
        }
    }
    Ok(())
}

struct Sample<'a> {
    wire: &'a Wire,
    limit: &'a Limit,
    failure: Option<DeviceError>,
    broken: Option<DeviceError>,
    answered: bool,
}

impl Sample<'_> {
    fn part<T>(&mut self, read: impl FnOnce(&Turn<'_>, &Limit) -> DeviceResult<T>) -> Option<T> {
        if self.broken.is_some() {
            return None;
        }
        match self.wire.cooling(self.limit, false).and_then(|turn| read(&turn, self.limit)) {
            Ok(value) => {
                self.answered = true;
                return Some(value);
            }
            Err(e) if terminal(&e) || self.limit.remaining().is_zero() => self.broken = Some(e),
            Err(e) => self.failure = Some(e),
        }
        None
    }

    fn ask(&mut self, command: &[u8]) -> Option<Reply> {
        self.part(|turn, limit| turn.ask(command, limit))
    }
}

pub(super) fn sample(wire: &Wire, control: &Control, limit: &Limit) -> DeviceResult<CoolingReading> {
    let mut parts = Sample { wire, limit, failure: None, broken: None, answered: false };
    let mut reading = CoolingReading::default();
    let probes = parts.part(|turn, limit| {
        let reply = turn.ask(&[0x10], limit)?;
        if reply[..4].iter().any(|&p| p > 1) {
            return Err(DeviceError::bad_reply("Invalid temperature probe list."));
        }
        Ok(reply)
    });
    if let Some(map) = probes {
        if let Some(first) = map[..4].iter().position(|&p| p == 1) {
            // Pin by reported presence, even if that probe's first value is corrupt.
            let _ = control.first_probe.set(first);
        }
        for (i, &present) in map[..4].iter().enumerate() {
            if present == 0 {
                continue;
            }
            let Some([hi, lo, ..]) = parts.ask(&[0x11, i as u8]) else { continue };
            // Linux ccp_read casts to s16. Unlike the unsigned conversion in liquidctl
            // and OpenLinkHub this also represents a probe below freezing.
            let raw = i16::from_be_bytes([hi, lo]);
            if (-4000..=12500).contains(&raw) {
                let value = f64::from(raw) / 100.0;
                // Also keep the physical sensor ID even when it is the first connected probe.
                if control.first_probe.get() == Some(&i) {
                    reading.probe = Some(value)
                }
                reading.others.push(Measured {
                    id: format!("probe{}", i + 1),
                    name: format!("Probe {}", i + 1),
                    kind: SensorKind::Temperature,
                    value,
                });
            }
        }
    }
    let map = parts.part(|turn, limit| check_map(turn, control.ports, limit));
    for fan in &control.channels {
        let port = fan.index - 1;
        let rpm = map.and_then(|()| parts.ask(&[0x21, port])).map(|[hi, lo, ..]| u16::from_be_bytes([hi, lo])).filter(|&n| n <= 10000);
        let duty = map
            .filter(|_| fan.tells_duty)
            .and_then(|()| parts.part(|turn, limit| turn.fixed_duty(port, limit)))
            .flatten()
            .filter(|&d| d <= 100);
        reading.channels.push(ChannelReading { index: fan.index, rpm, duty });
    }
    for (rail, id, volts) in [(0, "12v", 12.0), (1, "5v", 5.0), (2, "3v3", 3.3)] {
        if let Some([hi, lo, ..]) = parts.ask(&[0x12, rail]) {
            let value = f64::from(u16::from_be_bytes([hi, lo])) / 1000.0;
            if (volts * 0.8..=volts * 1.2).contains(&value) {
                reading.others.push(Measured { id: id.into(), name: format!("+{volts} V rail"), kind: SensorKind::Voltage, value });
            }
        }
    }
    if !parts.answered {
        return Err(parts.broken.or(parts.failure).unwrap_or_else(|| DeviceError::bad_reply("The controller returned no readings.")));
    }
    reading.broken = parts.broken;
    Ok(reading)
}
