// SPDX-License-Identifier: GPL-3.0-or-later
//! The noCUE service. The only place where the real drivers meet the host. Everything else works against the traits in `nocue-core`.
#![forbid(unsafe_code)]

#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use std::{collections::BTreeSet, fs::File, process};
use std::{env, sync::Arc};

#[cfg(windows)]
use nocue_board::MemoryConnector;
#[cfg(windows)]
use nocue_cooler::commander_cores;
#[cfg(windows)]
use nocue_core::{
    device::{Family, LightingDevice, MeterDevice, ScreenDevice},
    hid::HidSystem,
    key::KeyDevice,
};
use nocue_core::{screen::MediaLoader, store::Log};
use nocue_engine::{Catalog, Controller, Effects, Rules};
#[cfg(windows)]
use nocue_headset::HeadsetFamily;
#[cfg(windows)]
use nocue_hid::WindowsHid;
#[cfg(windows)]
use nocue_host::Cooler;
use nocue_host::{Factory, Memory, Parts};
#[cfg(windows)]
use nocue_hydro::{AsetekCoolers, hydros};
use nocue_ipc::Server;
#[cfg(windows)]
use nocue_known::{CORSAIR, strangers};
#[cfg(windows)]
use nocue_lcd::{LcdFamily, NexusFamily};
#[cfg(windows)]
use nocue_legacy::LegacyFamily;
#[cfg(windows)]
use nocue_link::link_hubs;
#[cfg(windows)]
use nocue_nodes::{LightingNodes, commander_pros};
#[cfg(windows)]
use nocue_peripheral::PeripheralFamily;
#[cfg(windows)]
use nocue_psu::PsuFamily;
use nocue_screen::{Loader, Renderer};
use nocue_store::{DataFolder, FileLog, FileMedia, FileSettings, allowed};
#[cfg(windows)]
use nocue_store::{FileFirmware, FolderSource};

#[cfg(windows)]
fn main() {
    let memory = Memory { read: allowed::read, write: allowed::write };
    let factory = Factory { coolers, parts, lock, memory, purge, log_error: FileLog::write_line };
    process::exit(nocue_host::run(env::args_os().skip(1), factory));
}

/// Everything that noCUE has kept.
#[cfg(windows)]
fn purge() -> Result<(), String> {
    DataFolder::purge()?;
    allowed::forget()
}

/// `None` is the protected folder of the installed service.
#[cfg(windows)]
fn folder(path: Option<&Path>) -> Result<DataFolder, String> {
    path.map_or_else(DataFolder::open, DataFolder::at)
}

#[cfg(windows)]
fn lock(path: Option<&Path>) -> Result<Option<File>, String> {
    match (folder(path), path) {
        (Ok(folder), _) => folder.lock(),
        // Windows starts the service only once, so it can do without. It must not leave the cooler alone because of a folder.
        (Err(_), None) => Ok(None),
        (Err(problem), Some(_)) => Err(problem),
    }
}

/// Everything that turns fans or pumps. The one that somebody has seen working comes first: it is what everybody means by "the cooler".
#[cfg(windows)]
fn coolers() -> Vec<Arc<dyn Cooler>> {
    let hid: Arc<dyn HidSystem> = Arc::new(WindowsHid::new());
    vec![
        Arc::new(commander_cores(hid.clone())),
        Arc::new(link_hubs(hid.clone())),
        Arc::new(hydros(hid.clone())),
        Arc::new(commander_pros(hid)),
        // The cooling family also takes the readings. WinUSB opens the device exclusively.
        Arc::new(AsetekCoolers::new(Arc::new(nocue_hid::WindowsUsb))),
    ]
}

/// Everything else that noCUE can drive. One device can be in several of them.
#[cfg(windows)]
struct Families {
    peripherals: Arc<PeripheralFamily>,
    lights: Vec<Arc<dyn Family<dyn LightingDevice>>>,
    screens: Vec<Arc<dyn Family<dyn ScreenDevice>>>,
    meters: Vec<Arc<dyn Family<dyn MeterDevice>>>,
    keys: Vec<Arc<dyn Family<dyn KeyDevice>>>,
}

#[cfg(windows)]
impl Families {
    fn new(hid: &Arc<dyn HidSystem>, folder: FolderSource, log: Option<Arc<dyn Log>>) -> Self {
        let lcd = Arc::new(LcdFamily::new(hid.clone()));
        let nexus = Arc::new(NexusFamily::new(hid.clone()));
        let headsets = Arc::new(HeadsetFamily::new(hid.clone()));
        // SCUF has its own VID and cache. Only an open meter can lend that controller's extra buttons.
        let scuf = Arc::new(nocue_peripheral::ScufFamily::new(Arc::new(WindowsHid::for_peripherals())));
        let scuf_keys = scuf.keys();
        // One for all jobs of a device, because they go through the same connection.
        let legacy = Arc::new(LegacyFamily::new(hid.clone()));
        let peripherals = Arc::new(PeripheralFamily::with_firmware_store(hid.clone(), Arc::new(FileFirmware::open(folder))));
        Self {
            peripherals: peripherals.clone(),
            lights: vec![
                Arc::new(log.map_or_else(MemoryConnector::new, MemoryConnector::with_log)),
                lcd.clone(),
                Arc::new(LightingNodes::new(hid.clone())),
                headsets.clone(),
                legacy.clone(),
                peripherals.clone(),
            ],
            screens: vec![lcd.clone(), nexus.clone()],
            // A receiver comes before what hangs on it. As a meter it stays open, and only then anything behind it can be found.
            meters: vec![
                scuf,
                Arc::new(nocue_lcd::EdgeFamily::new(hid.clone())),
                Arc::new(nocue_psu::AxiFamily::new(Arc::new(nocue_hid::WindowsUsb))),
                Arc::new(PsuFamily::new(hid.clone())),
                Arc::new(nocue_hydro::CoolitFamily::new(hid.clone())),
                lcd,
                Arc::new(headsets.receivers()),
                headsets.clone(),
                peripherals.clone(),
                legacy.clone(),
            ],
            keys: vec![legacy, peripherals, nexus, headsets, scuf_keys],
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

#[cfg(windows)]
fn parts(path: Option<&Path>) -> Result<Parts, String> {
    // Cooling does not depend on a folder. Without one it runs at full speed and the app says why.
    let (folder, problem) = match folder(path) {
        Ok(folder) => (FolderSource::from(Some(Arc::new(folder))), None),
        Err(problem) if path.is_none() => (FolderSource::protected(), Some(problem)),
        Err(problem) => return Err(problem),
    };
    let log: Arc<dyn Log> = Arc::new(FileLog::open(folder.clone()));
    if let Some(problem) = problem {
        log.problem(&problem);
    }
    let hid: Arc<dyn HidSystem> = Arc::new(WindowsHid::for_peripherals());
    let families = Families::new(&hid, folder.clone(), Some(log.clone()));
    let products = families.products();
    let loader: Arc<dyn MediaLoader> = Arc::new(Loader);
    let pipe_log = log.clone();
    Ok(Parts {
        firmware: Some(families.peripherals),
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    // Registration tests never open devices. Keep the drivers' shared mutex private to this test process as well.
    fn families() -> Families {
        #[cfg(debug_assertions)]
        assert!(nocue_hid::SharedMutex::isolate_for_tests());
        Families::new(&(Arc::new(WindowsHid::for_peripherals()) as Arc<dyn HidSystem>), FolderSource::default(), None)
    }

    #[test]
    fn every_product_that_is_driven_here_has_a_name() {
        let products = families().products();
        assert!(products.len() > 30, "{}", products.len());
        let nameless: Vec<_> =
            products.into_iter().filter(|id| nocue_known::product(*id).is_none()).map(|id| format!("{id:04X}")).collect();
        assert!(nameless.is_empty(), "{nameless:?}");
    }

    fn registrations() -> std::collections::BTreeMap<u16, BTreeSet<&'static str>> {
        let families = families();
        let mut rows = std::collections::BTreeMap::<u16, BTreeSet<&str>>::new();
        let mut record = |role, ids: Vec<u16>| {
            for id in ids {
                rows.entry(id).or_default().insert(role);
            }
        };
        for family in coolers() {
            record("cooler", family.products());
        }
        for family in &families.lights {
            record("lights", family.products());
        }
        for family in &families.screens {
            record("screen", family.products());
        }
        for family in &families.meters {
            record("meter", family.products());
        }
        for family in &families.keys {
            record("keys", family.products());
        }
        assert_eq!(rows.keys().copied().collect::<BTreeSet<_>>(), families.products());
        rows
    }

    #[test]
    fn limited_devices_are_only_registered_for_their_verified_roles() {
        let roles = registrations();
        for id in [0x0c04, 0x1b62, 0x2b25, 0x2b28, 0x2b29, 0x2b2a, 0x2b2e, 0x2b34, 0x2b35, 0x1c00, 0x1c02, 0x1c11, 0x1d0d] {
            assert_eq!(roles.get(&id), Some(&BTreeSet::from(["meter"])), "{id:04X}");
        }
        for id in [0x1b4b, 0x1b51] {
            assert_eq!(roles.get(&id), Some(&BTreeSet::from(["keys", "meter"])), "{id:04X}");
        }
        for id in [0x1b3f, 0x1ba5, 0x1b82] {
            assert_eq!(roles.get(&id), Some(&BTreeSet::from(["lights"])), "{id:04X}");
        }
        for id in [0x1b48, 0x1b49, 0x1b55, 0x1b6b] {
            assert_eq!(roles.get(&id), Some(&BTreeSet::from(["keys", "lights"])), "{id:04X}");
        }
        assert_eq!(roles.get(&0x1b8e), Some(&BTreeSet::from(["keys", "screen"])));
    }

    #[test]
    fn scuf_meters_and_keys_are_registered_separately_from_corsair_usb_ids() {
        let families = families();
        let meters: Vec<_> = families.meters.iter().filter(|family| family.name().starts_with("SCUF ")).collect();
        let keys: Vec<_> = families.keys.iter().filter(|family| family.name().starts_with("SCUF ")).collect();
        assert!(matches!(meters.as_slice(), [meter] if meter.products().is_empty()));
        assert!(matches!(keys.as_slice(), [buttons] if buttons.products().is_empty()));
        assert_ne!(nocue_peripheral::SCUF_VENDOR, CORSAIR);
    }

    #[test]
    fn each_asetek_port_has_exactly_one_owner() {
        let roles = registrations();
        let families = coolers();
        for id in [0x0c02, 0x0c03, 0x0c07, 0x0c08, 0x0c09, 0x0c0a, 0x0c12, 0x0c13, 0x0c15] {
            assert_eq!(roles.get(&id), Some(&BTreeSet::from(["cooler"])), "{id:04X}");
            assert_eq!(families.iter().filter(|family| family.products().contains(&id)).count(), 1, "{id:04X}");
        }
    }

    #[test]
    fn firmware_targets_only_have_jobs_owned_by_the_reserved_driver() {
        let families = families();
        let lights: Arc<dyn Family<dyn LightingDevice>> = families.peripherals.clone();
        let keys: Arc<dyn Family<dyn KeyDevice>> = families.peripherals.clone();
        let roles = registrations();
        for pid in (0..=u16::MAX).filter(|pid| nocue_core::firmware::model(*pid).is_some()) {
            assert_eq!(roles.get(&pid), Some(&BTreeSet::from(["keys", "lights"])), "{pid:04X}");
            for job in families.lights.iter().filter(|job| job.products().contains(&pid)) {
                assert!(Arc::ptr_eq(&lights, job), "unreserved lighting path for {pid:04X}");
            }
            for job in families.keys.iter().filter(|job| job.products().contains(&pid)) {
                assert!(Arc::ptr_eq(&keys, job), "unreserved key path for {pid:04X}");
            }
        }
    }

    /// Reproduce the driver registration comparison without enumerating hardware.
    #[test]
    fn usb_registration_report() {
        for id in nocue_peripheral::SCUF_PRODUCTS {
            println!("SCUF {:04X} {id:04X} meter,keys", nocue_peripheral::SCUF_VENDOR);
        }
        for (id, jobs) in registrations() {
            println!("USB {id:04X} {}", jobs.into_iter().collect::<Vec<_>>().join(","));
        }
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
fn main() -> Result<(), String> {
    linux::run()
}
