// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows service, device workers and the independent cooling watchdog.
#![deny(unsafe_code)]

use nocue_core::{
    cooling::{CoolingController, ProfileCatalog},
    device::{CoolerRescue, CoolingDevice, Family, LightingDevice, MeterDevice, ScreenDevice},
    ipc::Handler,
    key::KeyDevice,
    lighting::LightingEngine,
    screen::{MediaLoader, ScreenRenderer},
    sensor::SensorSource,
    state::Stranger,
    store::{Log, MediaLibrary, SettingsStore},
};
use std::{
    fs::File,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

mod api;
mod care;
#[cfg(any(windows, test))]
mod command;
mod consent;
mod cooling;
mod emergency;
mod everyone;
mod keys;
mod lighting;
mod monitor;
mod options;
mod peripheral;
#[allow(unsafe_code)]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod platform;
mod runtime;
mod scenes;
#[allow(unsafe_code)]
#[cfg(windows)]
mod scm;
mod supervisor;
mod telemetry;
mod time;

#[cfg(test)]
mod tests;

#[cfg(windows)]
pub use command::run;
pub use consent::{Answers, Memory};

/// The whole service in this process, for a PC of simulated devices: `tools/fake-pc`. Console mode without its checks, so nothing in the factory may
/// reach real hardware, which could be under the control of an installed noCUE. There is no iCUE in such a PC.
pub fn simulate(factory: Factory, folder: &Path) -> Result<i32, String> {
    runtime::start_beside(|_| Arc::new(monitor::Nobody), factory, |_, _| Ok(()), Some(folder), true, || Ok(()))
}

/// Returning the pipe guard lets the host shut it down after the cooler is safe.
pub type Serve = Box<dyn FnOnce(Arc<dyn Handler>) -> Result<Box<dyn Send>, String> + Send>;

/// Finds the coolers of one family, controls them and hands them back. One object for all of that, so that it always knows which of them it
/// controls.
pub trait Cooler: Family<dyn CoolingDevice> + CoolerRescue {}
impl<T: Family<dyn CoolingDevice> + CoolerRescue> Cooler for T {}

pub type MakeController = Arc<dyn Fn() -> Box<dyn CoolingController> + Send + Sync>;

pub struct Parts {
    /// The same instance that owns a supported peripheral's key, lighting and meter handles.
    pub firmware: Option<Arc<dyn nocue_core::firmware::FirmwareControl>>,
    pub lights: Vec<Arc<dyn Family<dyn LightingDevice>>>,
    pub screens: Vec<Arc<dyn Family<dyn ScreenDevice>>>,
    pub meters: Vec<Arc<dyn Family<dyn MeterDevice>>>,
    pub keys: Vec<Arc<dyn Family<dyn KeyDevice>>>,
    pub sensors: fn() -> Vec<Box<dyn SensorSource>>,
    /// Corsair devices that are there and that none of the families drives. Asked every few seconds.
    pub strangers: Box<dyn Fn() -> Vec<Stranger> + Send>,
    /// Makes one for each cooler.
    pub controller: MakeController,
    pub profiles: Arc<dyn ProfileCatalog>,
    pub effects: Arc<dyn LightingEngine>,
    pub media_loader: Arc<dyn MediaLoader>,
    pub renderer: fn() -> Box<dyn ScreenRenderer>,
    pub memory_driver_installed: fn() -> bool,
    pub settings: Arc<dyn SettingsStore>,
    pub media: Arc<dyn MediaLibrary>,
    pub log: Arc<dyn Log>,
    pub serve: Serve,
}

/// None selects the protected data folder. Only console mode accepts another folder.
#[derive(Clone, Copy)]
pub struct Factory {
    /// Comes first, so that somebody looks after the coolers however long the rest takes. It must not touch a disk.
    pub coolers: fn() -> Vec<Arc<dyn Cooler>>,
    pub parts: fn(Option<&Path>) -> Result<Parts, String>,
    /// A file opened with sharing disabled, held until the process has ended. An error means that another noCUE has it. `None` when there
    /// is no folder or disk to keep a lock in. The cooler must not be left alone because of that.
    pub lock: fn(Option<&Path>) -> Result<Option<File>, String>,
    pub memory: Memory,
    pub purge: fn() -> Result<(), String>,
    pub log_error: fn(&str),
}

const SECOND: Duration = Duration::from_secs(1);
const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// Locks protect snapshots or coordination flags only. A panicking publisher cannot
// leave a device locked. Keep the last published value and allow shutdown to run.
fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

fn attempt<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// What this says, if it says it in time. Windows may get stuck in it, and then only its own thread is lost.
fn within<T: Send + 'static>(time: Duration, name: &str, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let _ = spawn(name, move || _ = tx.send(work())).ok()?;
    rx.recv_timeout(time).ok()
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<std::thread::JoinHandle<()>, String> {
    // The loop-specific handlers choose whether to retry or rescue. Keep the same
    // unwind boundary around startup and teardown, including drops by a worker.
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _ = attempt(f);
        })
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
const READ_ONLY: &str = "noCUE only reads on Linux. Control of devices is not enabled.";

/// Linux exposes kernel-owned telemetry only. Never start a cooling worker
/// without a verified handback and a way to arbitrate with other controllers.
#[cfg(target_os = "linux")]
pub fn monitor_linux(factory: Factory) -> Result<i32, String> {
    let factory = monitor_factory(factory)?;
    runtime::start_beside(|_| Arc::new(monitor::Nobody), factory, only_reads, None, true, || Ok(()))
}

#[cfg(target_os = "linux")]
fn monitor_factory(factory: Factory) -> Result<Factory, String> {
    if !(factory.coolers)().is_empty() {
        return Err(READ_ONLY.into());
    }
    // The preflight used the only cooler list we can trust. A second call could return something different.
    Ok(Factory { coolers: Vec::new, ..factory })
}

/// A meter must explicitly promise read-only operation. Some meters also set fan speeds or device options.
#[cfg(target_os = "linux")]
fn only_reads(parts: &Parts, hub: &telemetry::Hub) -> Result<(), String> {
    let writes = parts.firmware.is_some()
        || !parts.lights.is_empty()
        || !parts.screens.is_empty()
        || !parts.keys.is_empty()
        || parts.meters.iter().any(|meter| !meter.is_read_only());
    if writes {
        return Err(READ_ONLY.into());
    }
    hub.read_only.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}
