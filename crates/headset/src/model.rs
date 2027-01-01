// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{headsetdongle,hs55dongle,hs80maxdongle,hs80maxV2dongle,virtuosomaxdongle,voidV2dongle}/
// matching .go files, addDevices and Init (GPL-3.0-or-later). Wired ids from their USB drivers.
// Linux drivers/hid/hid-corsair-void.c, corsair_void_devices (GPL-2.0-or-later). HS70 ids from USB protocol notes.
use nocue_core::{
    device::{LedShape, LedZone},
    hid::HidInfo,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Series {
    Virtuoso,
    Se,
    Xt,
    Max,
    Hs55,
    Hs80,
    Hs80Max,
    VoidV2,
    Void,
    Surround,
    Hs70,
    Hs80Usb,
    Consumer,
}
use Series::*;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Model {
    pub usb: u16,
    pub interface: Option<u8>,
    // Zero for a cable. Older radios have no separate product id and use the receiver's.
    pub radio: u16,
    pub series: Series,
    pub name: &'static str,
}

const fn cable(usb: u16, series: Series, name: &'static str) -> Model {
    Model { usb, interface: Some(3), radio: 0, series, name }
}
const fn wireless(usb: u16, interface: u8, radio: u16, series: Series, name: &'static str) -> Model {
    Model { usb, interface: Some(interface), radio, series, name }
}
const fn receiver(usb: u16, series: Series, name: &'static str) -> Model {
    wireless(usb, 3, usb, series, name)
}

// These IDs only identify a USB product. Require a standard Consumer Control
// collection at discovery and let its own descriptor decode every input.
const fn consumer(usb: u16, name: &'static str) -> Model {
    Model { usb, interface: None, radio: 0, series: Consumer, name }
}

pub(crate) const MODELS: &[Model] = &[
    cable(0x0a41, Virtuoso, "VIRTUOSO RGB WIRELESS"),
    cable(0x0a43, Virtuoso, "VIRTUOSO RGB WIRELESS"),
    cable(0x0a3d, Se, "VIRTUOSO RGB WIRELESS SE"),
    cable(0x0a3f, Se, "VIRTUOSO RGB WIRELESS SE"),
    cable(0x0a62, Xt, "VIRTUOSO RGB WIRELESS XT"),
    cable(0x0a69, Hs80, "HS80 RGB WIRELESS"),
    wireless(0x0a42, 3, 0x0a41, Virtuoso, "VIRTUOSO RGB WIRELESS"),
    wireless(0x0a44, 3, 0x0a43, Virtuoso, "VIRTUOSO RGB WIRELESS"),
    wireless(0x0a3e, 3, 0x0a3d, Se, "VIRTUOSO RGB WIRELESS SE"),
    wireless(0x0a40, 3, 0x0a3f, Se, "VIRTUOSO RGB WIRELESS SE"),
    wireless(0x0a64, 3, 0x0a62, Xt, "VIRTUOSO RGB WIRELESS XT"),
    wireless(0x2a02, 4, 0x2a00, Max, "VIRTUOSO MAX WIRELESS"),
    wireless(0x2a03, 4, 0x2a01, Max, "VIRTUOSO MAX WIRELESS (Xbox)"),
    wireless(0x0a8f, 3, 0x0a8e, Hs55, "HS55 WIRELESS"),
    // OLH lists 0A6A but opens 0A6B. Both must also identify an HS80 at the radio address.
    wireless(0x0a6a, 3, 0x0a69, Hs80, "HS80 RGB WIRELESS"),
    wireless(0x0a6b, 3, 0x0a69, Hs80, "HS80 RGB WIRELESS"),
    wireless(0x0a73, 3, 0x0a71, Hs80, "HS80 RGB WIRELESS"),
    wireless(0x0a97, 4, 0x0a96, Hs80Max, "HS80 MAX WIRELESS"),
    wireless(0x2a0f, 4, 0x2a0e, Hs80Max, "HS80 MAX WIRELESS"),
    wireless(0x2a0c, 3, 0x2a0b, Hs80Max, "HS80 MAX WIRELESS (Xbox)"),
    wireless(0x2a1a, 3, 0x2a1b, Hs80Max, "HS80 MAX V2 WIRELESS"),
    // voidV2dongle.go assigns 2A07 to 2A05 and 2A09 to 2A08, despite the receiver names in devices.csv.
    wireless(0x2a05, 3, 0x2a07, VoidV2, "VOID WIRELESS V2 (Xbox)"),
    wireless(0x2a08, 4, 0x2a09, VoidV2, "VOID WIRELESS V2"),
    wireless(0x2a12, 3, 0x2a10, VoidV2, "VOID MAX WIRELESS V2"),
    receiver(0x0a38, Hs70, "HS70 WIRELESS"),
    receiver(0x0a4f, Hs70, "HS70 PRO WIRELESS"),
    receiver(0x0a0c, Void, "VOID WIRELESS"),
    receiver(0x0a2b, Void, "VOID WIRELESS"),
    receiver(0x1b23, Void, "VOID WIRELESS"),
    receiver(0x1b25, Void, "VOID WIRELESS"),
    receiver(0x1b27, Void, "VOID WIRELESS"),
    receiver(0x0a14, Void, "VOID PRO WIRELESS"),
    receiver(0x0a16, Void, "VOID PRO WIRELESS"),
    receiver(0x0a1a, Void, "VOID PRO WIRELESS"),
    receiver(0x0a51, Void, "VOID ELITE WIRELESS"),
    receiver(0x0a55, Void, "VOID ELITE WIRELESS"),
    receiver(0x0a75, Void, "VOID ELITE WIRELESS"),
    cable(0x0a0f, Void, "VOID USB"),
    cable(0x1b1c, Void, "VOID USB"),
    cable(0x1b29, Void, "VOID USB"),
    cable(0x1b2a, Void, "VOID USB"),
    cable(0x0a17, Void, "VOID PRO USB"),
    cable(0x0a1d, Void, "VOID PRO USB"),
    cable(0x0a52, Void, "VOID ELITE USB"),
    cable(0x0a56, Void, "VOID ELITE USB"),
    cable(0x0a30, Surround, "VOID SURROUND"),
    cable(0x0a31, Surround, "VOID SURROUND"),
    cable(0x0a18, Surround, "VOID PRO SURROUND"),
    cable(0x0a1e, Surround, "VOID PRO SURROUND"),
    cable(0x0a1f, Surround, "VOID PRO SURROUND"),
    cable(0x0a53, Surround, "VOID ELITE SURROUND"),
    cable(0x0a57, Surround, "VOID ELITE SURROUND"),
    cable(0x0a88, Hs80Usb, "HS80 RGB USB"),
    consumer(0x0a06, "HS40 USB"),
    consumer(0x0a3b, "HS60 SURROUND USB adapter"),
    consumer(0x0a4d, "HS60 PRO SURROUND USB adapter"),
    consumer(0x0a58, "HS45 SURROUND USB adapter"),
    consumer(0x0a5f, "HS60 HAPTIC"),
    consumer(0x0a61, "HS70 BLUETOOTH"),
    consumer(0x0a86, "HS55 SURROUND USB adapter"),
    consumer(0x0a87, "HS65 SURROUND USB adapter"),
    consumer(0x0a92, "HS65 WIRELESS"),
    // USB IDs only (https://www.driverscloud.com/en/drivers/manufacturercat/557-23-1/corsair).
    // The audio interface alone cannot establish that a media control is present.
    consumer(0x1b1b, "Gaming H2100"),
    consumer(0x1b1d, "Gaming H1500"),
    // Sapd/HeadsetControl issue 594, recorded HID descriptor and volume reports.
    // Only the receiver's Consumer Control collection. Never open either vendor channel.
    Model { interface: Some(0), ..consumer(0x2a13, "HS35 v3 WIRELESS receiver") },
];

impl Model {
    pub fn wireless(self) -> bool {
        self.radio != 0
    }
    pub fn bragi(self) -> bool {
        !matches!(self.series, Void | Surround | Hs70 | Hs80Usb | Consumer)
    }
    pub fn page(self) -> u16 {
        match self.series {
            Consumer => 0x0c,
            _ if self.bragi() => 0xff42,
            _ => 0xffc5,
        }
    }
    pub fn matches(self, info: &HidInfo) -> bool {
        self.usb == info.product_id
            && info.usage_page == self.page()
            && info.usage == 1
            && (self.interface.is_none() || self.interface == info.interface)
            && (self.series != Consumer
                || (info.output_len == 0
                    && info.feature_len == 0
                    && (2..=64).contains(&info.input_len)
                    && (self.usb != 0x2a13 || info.input_len == 3)))
    }
    pub fn mic(self) -> Option<u16> {
        match self.series {
            Xt => Some(0x8e),
            Hs55 | Hs80 | Hs80Max | VoidV2 | Max => Some(0xa6),
            _ => None,
        }
    }
    pub fn sidetone(self) -> bool {
        matches!(self.series, Xt | Hs55 | Hs80Max | VoidV2 | Max)
    }
    pub fn planes(self) -> bool {
        matches!(self.series, Virtuoso | Se | Xt | Hs80)
    }
    pub fn lights(self) -> bool {
        !matches!(self.series, Hs55 | Hs70 | Surround | Hs80Usb | Consumer)
    }
    // saveDeviceProfile in each OLH driver. Planar models number the indicator before the microphone.
    pub fn zones(self) -> Vec<LedZone> {
        let names: &[(&str, &str)] = match self.series {
            Virtuoso | Se | Xt | Hs80 => &[("logo", "Logo"), ("indicator", "Indicator"), ("microphone", "Microphone")],
            Hs80Max => &[("logo", "Logo"), ("microphone", "Microphone")],
            Max => &[
                ("left1", "Left earcup 1"),
                ("left2", "Left earcup 2"),
                ("left3", "Left earcup 3"),
                ("right1", "Right earcup 1"),
                ("right2", "Right earcup 2"),
                ("right3", "Right earcup 3"),
            ],
            VoidV2 => &[("top", "Top lights"), ("bottom", "Bottom lights")],
            Void => &[("earcups", "Earcups (on or off)")],
            _ => &[],
        };
        names
            .iter()
            .enumerate()
            .map(|(offset, &(id, name))| LedZone {
                id: id.into(),
                name: name.into(),
                offset,
                count: 1,
                shape: LedShape::Dot,
                places: vec![],
            })
            .collect()
    }
}
