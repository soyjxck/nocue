// SPDX-License-Identifier: GPL-3.0-or-later
//! Which coolers the user has allowed, in a file of the private folder.
use crate::{DataFolder, files, win};
use nocue_core::store::CoolerMemory;

const FILE: &str = "consent.json";
const MAX_BYTES: usize = 256 * 1024;

pub fn read() -> Result<CoolerMemory, String> {
    read_from(&DataFolder::open()?)
}

pub fn write(value: &CoolerMemory) -> Result<(), String> {
    write_to(&DataFolder::open()?, value)
}

pub(crate) fn read_from(folder: &DataFolder) -> Result<CoolerMemory, String> {
    match files::read(&folder.file(FILE), MAX_BYTES, files::MOMENT) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn write_to(folder: &DataFolder, value: &CoolerMemory) -> Result<(), String> {
    let next = folder.file("consent.new");
    let data = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    // Whatever could not be read again would look like damage at the next start.
    if data.len() > MAX_BYTES {
        return Err("Too many coolers to remember.".into());
    }
    files::write(&next, &[&data]).and_then(|_| win::replace_durably(&next, &folder.file(FILE))).map_err(|e| e.to_string())
}
