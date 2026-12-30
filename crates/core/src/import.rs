// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::{Path, PathBuf};

use crate::config::CoolingProfile;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IcueImage {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IcueImport {
    pub profiles: Vec<CoolingProfile>,
    pub images: Vec<IcueImage>,
    /// Plain sentences about anything that could not be brought over.
    pub notes: Vec<String>,
}

/// Reads custom fan curves and screen pictures from iCUE 5's settings folder. Only reads. Never changes iCUE's files.
pub trait IcueImporter: Send + Sync {
    fn read(&self, folder: &Path) -> IcueImport;
}

/// iCUE's settings of the signed-in user.
pub fn default_icue_folder() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|roaming| Path::new(&roaming).join("Corsair").join("CUE5"))
}
