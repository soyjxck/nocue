// SPDX-License-Identifier: GPL-3.0-or-later
//! The pipe between the service and the app.
//!
//! The service runs as SYSTEM and the pipe is open to every program of the signed-in user, so the server trusts nothing that comes
//! through it: sizes are checked before memory is set aside, every read and write has a time limit, one program gets at most three
//! connections, and a connection carries out one request at a time. The client in turn talks only to the process of the installed
//! service, whoever else may have taken the name of the pipe.
#![deny(unsafe_code)]

mod client;
#[allow(unsafe_code)]
mod pipe;
mod server;
#[allow(unsafe_code)]
mod service;
mod wire;

#[cfg(test)]
mod tests;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub use client::Client;
pub use server::Server;

/// What the locks here protect stays whole even if a thread panics while it holds one.
fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}
