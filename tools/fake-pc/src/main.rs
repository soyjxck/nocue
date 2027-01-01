// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole noCUE on a PC that does not exist: the real service with its loops, its watchdog, its pipe and its files, and simulated devices
//! where the real ones would be. **Nothing here can reach any hardware**, so it may run beside an installed noCUE and beside iCUE.
//!
//! ```text
//! fake-pc <folder> [seconds]
//! fake-pc --replay <report.json> [seconds]
//! ```
//! The second form is debug-only. Set NOCUE_PIPE to an isolated name such as noCUE.Fake.Replay1.
//! It serves the saved observations read-only and never starts the simulated PC.
//!
//! Settings, pictures and log are kept in that folder, and `screen.jpg` there is what the pump screen shows. The pipe is called `noCUE.Fake`, or
//! whatever `NOCUE_PIPE` says. A debug build of the app goes to that pipe as well. Lines on the standard input are what happens to the PC: see `HELP`.
#![forbid(unsafe_code)]

mod devices;
mod physics;
#[cfg(debug_assertions)]
mod replay;

use std::{
    env,
    io::BufRead,
    path::{Path, PathBuf},
    process,
    sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError},
    thread,
    time::Duration,
};

use nocue_cooler::fake;
use nocue_core::{
    device::Family,
    screen::MediaLoader,
    state::{DeviceKind, Stranger},
    store::{CoolerMemory, Log},
};
use nocue_engine::{Catalog, Controller, Effects, Rules};
use nocue_host::{Cooler, Factory, Memory, Parts};
use nocue_ipc::Server;
use nocue_screen::{Loader, Renderer};
use nocue_store::{DataFolder, FileLog, FileMedia, FileSettings};

use crate::{devices::Plugged, physics::Pc};

fn pipe() -> String {
    env::var("NOCUE_PIPE").unwrap_or_else(|_| "noCUE.Fake".into())
}

const HELP: &str = "\
load <percent>       what the processor has to do
pump <on|off>        the pump turns, or stands still
cooler <in|out>      its USB cable
mouse <in|out>       the same for the mouse, and so on for memory, screen and keyboard
receiver <state>     opt-in K70 receiver: empty, existing, observed, confirmed, asleep, unreadable or out
click <key>          somebody clicks g1, g2 or the dial of the keyboard: dial.left, dial.right
dpi <number>         somebody presses the button of the mouse that changes its sensitivity
quit";

fn main() {
    let mut arguments = env::args_os().skip(1);
    let Some(folder) = arguments.next().map(PathBuf::from) else {
        eprintln!("fake-pc <folder> [seconds]\nfake-pc --replay <report.json> [seconds] (debug only)\n\n{HELP}");
        process::exit(2);
    };
    if folder == Path::new("--replay") {
        #[cfg(debug_assertions)]
        let result = replay::run(arguments);
        #[cfg(not(debug_assertions))]
        let result: Result<(), &str> = Err("Replay requires a debug build of fake-pc.");
        if let Err(problem) = result {
            eprintln!("{problem}");
            process::exit(1);
        }
        return;
    }
    if env::args_os().skip(2).any(|arg| arg == "--replay") {
        eprintln!("Use fake-pc --replay <report.json> [seconds] without a settings folder.");
        process::exit(2);
    }
    let seconds = arguments.next().and_then(|text| text.to_str()?.parse().ok());
    #[cfg(target_os = "linux")]
    if let Err(e) = DataFolder::at(&folder) {
        eprintln!("{e}");
        process::exit(1);
    }
    if let Err(problem) = std::fs::create_dir_all(&folder) {
        eprintln!("{problem}");
        process::exit(1);
    }
    let pc = PC.get_or_init(|| Pc::new(folder.clone()));
    pc.start();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line.trim() == "quit" {
                process::exit(0);
            }
            println!("{}", if pc.happen(line.trim()) { "ok" } else { HELP });
        }
    });
    if let Some(seconds) = seconds {
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(seconds));
            process::exit(0);
        });
    }
    let factory = Factory { coolers, parts, lock, memory: Memory { read, write }, purge: || Ok(()), log_error: |line| eprintln!("{line}") };
    let result = nocue_host::simulate(factory, &folder);
    println!("{result:?}");
}

static PC: OnceLock<Pc> = OnceLock::new();
static ALLOWED: LazyLock<Mutex<CoolerMemory>> = LazyLock::new(Mutex::default);

fn pc() -> &'static Pc {
    PC.get().expect("made at the very beginning")
}

fn read() -> Result<CoolerMemory, String> {
    Ok(ALLOWED.lock().unwrap_or_else(PoisonError::into_inner).clone())
}

fn write(now: &CoolerMemory) -> Result<(), String> {
    ALLOWED.lock().unwrap_or_else(PoisonError::into_inner).clone_from(now);
    Ok(())
}

fn coolers() -> Vec<Arc<dyn Cooler>> {
    let rig: &fake::Rig = &pc().rig;
    vec![Arc::new(rig.connector_for(rig.hid.clone()))]
}

fn lock(folder: Option<&Path>) -> Result<Option<std::fs::File>, String> {
    folder.map_or(Ok(None), |folder| DataFolder::at(folder)?.lock())
}

fn parts(folder: Option<&Path>) -> Result<Parts, String> {
    let folder = folder.map(DataFolder::at).transpose()?.map(Arc::new);
    let log: Arc<dyn Log> = Arc::new(FileLog::open(folder.clone()));
    let loader: Arc<dyn MediaLoader> = Arc::new(Loader);
    let pipe_log = log.clone();
    let plugged = || Arc::new(Plugged(&pc().usb));
    Ok(Parts {
        firmware: None,
        lights: vec![plugged()],
        screens: vec![plugged()],
        meters: vec![plugged()],
        keys: vec![plugged()],
        strangers: Box::new(|| vec![Stranger { kind: Some(DeviceKind::Accessory), name: "MM700 RGB".into() }]),
        sensors: || vec![Box::new(physics::Sensors)],
        controller: Arc::new(|| Box::new(Controller::new())),
        profiles: Arc::new(Catalog),
        effects: Arc::new(Effects),
        media_loader: loader.clone(),
        renderer: || Box::new(Renderer::new()),
        memory_driver_installed: || true,
        settings: Arc::new(FileSettings::open(folder.clone(), Arc::new(Rules), log.clone())),
        media: Arc::new(FileMedia::open(folder, loader, log.clone())),
        serve: Box::new(move |handler| {
            let server = Server::start_as(&pipe(), handler, pipe_log)?;
            println!("{}", pipe());
            Ok(Box::new(server))
        }),
        log,
    })
}

/// So that nobody forgets one of the jobs when a contract changes.
const _: fn() = || {
    fn is_family<T: Family<dyn nocue_core::device::LightingDevice> + Family<dyn nocue_core::device::ScreenDevice>>() {}
    is_family::<Plugged>();
};
