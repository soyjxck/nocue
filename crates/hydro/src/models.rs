// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl driver/hydro_platinum.py (_MATCHES), Jonas Malaco and contributors, GPL-3.0-or-later.
// OpenLinkHub src/devices/{elite/elite,cone/cone}.go (supportedDevices, deviceList, getDeviceData),
// Nikola Jurkovic, GPL-3.0-or-later.
use nocue_core::{
    device::{ChannelKind, CoolingChannel, DeviceError, DeviceResult, LedShape, LedZone},
    hid::HidInfo,
};

pub(super) struct Product {
    pub pid: u16,
    pub name: &'static str,
    pub fans: u8,
    fan_leds: usize,
}

const fn model(pid: u16, name: &'static str, fans: u8, fan_leds: usize) -> Product {
    Product { pid, name, fans, fan_leds }
}

const MODELS: &[Product] = &[
    model(0x0c17, "H115i RGB PLATINUM", 2, 4),
    model(0x0c18, "H100i RGB PLATINUM", 2, 4),
    model(0x0c19, "H100i RGB PLATINUM SE", 2, 16),
    model(0x0c20, "H100i RGB PRO XT", 2, 0),
    model(0x0c21, "H115i RGB PRO XT", 2, 0),
    model(0x0c22, "H150i RGB PRO XT", 3, 0),
    // The two H60i ids have different sources. liquidctl addresses two outputs
    // on 0C29. Only OpenLinkHub lists 0C30 and it specifies just one fan there.
    model(0x0c29, "H60i RGB PRO XT", 2, 0),
    model(0x0c30, "H60i RGB PRO XT", 1, 0),
    model(0x0c35, "H100i ELITE RGB", 2, 0),
    model(0x0c36, "H115i ELITE RGB", 2, 0),
    model(0x0c37, "H150i ELITE RGB", 3, 0),
    model(0x0c40, "H100i ELITE RGB White", 2, 0),
    model(0x0c41, "H150i ELITE RGB White", 3, 0),
    // Discovery only. See supported() below.
    model(0x0c2d, "H100i RGB PRO XT", 2, 0),
    model(0x0c14, "CORSAIR ONE", 1, 0),
];

/// Also those that are left alone for a reason.
pub(super) fn products() -> Vec<u16> {
    MODELS.iter().map(|m| m.pid).collect()
}

pub(super) fn product(info: &HidInfo) -> Option<&'static Product> {
    if info.vendor_id != 0x1b1c || !matches!(info.interface, None | Some(0)) {
        return None;
    }
    MODELS.iter().find(|m| m.pid == info.product_id)
}

pub(super) fn supported(info: &HidInfo) -> DeviceResult<&'static Product> {
    let p = product(info).ok_or_else(|| DeviceError::not_allowed("Unknown Hydro cooler."))?;
    match p.pid {
        // liquidctl issue 442: 840 RPM on Balanced, 0 RPM on Extreme, another
        // owner reports actual pump failure. Omitted from liquidctl's supported ids.
        0x0c2d => Err(DeviceError::not_allowed(
            "This model's pump has been reported to stop when a program controls it, so noCUE leaves it alone.",
        )),
        // cone.go reads a GPU pump where the others have fan 2. A rule that
        // follows CPU coolant alone cannot be trusted to cool the graphics card.
        0x0c14 => Err(DeviceError::not_allowed(
            "noCUE cannot safely control the shared cooling of the CPU and graphics card in this CORSAIR ONE.",
        )),
        _ if info.input_len != 65 || info.output_len != 65 => {
            Err(DeviceError::bad_reply("Unexpected Hydro report sizes. Check the USB connection."))
        }
        _ => Ok(p),
    }
}

impl Product {
    pub fn channels(&self) -> Vec<CoolingChannel> {
        (0..=self.fans)
            .map(|index| {
                let (kind, name) = if index == 0 { (ChannelKind::Pump, "Pump".into()) } else { (ChannelKind::Fan, format!("Fan {index}")) };
                CoolingChannel { index, key: index.to_string(), kind, name, tells_duty: true }
            })
            .collect()
    }

    pub fn zones(&self) -> Vec<LedZone> {
        let mut zones =
            vec![LedZone { id: "pump".into(), name: "Pump".into(), shape: LedShape::Ring, offset: 0, count: 16, places: vec![] }];
        if self.fan_leds != 0 {
            for index in 1..=self.fans {
                zones.push(LedZone {
                    id: format!("fan{index}"),
                    name: format!("Fan {index}"),
                    shape: LedShape::Ring,
                    offset: 16 + usize::from(index - 1) * self.fan_leds,
                    count: self.fan_leds,
                    places: vec![],
                });
            }
        }
        zones
    }
}
