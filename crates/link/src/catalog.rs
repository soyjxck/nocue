// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go getSupportedDevice, getDevices, getDeviceData,
// and database/external/lsh.json (GPL-3.0-or-later).
// OpenRGB Controllers/CorsairICueLinkController/CorsairICueLinkProtocol.h (GPL-2.0-or-later).
use nocue_core::device::{ChannelKind, DeviceError, DeviceResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Fan,
    ThermometerFan,
    Aio,
    Reservoir,
    Probe,
    Lights,
    Adapter,
    Duo,
    Supply,
    Cover,
    ReservoirCover,
    Module,
}
use Role::*;

#[derive(Clone, Copy)]
pub(super) struct Model {
    pub kind: u8,
    pub variants: &'static [u8],
    pub name: &'static str,
    pub leds: u16,
    pub role: Role,
}

impl Model {
    pub fn lookup(kind: u8, variant: u8) -> DeviceResult<Self> {
        MODELS.iter().find(|m| m.kind == kind && m.variants.contains(&variant)).copied().ok_or_else(|| {
            DeviceError::bad_reply(format!("Unrecognised LINK device type {kind}, model {variant}. Leave this hub on onboard cooling."))
        })
    }
    pub fn channel(self) -> Option<ChannelKind> {
        match self.role {
            Fan | ThermometerFan => Some(ChannelKind::Fan),
            // DUO ports may drive a custom loop. Only the owner can opt in to fan speeds.
            Aio | Reservoir | Duo => Some(ChannelKind::Pump),
            // The reference marks both a screen and PSU fans as speed devices. No motor of
            // the screen is documented. The power supply alone decides its own fan speed.
            _ => None,
        }
    }
    pub fn coolant(self) -> bool {
        matches!(self.role, Aio | Reservoir)
    }
}

const fn model(kind: u8, variants: &'static [u8], name: &'static str, leds: u16, role: Role) -> Model {
    Model { kind, variants, name, leds, role }
}

pub(super) const MODELS: &[Model] = &[
    model(1, &[0], "QX RGB", 34, ThermometerFan),
    model(2, &[0], "LX RGB", 18, Fan),
    model(3, &[0], "RX RGB MAX", 8, Fan),
    model(4, &[0], "RX MAX", 0, Fan),
    // OpenRGB identifies these cases, but OpenLinkHub treats all three as configurable
    // adapters. The model is a hint only. Never infer or write a port layout from it.
    model(5, &[0], "LINK Adapter", 0, Adapter),
    model(5, &[1], "LINK Adapter (9000D)", 0, Adapter),
    model(5, &[2], "LINK Adapter (5000T)", 0, Adapter),
    // These are cover markers in getDevices, not additional motors or colour channels.
    model(6, &[0], "Pump LCD", 0, Cover),
    model(7, &[0, 4], "H100i", 20, Aio),
    model(7, &[1], "H115i", 20, Aio),
    model(7, &[2, 5], "H150i", 20, Aio),
    model(7, &[3], "H170i", 20, Aio),
    model(9, &[0, 1], "XC7 ELITE", 24, Probe),
    model(10, &[0], "XG3 HYBRID", 22, Fan),
    model(11, &[0], "HX1000i", 0, Supply),
    model(11, &[1], "HX1200i", 0, Supply),
    model(11, &[2], "HX1500i", 0, Supply),
    model(12, &[0], "XD5 ELITE", 22, Reservoir),
    model(13, &[0], "XG7 RGB", 16, Lights),
    model(14, &[0], "XD5 ELITE LCD", 0, ReservoirCover),
    model(15, &[0], "RX RGB", 8, Fan),
    model(16, &[0], "VRM cooler module", 0, Fan),
    model(17, &[0, 4], "TITAN 240", 20, Aio),
    model(17, &[1], "TITAN 280", 20, Aio),
    model(17, &[2, 5], "TITAN 360", 20, Aio),
    model(17, &[3], "TITAN 420", 20, Aio),
    model(19, &[0], "RX", 0, Fan),
    // Type 20 (ORIGIN OA) occurs only in a lighting inventory. No evidence of a motor command.
    // Reject that chain as unknown and leave the hub on its own curves.
    model(25, &[0], "XD6 ELITE", 22, Reservoir),
    model(26, &[0], "LINK fan", 8, Fan),
    model(26, &[1], "LINK AIO pump", 20, Aio),
    model(26, &[8], "LCD screen module", 32, Module),
    // getDevices assigns one entry per port, one channel per entry.
    model(27, &[0], "COMMANDER DUO", 0, Duo),
];
