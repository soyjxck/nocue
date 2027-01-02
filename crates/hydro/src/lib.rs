// SPDX-License-Identifier: GPL-3.0-or-later
//! Hydro Platinum, RGB PRO XT, ELITE RGB and Asetek. The last fan and pump
//! settings stay in effect until replaced or power is lost. Fans only ever get
//! full speed or a curve on the cooler's own sensor that reaches full speed
//! by 60 °C. Recovery never opens a second connection. On the HID models a
//! second writer can freeze the controller until power is cut (liquidctl
//! issue 274). Their lights share the cooling connection, sequence number,
//! mutex and minimum packet interval. Asetek uses exclusive WinUSB.
//!
//! All writes are passing. No persistent profiles, external sensor updates or
//! firmware commands. On an orderly exit we end direct lighting and leave cooling
//! alone. After a reset or sleep the host can install its rules again.
#![forbid(unsafe_code)]

mod asetek;
mod bus;
mod cooling;
mod coolit;
mod device;
mod lights;
mod models;
mod protocol;
#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use asetek::{AsetekCoolers, AsetekFamily};
pub use coolit::CoolitFamily;

use nocue_core::{
    device::{CoolingDevice, DeviceResult},
    hid::{HidInfo, HidSystem},
    limit::Limit,
};
use nocue_custody::{Coolers, Model, Safety, Seat, Situation, Voice};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};

use crate::{bus::Bus, device::Cooler, models::product, protocol::Wire};

pub struct Hydro {
    mutex: Arc<SharedMutex>,
}

pub type Hydros = Coolers<Hydro>;

/// Register the same family for cooling and for custody. Its lights have no other handle.
pub fn hydros(hid: Arc<dyn HidSystem>) -> Hydros {
    with_mutex(hid, CORSAIR_MUTEX)
}

fn with_mutex(hid: Arc<dyn HidSystem>, name: &str) -> Hydros {
    let mutex = Arc::new(SharedMutex::new(name));
    Coolers::new(Hydro { mutex: mutex.clone() }, Arc::new(Bus { hid, mutex }))
}

impl Model for Hydro {
    fn name(&self) -> &str {
        "Hydro Platinum"
    }
    fn prefix(&self) -> &str {
        "hydro-platinum"
    }
    fn serialless_id(&self, info: &HidInfo) -> String {
        bus::location(info)
    }
    fn products(&self) -> Vec<u16> {
        models::products()
    }
    fn is_cooler(&self, info: &HidInfo) -> bool {
        product(info).is_some()
    }
    fn describe(&self, info: &HidInfo) -> String {
        product(info).map_or(self.name(), |p| p.name).into()
    }
    fn is_tested(&self, _: &HidInfo) -> bool {
        false
    }
    fn safety(&self) -> Safety {
        Safety::Lasting
    }

    fn take(&self, voice: Voice, seat: Seat, situation: &Situation<'_>, limit: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>> {
        let model = models::supported(situation.info)?;
        let wire = Wire::new(voice, self.mutex.clone())?;
        Cooler::take(wire, model, seat, situation, limit)
    }

    fn release(&self, _: &Voice, _: &Limit, _: bool, _: &dyn Fn() -> bool) -> DeviceResult<bool> {
        // Also called on a failed take, with a possibly ambiguous sequence. Any
        // packet it accepted was already safe. Nothing else may be sent.
        Ok(false)
    }

    fn is_sign_of_control(&self, _: &HidInfo, report: &[u8]) -> bool {
        protocol::is_reply(report)
    }
}
