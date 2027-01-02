// SPDX-License-Identifier: GPL-3.0-or-later
use std::{collections::BTreeSet, sync::Arc};

use nocue_core::{
    device::{Family, LightingDevice, MeterDevice, ScreenDevice},
    hid::{HidInfo, HidSystem},
    key::KeyDevice,
};
use nocue_fakes::{Format, World};
use nocue_headset::HeadsetFamily;
use nocue_lcd::LcdFamily;
use nocue_legacy::LegacyFamily;
use nocue_nodes::LightingNodes;
use nocue_peripheral::PeripheralFamily;

const CONSUMER_HEADSETS: [u16; 12] = [0x0a06, 0x0a3b, 0x0a4d, 0x0a58, 0x0a5f, 0x0a61, 0x0a86, 0x0a87, 0x0a92, 0x1b1b, 0x1b1d, 0x2a13];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Core,
    Link,
    Hydro,
    Asetek,
    Pro,
    Node,
    Lcd,
    Headset,
    Legacy,
    Psu,
    Peripheral,
    Scuf,
}

#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub kind: Kind,
    pub pid: u16,
    pub receiver: bool,
    pub gated: bool,
}

// Discover the same catalogues as the host. Some known products are deliberately
// absent from products(). Present those as well to exercise the refusal path.
pub fn catalogue() -> Vec<Model> {
    use Kind::*;
    let hid: Arc<dyn HidSystem> = Arc::new(World::new());
    let heads = HeadsetFamily::new(hid.clone());
    let radios = heads.receivers().products();
    let meters = Family::<dyn MeterDevice>::products(&heads);
    for pid in CONSUMER_HEADSETS {
        assert!(meters.contains(&pid) && !radios.contains(&pid), "missing passive headset {pid:04x}");
    }
    let legacy = LegacyFamily::new(hid.clone());
    let peripheral = PeripheralFamily::new(hid.clone());
    let mut result = Vec::new();
    for (kind, ids, gated) in [
        (Core, nocue_cooler::commander_cores(hid.clone()).products(), &[][..]),
        (Link, nocue_link::link_hubs(hid.clone()).products(), &[]),
        (Hydro, nocue_hydro::hydros(hid.clone()).products(), &[0x0c2d, 0x0c14]),
        (Asetek, nocue_hydro::AsetekCoolers::new(Arc::new(super::transport::asetek::Usb::default())).products(), &[]),
        (Scuf, nocue_peripheral::SCUF_PRODUCTS.to_vec(), &[]),
        (Pro, nocue_nodes::commander_pros(hid.clone()).products(), &[]),
        (Node, LightingNodes::new(hid.clone()).products(), &[]),
        (Lcd, Family::<dyn ScreenDevice>::products(&LcdFamily::new(hid.clone())), &[]),
        (Headset, [Family::<dyn LightingDevice>::products(&heads), meters, radios.clone()].concat(), &[]),
        (
            Legacy,
            [
                Family::<dyn LightingDevice>::products(&legacy),
                Family::<dyn KeyDevice>::products(&legacy),
                Family::<dyn MeterDevice>::products(&legacy),
            ]
            .concat(),
            &[0x1b3c, 0x1b12, 0x1b2f, 0x1b32],
        ),
        (Psu, nocue_psu::PsuFamily::new(hid.clone()).products(), &[]),
        (
            Peripheral,
            [
                Family::<dyn MeterDevice>::products(&peripheral),
                Family::<dyn LightingDevice>::products(&peripheral),
                Family::<dyn KeyDevice>::products(&peripheral),
            ]
            .concat(),
            &[],
        ),
    ] {
        assert!(!ids.is_empty(), "empty product list for {kind:?}");
        for pid in ids.iter().chain(gated).copied().collect::<BTreeSet<_>>() {
            result.push(Model {
                kind,
                pid,
                receiver: kind == Headset && radios.contains(&pid),
                gated: (kind == Hydro && gated.contains(&pid)) || (kind == Legacy && !ids.contains(&pid)),
            });
        }
    }
    result
}

impl Model {
    // The HS35 v3 has report 06 on interface 0. Other IDs use an arbitrary
    // report number so a driver that guesses the HS35 layout fails this test.
    pub fn consumer_report(self) -> Option<u8> {
        (self.kind == Kind::Headset && CONSUMER_HEADSETS.contains(&self.pid)).then_some(if self.pid == 0x2a13 { 6 } else { 0x39 })
    }

    /// These six use an ordinary input report. The DARK CORE SE uses features.
    pub fn legacy_battery_report(self) -> bool {
        self.kind == Kind::Legacy && matches!(self.pid, 0x1b35 | 0x1b64 | 0x1b45 | 0x1b50 | 0x1b8c | 0x1b8f)
    }

    pub fn dark_core_se(self) -> bool {
        self.kind == Kind::Legacy && matches!(self.pid, 0x1b4b | 0x1b51)
    }

    pub fn sabre_v2(self) -> bool {
        self.kind == Kind::Peripheral && matches!(self.pid, 0x2b28 | 0x2b29 | 0x2b25 | 0x2b2a | 0x2b34 | 0x2b35)
    }

    pub fn dongle(self) -> bool {
        self.kind == Kind::Peripheral
            && matches!(self.pid, 0x1b62 | 0x1b65 | 0x1b66 | 0x1b7f | 0x1b81 | 0x1ba6 | 0x1bdc | 0x2b00 | 0x2b1b | 0x2b42 | 0x2b07 | 0x1b94)
    }

    pub fn headset_peer(self) -> Option<u16> {
        Some(match self.pid {
            0x0a42 => 0x0a41,
            0x0a44 => 0x0a43,
            0x0a3e => 0x0a3d,
            0x0a40 => 0x0a3f,
            0x0a64 => 0x0a62,
            0x2a02 => 0x2a00,
            0x2a03 => 0x2a01,
            0x0a8f => 0x0a8e,
            0x0a6a | 0x0a6b => 0x0a69,
            0x0a73 => 0x0a71,
            0x0a97 => 0x0a96,
            0x2a0f => 0x2a0e,
            0x2a0c => 0x2a0b,
            0x2a1a => 0x2a1b,
            0x2a05 => 0x2a07,
            0x2a08 => 0x2a09,
            0x2a12 => 0x2a10,
            _ => return None,
        })
    }

    pub fn format(self) -> Option<Format> {
        use Kind::*;
        match self.kind {
            Core => Some(Format::V1),
            Link => Some(Format::Link),
            Headset if self.headset_peer().is_some() || matches!(self.pid, 0x0a41 | 0x0a43 | 0x0a3d | 0x0a3f | 0x0a62 | 0x0a69) => {
                Some(Format::ReportId)
            }
            Peripheral if matches!(self.pid, 0x2b1c | 0x2b43 | 0x2b31 | 0x2b0c..=0x2b0f | 0x2b21 | 0x2b1b | 0x2b42) => {
                Some(Format::Session)
            }
            Peripheral if self.sabre_v2() => None,
            Peripheral => Some(Format::V1),
            _ => None,
        }
    }

    pub fn legacy_class(self) -> u8 {
        match self.pid {
            0x1b3b | 0x0a34 => 0xc2,
            0x1b34 | 0x1b74 | 0x1b3c | 0x1b75 | 0x1b5d | 0x1b12 | 0x1b2e | 0x1b5a | 0x1b5c | 0x1b2f | 0x1b32 | 0x1b1e | 0x1b3e | 0x1b8b
            | 0x1b4b | 0x1b51 | 0x1b22 | 0x1b14 | 0x1b19 => 0xc1,
            _ => 0xc0,
        }
    }

    pub fn collections(self, serial: Option<String>, seed: u64) -> Vec<HidInfo> {
        use Kind::*;
        let pid = self.pid;
        let mut info = nocue_fakes::info(pid, "", 65);
        info.serial = serial;
        let interface = if matches!(pid, 0x2a02 | 0x2a03 | 0x0a97 | 0x2a0f | 0x2a08) { 4 } else { 3 };
        (info.interface, info.usage_page, info.input_len, info.output_len) = match self.kind {
            Core => {
                let len = match pid {
                    0x0c1c => 97,
                    0x0c2a => 385,
                    _ => 65,
                };
                (Some(0), 0xff42, len, len)
            }
            Link => (Some(0), 0xff42, 513, 513),
            Hydro => (Some(0), 0xff00, 65, 65),
            Asetek => return vec![], // Bulk USB only. No HID interface.
            Scuf => {
                info.vendor_id = nocue_peripheral::SCUF_VENDOR;
                (Some(4), 0xff42, 64, 64)
            }
            Pro | Node => (Some(0), 0xffc0, 17, 65),
            Lcd => {
                info.feature_len = 32;
                (None, 0x0c, 512, 1024)
            }
            Psu => (None, 0xff00, 65, 65),
            Legacy if self.dark_core_se() => {
                info.feature_len = 65;
                (Some(1), 0xffc2, 65, 65)
            }
            Legacy => (Some(u8::from(self.legacy_class() != 0xc2)), 0xffc2, 65, 65),
            Headset if self.consumer_report().is_some() => (Some(if pid == 0x2a13 { 0 } else { interface }), 0x0c, 3, 0),
            Headset if self.format().is_some() => (Some(interface), 0xff42, 64, 64),
            Headset => (Some(interface), 0xffc5, 5, 20),
            Peripheral if self.sabre_v2() => {
                info.usage = 2;
                (Some(1), 0xff02, 17, 17)
            }
            Peripheral => {
                let len = [65, 129, 257, 513, 1025][seed as usize % 5];
                (Some(1), 0xff42, len, len)
            }
        };
        let mut result = vec![info.clone()];
        if self.kind == Peripheral || (self.kind == Legacy && self.legacy_class() != 0xc2) {
            info.output_len = 0;
            if self.kind == Legacy {
                info.interface = Some(0);
                info.usage_page = 0xff00 | u16::from(self.legacy_class());
                info.usage = 2;
                info.input_len = if self.legacy_class() == 0xc1 { 10 } else { 21 };
            } else {
                info.interface = Some(2);
                info.usage = 2;
            }
            result.push(info);
        }
        for collection in &mut result {
            let mi = collection.interface.map_or_else(String::new, |n| format!("&mi_{n:02x}"));
            collection.path = format!(
                r"\\?\hid#vid_{:04x}&pid_{pid:04x}{mi}#7&badcafe&{seed:016x}&0000#{{4d1e55b2-f16f-11cf-88cb-001111000030}}",
                collection.vendor_id
            );
        }
        result
    }
}
