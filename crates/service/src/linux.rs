// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-user foreground service. No device node, root privileges, or write permissions needed.
use super::*;
use nocue_hid::LinuxDevices;
use std::sync::OnceLock;

static INVENTORY: OnceLock<LinuxDevices> = OnceLock::new();

pub(super) fn run() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let devices = match args.as_slice() {
        [] => LinuxDevices::system(),
        [flag] if flag == "--no-hardware" => LinuxDevices::disabled(),
        _ => return Err("Usage: nocue-service [--no-hardware]".into()),
    };
    INVENTORY.set(devices).map_err(|_| "Already running")?;
    let memory = Memory { read: allowed::read, write: allowed::write };
    let factory = Factory {
        coolers: Vec::new,
        parts,
        lock: |_| DataFolder::open()?.lock(),
        memory,
        purge: || Err("Purge is not available.".into()),
        log_error: FileLog::write_line,
    };
    match nocue_host::monitor_linux(factory)? {
        0 => Ok(()),
        code => Err(format!("Service exited with status {code}")),
    }
}

fn parts(_: Option<&Path>) -> Result<Parts, String> {
    let folder = Some(Arc::new(DataFolder::open()?));
    let log: Arc<dyn Log> = Arc::new(FileLog::open(folder.clone()));
    let pipe_log = log.clone();
    let loader: Arc<dyn MediaLoader> = Arc::new(Loader);
    let inventory = INVENTORY.get().ok_or("Missing device inventory")?;
    let meter = Arc::new(inventory.clone());
    let trouble = log.clone();
    Ok(Parts {
        firmware: None,
        lights: vec![],
        screens: vec![],
        keys: vec![],
        meters: vec![meter],
        strangers: Box::new(move || {
            inventory.unmanaged().unwrap_or_else(|e| {
                trouble.problem(&e.to_string());
                vec![]
            })
        }),
        sensors: Vec::new,
        controller: Arc::new(|| Box::new(Controller::new())),
        profiles: Arc::new(Catalog),
        effects: Arc::new(Effects),
        media_loader: loader.clone(),
        renderer: || Box::new(Renderer::new()),
        memory_driver_installed: || false,
        settings: Arc::new(FileSettings::open(folder.clone(), Arc::new(Rules), log.clone())),
        media: Arc::new(FileMedia::open(folder, loader, log.clone())),
        serve: Box::new(move |handler| Ok(Box::new(Server::start(handler, pipe_log)?))),
        log,
    })
}
