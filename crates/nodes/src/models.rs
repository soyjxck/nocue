// SPDX-License-Identifier: GPL-3.0-or-later
// Products and channels from OpenRGB Controllers/CorsairLightingNodeController/CorsairLightingNodeControllerDetect.cpp
// (Adam Honse, GPL-2.0-or-later) and liquidctl driver/commander_pro.py (Marshall Asch and contributors, GPL-3.0-or-later).
// Interface and usage page from OpenLinkHub src/devices/devices.go, GPL-3.0-or-later.
use std::sync::Arc;

use nocue_core::{
    device::{DeviceError, DeviceIdentity, DeviceResult, Family, Found, LightingDevice},
    hid::{HidInfo, HidSystem},
    limit::Limit,
    option::Options,
};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};

use crate::{
    layout::Layout,
    lights::Node,
    protocol::{self, Wire},
};

const CORSAIR: u16 = 0x1b1c;

pub(super) struct Product {
    pub pid: u16,
    pub name: &'static str,
    pub ports: u8,
    pub fans: bool,
}

const PRODUCTS: &[Product] = &[
    Product { pid: 0x0c0b, name: "Lighting Node PRO", ports: 2, fans: false },
    Product { pid: 0x0c1a, name: "Lighting Node CORE", ports: 1, fans: false },
    Product { pid: 0x1d04, name: "SPEC-OMEGA RGB", ports: 2, fans: false },
    Product { pid: 0x0c1e, name: "LS100 Smart Lighting Controller", ports: 1, fans: false },
    Product { pid: 0x0c23, name: "LT100", ports: 2, fans: false },
    Product { pid: 0x0c10, name: "Commander PRO", ports: 2, fans: true },
    Product { pid: 0x1d00, name: "OBSIDIAN 1000D", ports: 2, fans: true },
];

pub(super) fn product(info: &HidInfo) -> Option<&'static Product> {
    if info.vendor_id != CORSAIR || !matches!(info.interface, None | Some(0)) {
        return None;
    }
    if info.product_id == 0x0c0b && info.usage_page != 0xffc0 && info.input_len != 0 {
        return None;
    }
    PRODUCTS.iter().find(|p| p.pid == info.product_id)
}

pub(super) fn products(has_fans: bool) -> Vec<u16> {
    PRODUCTS.iter().filter(|p| p.fans == has_fans).map(|p| p.pid).collect()
}

/// For serial-less lighting controllers the port is significant. Two of the same model
/// may drive quite different fans. Never expose the path itself in a setting or a message.
fn key(info: &HidInfo) -> String {
    if let Some(serial) =
        info.serial.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.contains(['/', '\\']) && !s.chars().any(char::is_control))
    {
        return serial.to_owned();
    }
    // Stable FNV-1a over the case-insensitive Windows path.
    let hash = info.path.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(0x100000001b3));
    format!("{:04X}-{hash:016X}", info.product_id)
}

/// Standalone controllers. Commander PRO is registered only through custody.
pub struct LightingNodes {
    hid: Arc<dyn HidSystem>,
    mutex: Arc<SharedMutex>,
}

impl LightingNodes {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self::with_mutex(hid, CORSAIR_MUTEX)
    }

    pub(super) fn with_mutex(hid: Arc<dyn HidSystem>, name: &str) -> Self {
        Self { hid, mutex: Arc::new(SharedMutex::new(name)) }
    }

    fn nodes(&self) -> DeviceResult<Vec<(Found, HidInfo, &'static Product)>> {
        let mut nodes = Vec::new();
        for info in self.hid.enumerate(CORSAIR)? {
            let Some(model) = product(&info).filter(|p| !p.fans) else { continue };
            let found = Found { id: format!("lighting-node:{}", key(&info)), name: model.name.into(), parent: None, is_tested: false };
            nodes.push((found, info, model));
        }
        nodes.sort_by(|(a, x, _), (b, y, _)| {
            a.id.cmp(&b.id).then_with(|| protocol::usable(y).cmp(&protocol::usable(x))).then(x.path.cmp(&y.path))
        });
        nodes.dedup_by(|a, b| a.0.id == b.0.id);
        Ok(nodes)
    }
}

impl Family<dyn LightingDevice> for LightingNodes {
    fn name(&self) -> &str {
        "Lighting Node"
    }

    fn products(&self) -> Vec<u16> {
        products(false)
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self.nodes()?.into_iter().map(|(f, _, _)| f).collect())
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        limit.check()?;
        let nodes = self.nodes()?;
        limit.check()?;
        let Some((found, info, model)) = nodes.into_iter().find(|(f, _, _)| f.id == id) else { return Ok(None) };
        if !protocol::usable(&info) {
            return Err(DeviceError::bad_reply("Cannot access the lighting controller. Close other lighting programs and try again."));
        }
        let layout = Layout::new(model, options);
        let identity = DeviceIdentity { id: found.id, name: found.name, firmware: None, is_tested: false };
        limit.check()?;
        let wire = Wire::new(self.hid.open(&info)?, self.mutex.clone())?;
        let node = Node::new(wire, identity, layout, None);
        limit.check()?;
        Ok(Some(Arc::new(node)))
    }
}
