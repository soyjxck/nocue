// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{DataFolder, files, win};
use nocue_core::store::CoolerMemory;
pub fn read() -> Result<CoolerMemory, String> {
    match files::read(&DataFolder::open()?.file("consent.json"), 256 * 1024, files::MOMENT) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.to_string()),
    }
}
pub fn write(value: &CoolerMemory) -> Result<(), String> {
    let folder = DataFolder::open()?;
    let next = folder.file("consent.new");
    let data = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    files::write(&next, &[&data]).and_then(|_| win::replace_durably(&next, &folder.file("consent.json"))).map_err(|e| e.to_string())
}
