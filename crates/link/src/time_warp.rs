// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go setTimeWarp, setDeviceColor, saveDeviceProfile,
// database/external/lsh.json and static/js/overview.js (GPL-3.0-or-later).
// kodiakdirus/OpenLinkHub docs/icue-protocol-findings.md, LINK Time Warp (GPL-3.0-or-later).
use crate::chain::{Chain, Item};
use nocue_bragi::{File, Wire};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult},
    limit::Limit,
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};
use std::{borrow::Cow, ops::Range, time::Duration};

struct Fan {
    channel: u8,
    pixels: Range<usize>,
    settings: [DeviceOption; 4],
}

impl Fan {
    fn new(item: &Item, pixels: Range<usize>, saved: &Options) -> Self {
        let option = |suffix: &str, name: &str, kind: OptionKind, usual: OptionValue| {
            let id = format!("{}.timewarp{suffix}", item.key);
            let value = saved.get(&id).filter(|v| kind.fits(v)).unwrap_or(&usual).clone();
            DeviceOption {
                id,
                name: name.into(),
                group: format!("{} on channel {}", item.name, item.index),
                kind,
                value,
                usual,
                is_kept: false,
                reopens: false,
            }
        };
        let directions = [("static", "Static"), ("clockwise", "Clockwise"), ("counterclockwise", "Counterclockwise")];
        let settings = [
            option("", "Time Warp (flashing lights)", OptionKind::Switch, OptionValue::Switch(false)),
            option(".color", "Time Warp colour", OptionKind::Color, OptionValue::Color(Rgb::new(0, 255, 255))),
            option(
                ".direction",
                "Apparent direction",
                OptionKind::Choice(directions.map(|(id, name)| Choice { id: id.into(), name: name.into() }).into()),
                OptionValue::Choice("static".into()),
            ),
            option(".speed", "Effect speed", OptionKind::Number { min: 0, max: 2, step: 1, unit: String::new() }, OptionValue::Number(1)),
        ];
        Self { channel: item.index, pixels, settings }
    }

    fn effect(&self) -> Option<(Rgb, u8, u8)> {
        let [enabled, color, direction, speed] = &self.settings;
        let (OptionValue::Switch(true), OptionValue::Color(color), OptionValue::Choice(direction), OptionValue::Number(speed)) =
            (&enabled.value, &color.value, &direction.value, &speed.value)
        else {
            return None;
        };
        let direction = match direction.as_str() {
            "static" => 1,
            "clockwise" => 2,
            "counterclockwise" => 3,
            _ => return None,
        };
        Some((*color, direction, u8::try_from(*speed).ok()?))
    }
}

#[derive(Default)]
pub(super) struct TimeWarp {
    fans: Vec<Fan>,
}

impl TimeWarp {
    pub fn add(&mut self, item: &Item, pixels: Range<usize>, saved: &Options) {
        // Only the native QX has the capability. A matching LED count or adapter preset is insufficient.
        if (item.model.kind, item.variant) == (1, 0) {
            self.fans.push(Fan::new(item, pixels, saved));
        }
    }

    pub fn options(&self) -> impl Iterator<Item = DeviceOption> + '_ {
        self.fans.iter().flat_map(|fan| fan.settings.iter().cloned())
    }

    pub fn change(&mut self, id: &str, value: &OptionValue) -> DeviceResult<()> {
        let option = self
            .fans
            .iter_mut()
            .flat_map(|fan| &mut fan.settings)
            .find(|o| o.id == id && o.kind.fits(value))
            .ok_or_else(|| DeviceError::not_allowed("Choose a valid Time Warp setting for this QX fan."))?;
        option.value.clone_from(value);
        Ok(())
    }

    /// A frame and its direction table must describe the same set of fans, even during a settings change.
    pub fn paint<'a>(&self, frame: &'a [Rgb]) -> Cow<'a, [Rgb]> {
        let mut frame = Cow::Borrowed(frame);
        for fan in &self.fans {
            let Some((color, ..)) = fan.effect() else { continue };
            let Some(pixels) = frame.to_mut().get_mut(fan.pixels.clone()) else { continue };
            // The host supplies already dimmed pixels, including black when lighting is off.
            // Never make a fan brighter than the incoming frame. The port power cap still applies.
            let level = pixels.iter().map(|p| p.r.max(p.g).max(p.b)).max().unwrap_or(0);
            pixels.fill(color.scale(f64::from(level) / 255.0));
        }
        frame
    }

    pub fn pending(&self, applied: &Applied) -> Option<Vec<u8>> {
        if matches!(applied, Applied::Off) && self.fans.iter().all(|f| f.effect().is_none()) {
            return None;
        }
        // Inventory order is ascending, including any gaps. Include disabled QX fans in the same table.
        let mut data = vec![u8::try_from(self.fans.len()).ok()?];
        for fan in &self.fans {
            let (_, direction, speed) = fan.effect().unwrap_or_default();
            data.extend([fan.channel, direction, speed, 0]);
        }
        if matches!(applied, Applied::Sent(last) if *last == data) { None } else { Some(data) }
    }
}

/// Live file 37 belongs to the current software session. The hub owns its separate onboard file 6d64.
#[derive(Default)]
pub(super) enum Applied {
    #[default]
    Off,
    Sent(Vec<u8>),
    Uncertain,
}

impl Applied {
    pub fn interrupt(&mut self) {
        // If the user switches the effect off during a handback, explicitly clear the
        // previous live table on resume. Never reset LEDs as part of the handback itself.
        if matches!(self, Self::Sent(_)) {
            *self = Self::Uncertain;
        }
    }

    pub fn send(&mut self, data: Vec<u8>, chain: &Chain, wire: &Wire, limit: &Limit) -> DeviceResult<()> {
        // Bound the occasional table change independently of the rest of the lighting frame.
        let limit = limit.at_most(Duration::from_millis(80));
        let mut call = wire.call(&limit);
        chain.verify(&call.discover(File::DEVICES)?)?;
        // A missing close/reset reply can mean the fan has already changed. The next frame
        // must send a complete table, even if the user has since turned every fan off.
        *self = Self::Uncertain;
        call.link_time_warp(&data)?;
        let enabled = data.iter().skip(2).step_by(4).any(|&direction| direction != 0);
        *self = if enabled { Self::Sent(data) } else { Self::Off };
        Ok(())
    }
}
