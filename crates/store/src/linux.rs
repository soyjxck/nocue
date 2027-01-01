// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};
pub struct DataFolder(PathBuf);
impl DataFolder {
    pub fn open() -> Result<Self, String> {
        let absolute = |key| std::env::var_os(key).map(PathBuf::from).filter(|p| p.is_absolute());
        let root =
            absolute("XDG_STATE_HOME").or_else(|| absolute("HOME").map(|h| h.join(".local/state"))).ok_or("Set HOME or XDG_STATE_HOME.")?;
        Self::at(&root.join("nocue"))
    }
    pub fn at(p: &Path) -> Result<Self, String> {
        DirBuilder::new().recursive(true).mode(0o700).create(p).map_err(|e| e.to_string())?;
        let m = fs::symlink_metadata(p).map_err(|e| e.to_string())?;
        if !m.is_dir() || m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o077 != 0 {
            return Err("Use a private noCUE folder owned by you (mode 0700).".into());
        }
        Ok(Self(p.to_owned()))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn lock(&self) -> Result<Option<File>, String> {
        let f = crate::files::options().write(true).create(true).open(self.file("service.lock")).map_err(|e| e.to_string())?;
        f.try_lock().map_err(|e| format!("Cannot claim noCUE service folder: {e}"))?;
        Ok(Some(f))
    }
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

#[test]
fn private_folder_excludes_other_owners_and_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = std::env::temp_dir().join(format!("nocue-store-{}", std::process::id()));
    let folder = DataFolder::at(&root).unwrap();
    let lock = folder.lock().unwrap();
    assert!(folder.lock().is_err());
    drop(lock);
    assert!(folder.lock().is_ok());
    symlink(&root, root.join("alias")).unwrap();
    assert!(DataFolder::at(&root.join("alias")).is_err());
    symlink("service.lock", root.join("settings")).unwrap();
    assert!(crate::files::write(&root.join("settings"), &[b"test"]).is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(DataFolder::at(&root).is_err());
    fs::remove_dir_all(root).unwrap();
}
