// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB, Controllers/CorsairDRAMController/CorsairDRAMDevices.{cpp,h} (GPL-2.0-or-later).
// OpenLinkHub, database/external/memory.json (GPL-3.0-or-later), Vengeance RT.
use crate::inventory::{
    Generation::{self, Ddr4, Ddr5},
    Inventory,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    Six,
    Ten,
    TwelveReversed,
}

impl Layout {
    pub(crate) fn count(self) -> usize {
        match self {
            Self::Six => 6,
            Self::Ten => 10,
            Self::TwelveReversed => 12,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    pub(crate) name: &'static str,
    pub(crate) generation: Generation,
    pub(crate) pids: &'static [u16],
    pub(crate) layout: Layout,
}

use Layout::{Six, Ten, TwelveReversed};

const fn model(generation: Generation, name: &'static str, pids: &'static [u16], layout: Layout) -> Model {
    Model { generation, name, pids, layout }
}

pub(crate) const MODELS: &[Model] = &[
    model(Ddr4, "Vengeance RGB Pro DDR4", &[0x0100, 0x0101], Ten),
    model(Ddr4, "Dominator Platinum RGB DDR4", &[0x0200, 0x0201], TwelveReversed),
    model(Ddr4, "Vengeance RGB Pro SL DDR4", &[0x0300, 0x0301], Ten),
    model(Ddr4, "Vengeance RGB RS DDR4", &[0x0400, 0x0401], Six),
    model(Ddr5, "Dominator Platinum RGB DDR5", &[0x0600, 0x0601], TwelveReversed),
    model(Ddr5, "Vengeance RGB DDR5", &[0x0700, 0x0701, 0x0900, 0x0901, 0x0910, 0x0911], Ten),
    // OpenLinkHub lists eleven. OpenRGB gives twelve on the wire for each of these exact PIDs.
    model(Ddr5, "Dominator Titanium RGB DDR5", &[0x0800, 0x0801, 0x0810, 0x0811], TwelveReversed),
    model(Ddr5, "Vengeance Shugo RGB DDR5", &[0x0A00, 0x0A01, 0x0A10, 0x0A11], Ten),
    model(Ddr5, "Vengeance RGB RS DDR5", &[0x0B00, 0x0B01], Six),
];

const RT: Model = model(Ddr4, "Vengeance RGB RT DDR4", &[], Ten);

impl Model {
    pub(crate) fn identify(info: &[u8; 32], generation: Generation, inventory: Inventory) -> Option<Self> {
        if u16::from_le_bytes([info[0], info[1]]) != 0x1B1C || info[28] < 4 || info[28] == 0xFF {
            return None;
        }
        let pid = u16::from_le_bytes([info[2], info[3]]);
        if matches!(pid, 0 | 0xFFFF) || inventory.generation.is_some_and(|kind| kind != generation) {
            return None;
        }
        let known = MODELS.iter().find(|model| model.pids.contains(&pid));
        if inventory.rt_only && inventory.generation == Some(Ddr4) && generation == Ddr4 {
            // No documented PID for RT. Require a homogeneous RT kit AND a CRC-verified
            // Corsair direct-mode controller. Do not override conflicting controller data.
            return known.is_none_or(|model| model.generation == Ddr4 && model.layout == Ten).then_some(RT);
        }
        known.filter(|model| model.generation == generation).copied()
    }
}
