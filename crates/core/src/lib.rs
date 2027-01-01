// SPDX-License-Identifier: GPL-3.0-or-later
//! Contracts shared by every part of noCUE: plain data and traits, no logic and no I/O.
#![forbid(unsafe_code)]

pub mod color;
pub mod config;
pub mod cooling;
pub mod device;
pub mod firmware;
pub mod hid;
pub mod import;
pub mod ipc;
pub mod key;
pub mod lighting;
pub mod limit;
pub mod option;
pub mod pairing;
pub mod scene;
pub mod screen;
pub mod sensor;
pub mod state;
pub mod store;
pub mod usb;
