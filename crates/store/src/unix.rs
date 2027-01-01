// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};
pub fn random_id() -> io::Result<String> {
    let mut b = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(format!("{:032x}", u128::from_le_bytes(b)))
}
pub fn replace_durably(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    File::open(to.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()
}
