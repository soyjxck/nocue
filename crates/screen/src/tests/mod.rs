// SPDX-License-Identifier: GPL-3.0-or-later
mod colors;
mod designs;
mod files;
mod framing;
mod gallery;
mod load;
mod pictures;
mod renderer;
mod share;
mod timing;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// For every test that needs more than about 35 MB. Only one of them runs at a time, because other programs on this PC need memory too.
fn alone() -> MutexGuard<'static, ()> {
    static LARGE: Mutex<()> = Mutex::new(());
    LARGE.lock().unwrap_or_else(PoisonError::into_inner)
}
