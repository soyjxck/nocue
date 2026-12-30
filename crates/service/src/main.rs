// SPDX-License-Identifier: GPL-3.0-or-later
//! The noCUE service. The only place where the real drivers meet the host. Everything else works against the traits in `nocue-core`.
#![forbid(unsafe_code)]

use std::{collections::BTreeSet, env, fs::File, path::Path, process, sync::Arc};

use nocue_board::MemoryConnector;
use nocue_cooler::commander_cores;
use nocue_core::{
    device::{Family, LightingDevice, MeterDevice, ScreenDevice},
    hid::HidSystem,
    key::KeyDevice,
    screen::MediaLoader,
    store::Log,
};
use nocue_engine::{Catalog, Controller, Effects, Rules};
use nocue_headset::HeadsetFamily;
use nocue_hid::WindowsHid;
use nocue_host::{Cooler, Factory, Memory, Parts};
use nocue_hydro::hydros;
use nocue_ipc::Server;
use nocue_known::{CORSAIR, strangers};
use nocue_lcd::LcdFamily;
use nocue_legacy::LegacyFamily;
use nocue_link::link_hubs;
use nocue_nodes::{LightingNodes, commander_pros};
use nocue_peripheral::PeripheralFamily;
use nocue_psu::PsuFamily;
use nocue_screen::{Loader, Renderer};
use nocue_store::{DataFolder, FileLog, FileMedia, FileSettings, allowed};

fn main() {
    let memory = Memory { read: allowed::read, write: allowed::write };
    let factory = Factory { coolers, parts, lock, memory, purge, log_error: FileLog::write_line };
    process::exit(nocue_host::run(env::args_os().skip(1), factory));
}

/// Everything that noCUE has kept.
fn purge() -> Result<(), String> {
    DataFolder::purge()?;
    allowed::forget()
}

/// `None` is the protected folder of the installed service.
fn folder(path: Option<&Path>) -> Result<DataFolder, String> {
    path.map_or_else(DataFolder::open, DataFolder::at)
}

fn lock(path: Option<&Path>) -> Result<Option<File>, String> {
    match (folder(path), path) {
        (Ok(folder), _) => folder.lock(),
        // Windows starts the service only once, so it can do without. It must not leave the cooler alone because of a folder.
        (Err(_), None) => Ok(None),
        (Err(problem), Some(_)) => Err(problem),
    }
}

/// Everything that turns fans or pumps. The one that somebody has seen working comes first: it is what everybody means by "the cooler".
fn coolers() -> Vec<Arc<dyn Cooler>> {
    let hid: Arc<dyn HidSystem> = Arc::new(WindowsHid::new());
    vec![
        Arc::new(commander_cores(hid.clone())),
        Arc::new(link_hubs(hid.clone())),
        Arc::new(hydros(hid.clone())),
        Arc::new(commander_pros(hid)),
    ]
}

/// Everything else that noCUE can drive. One device can be in several of them.
struct Families {
    lights: Vec<Arc<dyn Family<dyn LightingDevice>>>,
    screens: Vec<Arc<dyn Family<dyn ScreenDevice>>>,
    meters: Vec<Arc<dyn Family<dyn MeterDevice>>>,
    keys: Vec<Arc<dyn Family<dyn KeyDevice>>>,
}

impl Families {
    fn new(hid: &Arc<dyn HidSystem>) -> Self {
        let lcd = Arc::new(LcdFamily::new(hid.clone()));
        let headsets = Arc::new(HeadsetFamily::new(hid.clone()));
        // One for all jobs of a device, because they go through the same connection.
        let legacy = Arc::new(LegacyFamily::new(hid.clone()));
        let peripherals = Arc::new(PeripheralFamily::new(hid.clone()));
        Self {
            lights: vec![
                Arc::new(MemoryConnector::new()),
                lcd.clone(),
                Arc::new(LightingNodes::new(hid.clone())),
                headsets.clone(),
                legacy.clone(),
                peripherals.clone(),
            ],
            screens: vec![lcd.clone()],
            // A receiver comes before what hangs on it. As a meter it stays open, and only then anything behind it can be found.
            meters: vec![Arc::new(PsuFamily::new(hid.clone())), lcd, Arc::new(headsets.receivers()), headsets, peripherals.clone()],
            keys: vec![legacy, peripherals],
        }
    }

    /// The product numbers of everything that is driven here or cooled there.
    fn products(&self) -> BTreeSet<u16> {
        let mut all: BTreeSet<_> = coolers().iter().flat_map(|family| family.products()).collect();
        all.extend(self.lights.iter().flat_map(|family| family.products()));
        all.extend(self.screens.iter().flat_map(|family| family.products()));
        all.extend(self.meters.iter().flat_map(|family| family.products()));
        all.extend(self.keys.iter().flat_map(|family| family.products()));
        all
    }
}

fn parts(path: Option<&Path>) -> Result<Parts, String> {
    // Cooling does not depend on a folder. Without one it runs at full speed and the app says why.
    let (folder, problem) = match folder(path) {
        Ok(folder) => (Some(Arc::new(folder)), None),
        Err(problem) => (None, Some(problem)),
    };
    let log: Arc<dyn Log> = Arc::new(FileLog::open(folder.clone()));
    if let Some(problem) = problem {
        log.problem(&problem);
    }
    let hid: Arc<dyn HidSystem> = Arc::new(WindowsHid::new());
    let families = Families::new(&hid);
    let products = families.products();
    let loader: Arc<dyn MediaLoader> = Arc::new(Loader);
    let pipe_log = log.clone();
    Ok(Parts {
        lights: families.lights,
        screens: families.screens,
        meters: families.meters,
        keys: families.keys,
        strangers: Box::new(move || strangers(&hid.enumerate(CORSAIR).unwrap_or_default(), &products)),
        sensors: nocue_board::sensor_sources,
        controller: Arc::new(|| Box::new(Controller::new())),
        profiles: Arc::new(Catalog),
        effects: Arc::new(Effects),
        media_loader: loader.clone(),
        renderer: || Box::new(Renderer::new()),
        memory_driver_installed: nocue_board::memory_driver_installed,
        settings: Arc::new(FileSettings::open(folder.clone(), Arc::new(Rules), log.clone())),
        media: Arc::new(FileMedia::open(folder, loader, log.clone())),
        serve: Box::new(move |handler| Ok(Box::new(Server::start(handler, pipe_log)?))),
        log,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing is asked of Windows here.
    #[test]
    fn every_product_that_is_driven_here_has_a_name() {
        let products = Families::new(&(Arc::new(WindowsHid::new()) as Arc<dyn HidSystem>)).products();
        assert!(products.len() > 30, "{}", products.len());
        let nameless: Vec<_> =
            products.into_iter().filter(|id| nocue_known::product(*id).is_none()).map(|id| format!("{id:04X}")).collect();
        assert!(nameless.is_empty(), "{nameless:?}");
    }
}
