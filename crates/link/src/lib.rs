// SPDX-License-Identifier: GPL-3.0-or-later
//! iCUE LINK SYSTEM HUB. A silent host appears to time out to hardware curves, but traffic
//! from another reader can keep software mode alive. Always request and verify onboard mode.
//! A separate handle can use the mode property without disturbing open files.
#![forbid(unsafe_code)]

mod catalog;
mod chain;
mod device;
mod lighting;
mod readings;
mod supply;
mod time_warp;

use crate::{
    chain::Chain,
    device::Hub,
    lighting::{Lighting, Refused},
};
use nocue_bragi::{File, Wire, Wrapping};
use nocue_core::{
    device::{CoolingDevice, DeviceError, DeviceIdentity, DeviceMode, DeviceResult},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};
use nocue_custody::{Coolers, Model, Safety, Seat, Situation, Voice};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};
use std::{sync::Arc, thread, time::Duration};

const NAME: &str = "iCUE LINK SYSTEM HUB";
const ADDRESS: Wrapping = Wrapping::Link(0);

pub struct LinkHub {
    mutex: Arc<SharedMutex>,
    settle: Duration,
    refused: Refused,
}
pub type LinkHubs = Coolers<LinkHub>;

pub fn link_hubs(hid: Arc<dyn HidSystem>) -> LinkHubs {
    Coolers::new(
        LinkHub { mutex: Arc::new(SharedMutex::new(CORSAIR_MUTEX)), settle: Duration::from_millis(500), refused: Refused::default() },
        hid,
    )
}

impl LinkHub {
    fn wire(&self, voice: Voice) -> DeviceResult<Wire> {
        if voice.info().input_len != 513 || voice.info().output_len != 513 {
            return Err(DeviceError::bad_reply("Unexpected LINK hub report size."));
        }
        Wire::new(Box::new(voice), ADDRESS, self.mutex.clone())
    }
}

// OpenLinkHub src/devices/lsh/lsh.go Init, getDeviceFirmware, setSoftwareMode and getDevices (GPL-3.0-or-later).
impl Model for LinkHub {
    fn name(&self) -> &str {
        NAME
    }
    fn describe(&self, _: &HidInfo) -> String {
        NAME.into()
    }
    fn prefix(&self) -> &str {
        "link-hub"
    }
    fn products(&self) -> Vec<u16> {
        vec![0x0c3f]
    }
    fn safety(&self) -> Safety {
        Safety::Asked
    }
    fn is_tested(&self, _: &HidInfo) -> bool {
        false
    }
    fn is_cooler(&self, i: &HidInfo) -> bool {
        i.product_id == 0x0c3f && i.interface == Some(0) && matches!((i.usage_page, i.usage), (0xff42, 1) | (0, 0))
    }
    fn is_sign_of_control(&self, info: &HidInfo, report: &[u8]) -> bool {
        report.len() == info.input_len && ADDRESS.is_control(report)
    }
    fn release(&self, voice: &Voice, limit: &Limit, has_failed: bool, is_taken: &dyn Fn() -> bool) -> DeviceResult<bool> {
        self.wire(voice.clone())?.release(limit, has_failed, is_taken)
    }
    fn take(&self, voice: Voice, seat: Seat, situation: &Situation<'_>, limit: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>> {
        let wire = self.wire(voice)?;
        let mut call = wire.call(limit);
        let [major, minor, lo, hi] = call.firmware()?;
        if matches!(major, 0 | 255) {
            return Err(DeviceError::bad_reply("The LINK hub did not report a firmware version."));
        }
        let firmware = Some(format!("{major}.{minor}.{}", u16::from_le_bytes([lo, hi])));
        call.mode()?;
        seat.take();
        call.set_mode(DeviceMode::Software)?;
        // The reference waits 500 ms before opening files. Keep shutdown responsive while it settles.
        let until = std::time::Instant::now() + self.settle;
        while std::time::Instant::now() < until {
            wire.check(limit)?;
            thread::sleep(limit.remaining().min(Duration::from_millis(5)));
        }
        let mut chain = Chain::parse(&call.discover(File::DEVICES)?, major < 2)?;
        if !chain.channels.is_empty() {
            let full = chain.channels.iter().map(|c| (c.index, 100)).collect();
            let (_, packet) = chain::duties(&chain.channels, &full)?;
            call.passing(File::DUTIES, &packet)?;
        }
        // All speed channels are safe before asking individual devices their names or changing lights.
        let layout = call.discover(File::LEDS).and_then(|leds| chain.identify(&wire, &leds, limit));
        let known = lighting::optional(layout)?.is_some();
        let lights = Lighting::new(&mut chain, &mut call, situation, known, &self.refused)?;
        let identity = DeviceIdentity { id: situation.id.to_owned(), name: NAME.into(), firmware, is_tested: false };
        wire.check(limit)?;
        Ok(Arc::new(Hub::new(wire, seat, identity, chain, lights)))
    }
}

#[cfg(test)]
mod tests;
