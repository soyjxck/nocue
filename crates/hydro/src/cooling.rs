// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl driver/hydro_platinum.py (initialize, get_status, _prepare_profile,
// _generate_cooling_payload, _send_set_cooling), util.py (fraction_of_byte) and
// tests/test_hydro_platinum.py, Jonas Malaco and contributors, GPL-3.0-or-later.
// OpenLinkHub src/devices/elite/elite.go (getDeviceData, setSpeed), Nikola Jurkovic, GPL-3.0-or-later.
use std::collections::BTreeMap;

use nocue_core::{
    config::CurvePoint,
    cooling::OwnRule,
    device::{ChannelReading, CoolingReading, DeviceError, DeviceResult, Duties, MIN_PUMP_PERCENT},
    limit::Limit,
};

use crate::protocol::{Packet, Turn};

pub(super) const POINTS: usize = 7;
pub(super) const CRITICAL: u8 = 60;

pub(super) fn status(turn: &Turn<'_>, limit: &Limit) -> DeviceResult<Packet> {
    let mut request = [0; 64];
    request[2] = 0xff;
    turn.send(request, limit)
}

pub(super) fn firmware(reply: &Packet) -> DeviceResult<String> {
    let (version, build) = (reply[2], reply[3]);
    if version == 0 || version == 0xff {
        return Err(DeviceError::bad_reply("The Hydro cooler did not give a valid firmware version."));
    }
    // liquidctl issue 201: 1.0.32 could stop the second fan until power was cut.
    if version < 0x11 {
        return Err(DeviceError::not_allowed("Hydro firmware before 1.1.0 can stop a fan, so noCUE leaves this cooler alone."));
    }
    Ok(format!("{}.{}.{}", version >> 4, version & 15, build))
}

// A pump has no programmable ratio. These percentages name its three settings:
// the allowed minimum, the 0xAA of Balanced in liquidctl's H115i samples, and
// maximum. They are not RPM estimates. Always choose the first sufficient step.
pub(super) const STEPS: [u8; 3] = [MIN_PUMP_PERCENT, 67, 100];

fn pump(percent: u8) -> DeviceResult<u8> {
    if !(MIN_PUMP_PERCENT..=100).contains(&percent) {
        return Err(invalid());
    }
    STEPS.iter().position(|&step| step >= percent).map(|i| i as u8).ok_or_else(invalid)
}

pub(super) fn reading(reply: &Packet, fans: u8, reports_program: bool) -> CoolingReading {
    let temp = f64::from(reply[8]) + f64::from(reply[7]) / 255.0;
    let mut channels = Vec::new();
    for (index, base) in (0..=fans).zip([28, 14, 21, 42]) {
        let speed = u16::from_le_bytes([reply[base + 1], reply[base + 2]]);
        let rpm = (speed <= 10000).then_some(speed);
        let actual = ((u16::from(reply[base]) * 100 + 127) / 255) as u8;
        // On a different status layout byte 24 may mean something else.
        // The measured ratio at byte 28 is still available, as in liquidctl.
        let duty = if index == 0 && reports_program {
            // Return the selected step read from the cooler. The instantaneous
            // ratio can still be ramping. Preserve a reading below the safety
            // floor, especially a stopped pump, whatever the selected mode.
            STEPS.get(usize::from(reply[24])).map(|&step| if actual < MIN_PUMP_PERCENT { actual } else { step })
        } else {
            Some(actual)
        };
        channels.push(ChannelReading { index, rpm, duty });
    }
    CoolingReading { coolant: (1.0..=99.0).contains(&temp).then_some(temp), channels, ..Default::default() }
}

/// Captures have a little-endian running count here. A decrease can mean a
/// reset during sleep. On wrap it costs one extra installation of the rules.
pub(super) fn counter(reply: &Packet) -> u16 {
    u16::from_le_bytes([reply[5], reply[6]])
}

fn invalid() -> DeviceError {
    DeviceError::not_allowed("Set every channel from 0 to 100%, pumps from 50%. Use up to seven rising points reaching 100% by 60 °C.")
}

pub(super) fn validate(points: &[CurvePoint], minimum: u8) -> DeviceResult<()> {
    if points.is_empty() || points.len() > POINTS {
        return Err(invalid());
    }
    let mut full = false;
    let mut previous = None;
    for &CurvePoint { temperature, percent } in points {
        if !(0.0..=255.0).contains(&temperature)
            || !(minimum..=100).contains(&percent)
            || previous.is_some_and(|(t, p)| temperature <= t || percent < p)
        {
            return Err(invalid());
        }
        full |= percent == 100 && temperature <= f64::from(CRITICAL);
        previous = Some((temperature, percent));
    }
    if full { Ok(()) } else { Err(invalid()) }
}

// Rounded up. liquidctl rounds to the nearest, but a fan must never be slower
// than the curve that the user has drawn. Read back, it is the same percentage.
fn fraction(percent: u8) -> u8 {
    (u16::from(percent.min(100)) * 255).div_ceil(100) as u8
}

fn curve(points: &[CurvePoint]) -> [u8; 14] {
    // The hardware takes whole degrees. Move a rise earlier, and keep the
    // higher value when two points land on the same degree.
    let mut pairs = [[CRITICAL, 255]; POINTS];
    let mut used = 0;
    for point in points {
        let degree = point.temperature as u8;
        if used > 0 && pairs[used - 1][0] == degree {
            used -= 1
        }
        pairs[used] = [degree, fraction(point.percent)];
        used += 1;
        if point.percent == 100 {
            break;
        }
    }
    let mut data = [0; 14];
    data.copy_from_slice(pairs.as_flattened());
    data
}

fn header(feature: u8, mode: u8) -> Packet {
    let mut data = [0; 64];
    data[1] = feature;
    data[2..11].copy_from_slice(&[0x14, 0, 0xff, 5, 0xff, 0xff, 0xff, 0xff, 0xff]);
    data[0x17] = mode;
    data[0x1d] = POINTS as u8;
    data
}

fn fan(packet: &mut Packet, second: bool, rule: &OwnRule) -> DeviceResult<()> {
    let (mode, start) = if second { (0x11, 0x2c) } else { (0x0b, 0x1e) };
    let data = match rule {
        OwnRule::Fixed(100) => {
            packet[mode] = 2;
            packet[mode + 5] = 255;
            return Ok(());
        }
        OwnRule::Fixed(p) if *p < 100 => {
            // A permanently flat duty would defeat the independent hot-coolant
            // protection. Stay flat up to 59 °C and reach full speed at 60.
            curve(&[
                CurvePoint { temperature: 0.0, percent: *p },
                CurvePoint { temperature: 59.0, percent: *p },
                CurvePoint { temperature: 60.0, percent: 100 },
            ])
        }
        OwnRule::Fixed(_) => return Err(invalid()),
        OwnRule::Curve(points) => {
            validate(points, 0)?;
            curve(points)
        }
    };
    // Mode 0 uses the internal sensor. Mode 1 would require a running PC.
    packet[start..start + 14].copy_from_slice(&data);
    Ok(())
}

pub(super) struct Program {
    main: Packet,
    third: Option<Packet>,
}

impl Program {
    pub fn full(fans: u8) -> DeviceResult<Self> {
        Self::rules(fans, &(0..=fans).map(|i| (i, OwnRule::Fixed(100))).collect())
    }

    pub fn duties(fans: u8, requested: &Duties) -> DeviceResult<(Self, Duties)> {
        // Only emergency full speed is allowed outside set_rules for fans.
        if requested.len() != usize::from(fans) + 1 || (1..=fans).any(|i| requested.get(&i) != Some(&100)) {
            return Err(DeviceError::not_allowed("Use coolant rules for Hydro fans, or set all fans to full speed."));
        }
        let mode = pump(*requested.get(&0).ok_or_else(invalid)?)?;
        let mut program = Self::full(fans)?;
        program.main[0x17] = mode;
        let mut held = requested.clone();
        held.insert(0, STEPS[usize::from(mode)]);
        Ok((program, held))
    }

    pub fn rules(fans: u8, rules: &BTreeMap<u8, OwnRule>) -> DeviceResult<Self> {
        if rules.len() != usize::from(fans) + 1 {
            return Err(invalid());
        }
        let get = |i| rules.get(&i).ok_or_else(invalid);
        let mode = match get(0)? {
            OwnRule::Fixed(p) => pump(*p)?,
            OwnRule::Curve(points) => {
                validate(points, MIN_PUMP_PERCENT)?;
                // There is no pump curve. Its only safe upper bound is Extreme.
                2
            }
        };
        let mut main = header(0, mode);
        fan(&mut main, false, get(1)?)?;
        if fans >= 2 {
            fan(&mut main, true, get(2)?)?
        }
        let third = if fans == 3 {
            let mut extra = header(3, 0xff);
            fan(&mut extra, false, get(3)?)?;
            Some(extra)
        } else {
            None
        };
        Ok(Self { main, third })
    }

    pub fn apply(&self, turn: &Turn<'_>, limit: &Limit) -> DeviceResult<()> {
        // Keep both locks for the pair. As in liquidctl, fan 3 goes first with
        // the pump byte FF. Every half, including the previous one, is safe on
        // its own if the cable is pulled or a stop interrupts the second write.
        if let Some(third) = self.third {
            return turn.send_pair(third, self.main, limit);
        }
        turn.send(self.main, limit)?;
        Ok(())
    }

    pub fn matches(&self, reply: &Packet, fans: u8) -> bool {
        // No command reads the curve itself. The mode and fixed target bytes
        // below are inferred from the two H115i status captures in liquidctl.
        // The live duty can still be ramping. Fan 3 has no verified mode offset.
        reply[24] == self.main[0x17]
            && (0..fans).zip([(10, 0x0b), (17, 0x11)]).all(|(_, (status, mode))| {
                let fixed = self.main[mode] == 2;
                reply[status] == self.main[mode] && (!fixed || reply[status + 1] == 255)
            })
    }
}
