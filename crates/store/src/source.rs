// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::{Arc, OnceLock};

use crate::DataFolder;

/// A shared, once-verified directory. All stores begin using the same handle
/// when the service's settings reader manages to open it after a boot delay.
#[derive(Clone, Default)]
pub struct FolderSource {
    folder: Arc<OnceLock<Arc<DataFolder>>>,
    reopen: Option<Arc<dyn Fn() -> Result<DataFolder, String> + Send + Sync>>,
}

impl From<Option<Arc<DataFolder>>> for FolderSource {
    fn from(folder: Option<Arc<DataFolder>>) -> Self {
        let source = Self::default();
        if let Some(folder) = folder {
            let _ = source.folder.set(folder);
        }
        source
    }
}

impl FolderSource {
    #[cfg(windows)]
    pub fn protected() -> Self {
        Self::retrying(DataFolder::reopen)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn retrying(open: impl Fn() -> Result<DataFolder, String> + Send + Sync + 'static) -> Self {
        Self { reopen: Some(Arc::new(open)), ..Self::default() }
    }

    pub(crate) fn get(&self) -> Option<&Arc<DataFolder>> {
        self.folder.get()
    }

    pub(crate) fn pending(&self) -> bool {
        self.reopen.is_some() && self.get().is_none()
    }

    /// Called on the one reader thread only, never on a cooling or IPC thread.
    pub(crate) fn retry(&self) -> Result<(), String> {
        if let Some(open) = &self.reopen
            && self.get().is_none()
        {
            let _ = self.folder.set(Arc::new(open()?));
        }
        Ok(())
    }
}
