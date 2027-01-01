// SPDX-License-Identifier: GPL-3.0-or-later
//! Private identifiers shared by the prototype and the in-memory host.
use windows::{Win32::Foundation::PROPERTYKEY, core::GUID};

pub const CLASS: GUID = GUID::from_u128(0x47050b06_9cdf_4c99_b048_a269172cef57);
pub const PRESET: PROPERTYKEY = PROPERTYKEY { fmtid: CLASS, pid: 2 };
// audioenginebaseapo.h multicharacter literals.
pub const DESCRIPTOR: u32 = u32::from_be_bytes(*b"ACDS");
pub const PROPERTY: u32 = u32::from_be_bytes(*b"ACPS");
pub const PROPERTY_V2: u32 = u32::from_be_bytes(*b"ACP2");

pub type Frame = [f32; 2];
