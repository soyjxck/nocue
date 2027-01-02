// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{virtuosorgbXTWU,hs80rgbW,hs80maxW,hs55W,virtuosomaxW,voidV2W}/
// matching .go files, updateStats, getMicrophoneStatus, configureHeadset, setSleepTimer, configureWheels,
// setupMicIndicatorStatus and writeColor (GPL-3.0-or-later).
// OpenLinkHub src/devices/{hs80maxW,hs80maxdongle,virtuosoWU,voidV2W}/ matching .go files,
// getDeviceFirmware (GPL-3.0-or-later).
// VIRTUOSO XT behaviour measured in tothestars1/cueless docs/hardware-notes.md
// (50c4f40, MIT) and Jegsu/corsair-virtuoso-wireless-ctl corsairvirtuosoctl.py (Apache-2.0).
use crate::{
    battery, flag, lock,
    model::{Model, Series},
};
use nocue_bragi::{File, Property, SharedDevice, Wire};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, Fault, Measured},
    limit::Limit,
    option::{Choice, DeviceOption, OptionKind, OptionValue},
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

fn read(wire: &Wire, id: u16, limit: &Limit) -> DeviceResult<u32> {
    let short = limit.at_most(Duration::from_millis(150));
    wire.call(&short).property(Property::read_only(id)).map(u32::from_le_bytes)
}

// GET echoes the command but not the property. A delayed mute reply looks exactly like "charging".
fn confirmed(wire: &Wire, id: u16, limit: &Limit) -> DeviceResult<u32> {
    let value = read(wire, id, limit)?;
    if read(wire, id, limit)? != value {
        return Err(DeviceError::bad_reply("The headset sent conflicting settings. Try again."));
    }
    Ok(value)
}

// Headsets and newer dongles use report bytes 4 to 6. Require matching replies as
// for other GETs because the property ID is missing from the reply.
pub(crate) fn firmware(wire: &Wire, receiver: bool, limit: &Limit) -> DeviceResult<Option<String>> {
    let [major, minor, patch, _] = confirmed(wire, 0x13, limit)?.to_le_bytes();
    // HeadsetControl tests/test_corsair_void_v2w.cpp records 0.16.118
    // for the HS80 MAX receiver. Reject blank or switch-sized replies.
    let valid_zero = receiver && wire.info().product_id == 0x0a97 && minor != 0 && patch != 0;
    Ok(((major != 0 || valid_zero) && ![major, minor, patch].contains(&255)).then(|| format!("{major}.{minor}.{patch}")))
}

fn optional<T>(result: DeviceResult<T>, limit: &Limit) -> DeviceResult<Option<T>> {
    limit.check()?;
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if matches!(e.fault, Fault::BadReply | Fault::Timeout) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn readings(model: Model, wire: &Wire, limit: &Limit) -> DeviceResult<Vec<Measured>> {
    let mut out = vec![];
    // Small values may be delayed switch replies. Accept a genuine flat battery only if confirmed.
    let level = match read(wire, 0x0f, limit) {
        Ok(v @ 10..=1000) => Some(v),
        Ok(_) | Err(DeviceError { fault: Fault::BadReply, .. }) => optional(confirmed(wire, 0x0f, limit), limit)?.filter(|v| *v <= 1000),
        Err(e) => return Err(e),
    };
    if let Some(level) = level {
        out.push(battery(f64::from(level) / 10.0));
    }
    if let Some(v) = optional(confirmed(wire, 0x10, limit), limit)? {
        if model.series == Series::Xt && (1..=3).contains(&v) {
            out.push(flag("charging", "Charging", v == 1));
            out.push(flag("battery.full", "Fully charged", v == 3));
        } else if matches!(v, 1 | 2) {
            out.push(flag("charging", "Charging", v == 1));
        }
    }
    if let Some(id) = model.mic()
        && let Some(v @ 0..=1) = optional(confirmed(wire, id, limit), limit)?
    {
        out.push(flag("muted", "Microphone muted", v == 1));
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    Sleep,
    Sidetone,
    Level,
    Brightness,
    Noise,
    Left,
    Right,
    Indicator,
}
use OptionValue::{Number, Switch};
use Setting::*;

fn choice(items: &[(&str, &str)]) -> OptionKind {
    OptionKind::Choice(items.iter().map(|&(id, name)| Choice { id: id.into(), name: name.into() }).collect())
}
impl Setting {
    fn specs(self) -> (&'static str, &'static str, u16, OptionKind) {
        let percent = OptionKind::Number { min: 0, max: 100, step: 1, unit: "%".into() };
        match self {
            Sleep => ("sleep", "Sleep after (0 for never)", 0x0d, OptionKind::Number { min: 0, max: 90, step: 1, unit: "min".into() }),
            Sidetone => ("sidetone", "Hear my voice", 0x46, OptionKind::Switch),
            Level => ("sidetone_level", "Sidetone volume", 0x47, percent),
            Brightness => ("brightness", "Headset brightness", 2, percent),
            Noise => ("noise", "Noise cancellation", 0xd1, choice(&[("off", "Off"), ("on", "On"), ("transparency", "Transparency")])),
            Left | Right => {
                let (id, name, prop) = if self == Left { ("left_wheel", "Left wheel", 0xd2) } else { ("right_wheel", "Right wheel", 0xd3) };
                (id, name, prop, choice(&[("system", "System volume"), ("bluetooth", "Bluetooth volume")]))
            }
            Indicator => ("mic_light", "Microphone light", 0xd4, OptionKind::Switch),
        }
    }
    fn supported(self, model: Model) -> bool {
        match self {
            Sleep => true,
            Sidetone | Level => model.sidetone(),
            Brightness => matches!(model.series, Series::Xt | Series::Se),
            Noise | Left | Right | Indicator => model.series == Series::Max,
        }
    }
    fn load(self, wire: &Wire, limit: &Limit) -> DeviceResult<DeviceOption> {
        let (id, name, prop, kind) = self.specs();
        let bad = || DeviceError::bad_reply("The headset reported an invalid setting. Try again.");
        let raw = confirmed(wire, prop, limit)?;
        let value = match (self, raw) {
            (Sleep, 0) => Number(0),
            (Sleep, 1) => {
                // The XT capture confirms 0E. OLH's extra cable write to 37 is not needed there.
                let ms = confirmed(wire, 0x0e, limit)?;
                if !(60000..=5400000).contains(&ms) || !ms.is_multiple_of(60000) {
                    return Err(bad());
                }
                Number((ms / 60000) as i32)
            }
            (Level | Brightness, 0..=1000) if raw.is_multiple_of(10) => Number((raw / 10) as i32),
            (Sidetone, 0 | 1) => Switch(raw == 0),
            (Indicator, 0 | 2) => Switch(raw == 2),
            (Noise, 0..=2) | (Left | Right, 1..=2) => {
                let OptionKind::Choice(items) = &kind else { return Err(bad()) };
                let index = if self == Noise { raw } else { raw - 1 };
                OptionValue::Choice(items.get(index as usize).ok_or_else(bad)?.id.clone())
            }
            _ => return Err(bad()),
        };
        Ok(DeviceOption {
            id: id.into(),
            name: name.into(),
            group: "Headset".into(),
            kind,
            usual: value.clone(),
            value,
            is_kept: true,
            reopens: false,
        })
    }

    fn write(self, wire: &Wire, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let (_, _, prop, kind) = self.specs();
        let mut call = wire.call(limit);
        match (self, value) {
            (Sleep, Number(minutes)) => {
                call.set_kept(Property::kept(prop)?, [u8::from(*minutes != 0)])?;
                if *minutes != 0 {
                    call.set_kept(Property::kept(0x0e)?, (*minutes as u32 * 60000).to_le_bytes())?;
                }
            }
            (Sidetone, Switch(on)) => {
                call.set_kept(Property::kept(prop)?, [u8::from(!on)])?;
            }
            (Indicator, Switch(on)) => {
                call.set_kept(Property::kept(prop)?, [u8::from(*on) * 2])?;
            }
            (Level | Brightness, Number(percent)) => {
                call.set_kept(Property::kept(prop)?, (*percent as u16 * 10).to_le_bytes())?;
            }
            (Left | Right | Noise, OptionValue::Choice(id)) => {
                let OptionKind::Choice(items) = kind else { return Err(invalid()) };
                let index = items.iter().position(|v| v.id == *id).ok_or_else(invalid)?;
                call.set_kept(Property::kept(prop)?, [index as u8 + u8::from(self != Noise)])?;
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
}

pub(crate) fn invalid() -> DeviceError {
    DeviceError::not_allowed("Choose a setting this headset supports.")
}

const SETTINGS: [Setting; 8] = [Sleep, Level, Brightness, Noise, Sidetone, Left, Right, Indicator];
pub(crate) fn options(model: Model, wire: &Wire, limit: &Limit) -> DeviceResult<Vec<DeviceOption>> {
    let mut options = vec![];
    for setting in SETTINGS {
        if setting.supported(model)
            && let Some(option) = optional(setting.load(wire, limit), limit)?
        {
            options.push(option);
        }
    }
    Ok(options)
}

// Only poll settings that replied at open. An unsupported property could
// otherwise consume the whole poll every second. Keep every confirmed value
// even if a later property times out, and never hold the options lock over I/O.
pub(crate) fn refresh(model: Model, wire: &Wire, options: &Mutex<Vec<DeviceOption>>, muted_xt: bool, limit: &Limit) -> DeviceResult<()> {
    let known = {
        let options = lock(options);
        SETTINGS.map(|s| {
            if !s.supported(model) || muted_xt && s == Sidetone {
                return false;
            }
            let id = s.specs().0;
            options.iter().any(|o| o.is_kept && o.id == id)
        })
    };
    let mut fresh = Vec::new();
    for (setting, available) in SETTINGS.into_iter().zip(known) {
        if !available {
            continue;
        }
        match setting.load(wire, limit) {
            Ok(option) => fresh.push(option),
            Err(e) if e.fault == Fault::BadReply => continue,
            Err(e) if e.fault == Fault::Timeout => break,
            Err(e) => return Err(e),
        }
    }
    let mut options = lock(options);
    for option in fresh {
        if let Some(old) = options.iter_mut().find(|o| o.id == option.id) {
            old.value = option.value;
        }
    }
    Ok(())
}

// Kept. Resolve dependencies before switching mode. Never silently change an unrelated setting.
pub(crate) fn change(model: Model, device: &Arc<SharedDevice>, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
    let setting = SETTINGS.into_iter().find(|s| s.supported(model) && s.specs().0 == id).ok_or_else(invalid)?;
    let wire = device.wire();
    if !setting.specs().3.fits(value) {
        return Err(invalid());
    }
    if setting.load(wire, limit)?.value == *value {
        return Ok(());
    }
    match (setting, value) {
        // XT 46 mutes the sidetone when set. The headset itself sets it
        // during microphone mute. Never undo that, even on profile restore.
        (Sidetone, Switch(true)) if model.series == Series::Xt && confirmed(wire, 0x8e, limit)? != 0 => {
            return Err(DeviceError::not_allowed("Unmute the headset microphone before turning on sidetone."));
        }
        (Sidetone, Switch(true)) if matches!(model.series, Series::Max | Series::VoidV2) && confirmed(wire, 0xd1, limit)? != 0 => {
            return Err(DeviceError::not_allowed("Turn noise cancellation off before enabling sidetone."));
        }
        (Noise, OptionValue::Choice(mode)) if mode != "off" && confirmed(wire, 0x46, limit)? != 1 => {
            return Err(DeviceError::not_allowed("Turn sidetone off before enabling noise cancellation."));
        }
        _ => {}
    }
    // Mode changes can pop in the headphones. A read or unchanged setting never needs one.
    let job = device.acquire(limit)?;
    let result = setting.write(wire, value, limit);
    let release = job.release(&Limit::time_only(Duration::from_millis(500)));
    result.and(release)?;
    // A successful SET reply does not echo the property or prove the change
    // stuck. Read the whole setting after handback, including both timer fields.
    if setting.load(wire, limit)?.value != *value {
        return Err(DeviceError::bad_reply("The headset did not keep that setting. Check the headset and try again."));
    }
    Ok(())
}

// Passing. The last colour on HS80 and XT belongs to the red mute indicator.
pub(crate) fn frame(model: Model, wire: &Wire, frame: &[Rgb], show_mic: bool, brightness: f64, limit: &Limit) -> DeviceResult<()> {
    // Dimming a scene must never dim or hide the red mute indicator.
    let mut colors: Vec<_> = frame.iter().map(|c| c.scale(brightness)).collect();
    if matches!(model.series, Series::Xt | Series::Hs80 | Series::Hs80Max)
        && let Some(id) = model.mic()
        && let Some(mic) = colors.last_mut()
    {
        match confirmed(wire, id, limit)? {
            1 => *mic = Rgb::new(255, 0, 0),
            0 if !show_mic => *mic = Rgb::BLACK,
            0 => {}
            _ => return Err(DeviceError::bad_reply("The headset did not report whether the microphone is muted.")),
        }
    }
    let mut bytes = Vec::with_capacity(3 * colors.len());
    let file = if model.planes() {
        bytes.extend(colors.iter().map(|c| c.r));
        bytes.extend(colors.iter().map(|c| c.g));
        bytes.extend(colors.iter().map(|c| c.b));
        File::PLANES
    } else {
        for c in colors {
            bytes.extend([c.r, c.g, c.b]);
        }
        File::RGB_DATA_ONLY
    };
    wire.frame(file, &bytes, limit).map(|_| ())
}
