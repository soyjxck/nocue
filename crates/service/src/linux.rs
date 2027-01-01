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
    match nocue_host::monitor_linux(FACTORY)? {
        0 => Ok(()),
        code => Err(format!("Service exited with status {code}")),
    }
}

const FACTORY: Factory = Factory {
    coolers: Vec::new,
    parts: |_| parts(DataFolder::open()?, INVENTORY.get().ok_or("Missing device inventory")?.clone()),
    lock: |_| DataFolder::open()?.lock(),
    memory: Memory { read: allowed::read, write: allowed::write },
    purge: || Err("Purge is not available.".into()),
    log_error: FileLog::write_line,
};

/// Only the meters of the kernel, and the names of what else is there. Nothing here may write to a device.
fn parts(folder: DataFolder, inventory: LinuxDevices) -> Result<Parts, String> {
    let folder = Some(Arc::new(folder));
    let log: Arc<dyn Log> = Arc::new(FileLog::open(folder.clone()));
    let pipe_log = log.clone();
    let loader: Arc<dyn MediaLoader> = Arc::new(Loader);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever is plugged in, and whatever the user has allowed or set before.
    #[test]
    fn nothing_that_could_change_a_device_is_registered() {
        assert!((FACTORY.coolers)().is_empty());
        let folder = env::temp_dir().join(format!("nocue-service-{}", std::process::id()));
        let parts = parts(DataFolder::at(&folder).unwrap(), LinuxDevices::system()).unwrap();
        assert!(parts.lights.is_empty() && parts.screens.is_empty() && parts.keys.is_empty() && parts.firmware.is_none());
        assert!((parts.sensors)().is_empty() && !(parts.memory_driver_installed)());
        assert_eq!(parts.meters.len(), 1);
        drop(parts);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
