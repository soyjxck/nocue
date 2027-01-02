// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/cc/cc.go setSoftwareMode, setHardwareMode, getDeviceFirmware, getDeviceType;
// src/devices/slipstreamV2/slipstreamV2.go getDeviceFirmware (GPL-3.0-or-later).
// OpenLinkHub src/devices/k60rgbpro/k60rgbpro.go setBrightnessLevel; darkstarW/darkstarW.go setGestures;
// nightswordv2W/nightswordv2W.go setSurfaceSelection, setMotionSync, setRippleControl (GPL-3.0-or-later).
// OpenLinkHub src/devices/virtuosomaxW/virtuosomaxW.go setupMicIndicatorStatus (GPL-3.0-or-later).
// OpenLinkHub src/devices/k70max/k70max.go setupFlashTap (GPL-3.0-or-later), one byte per selected key.
// OpenLinkHub src/devices/{m65rgbultra,m65rgbultraWU,m65rgbultraW,darkstarWU,darkstarW}/*.go setGestures, setupKeyAssignment,
// src/devices/{devices.go,slipstream/slipstream.go} and web/{m65rgbultra,m65rgbultraW,darkstarW}.html (GPL-3.0-or-later).
use crate::{Call, Wire, Wrapping, WriteClass, wire::Check};
use nocue_core::{
    device::{DeviceError, DeviceMode, DeviceResult},
    limit::Limit,
};
use std::{sync::atomic::Ordering, time::Duration};

/// A property has a fixed number of meaningful bytes. Unknown properties are read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Property<const N: usize> {
    id: u16,
    class: Option<WriteClass>,
}

impl<const N: usize> Property<N> {
    pub const fn read_only(id: u16) -> Self {
        Self { id, class: None }
    }
    pub const fn class(self) -> Option<WriteClass> {
        self.class
    }
    /// Only known option registers. In particular a caller cannot turn a mode or identity into a setting.
    pub fn kept(id: u16) -> DeviceResult<Self> {
        let known = matches!(id,
            1 | 2 | 6 | 7 | 0x0b | 0x0d | 0x0e | 0x18..=0x22 | 0x2f..=0x34 | 0x37 | 0x3c
            | 0x44..=0x47 | 0x4a | 0x52 | 0x78 | 0x8e | 0xa6 | 0xb0 | 0xb7..=0xbf
            | 0xc4 | 0xc5 | 0xd1..=0xd4 | 0xd7 | 0xe1 | 0xfb | 0xfc | 0x0113 | 0x0114
        );
        if !(1..=8).contains(&N) || !(known || N == 1 && matches!(id, 0xfe | 0xff)) {
            return Err(DeviceError::not_allowed("This property cannot be changed."));
        }
        Ok(Self { id, class: Some(WriteClass::Kept) })
    }
}

impl Property<4> {
    pub const FIRMWARE: Self = Self::read_only(0x13);
}
impl Property<2> {
    pub const BATTERY: Self = Self::read_only(0x0f);
    pub const RADIATOR: Self = Self::read_only(0x58);
}
impl Property<1> {
    pub const PUMP: Self = Self::read_only(0x57);
    pub const CHARGING: Self = Self::read_only(0x10);
    pub const MODE: Self = Self { id: 3, class: Some(WriteClass::Passing) };
}

/// The only software mode values available to a driver.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SoftwareMode {
    Normal = 2,
    Wireless = 6,
}

impl Wire {
    /// The product is from the USB descriptor or the receiver's live pairing list.
    pub fn supports_tilt(&self, product: u16) -> bool {
        let info = self.info();
        (info.vendor_id, info.usage_page, info.usage, info.interface, info.input_len, info.output_len)
            == (0x1b1c, 0xff42, 1, Some(1), 65, 65)
            && match self.address {
                Wrapping::V1(0) => info.product_id == product && matches!(product, 0x1b9e | 0x1bb5 | 0x1bd6 | 0x1bb2),
                Wrapping::V1(1..=7) => matches!(info.product_id, 0x1bdc | 0x2b00) && matches!(product, 0x1bb5 | 0x1bd6 | 0x1bb2),
                _ => false,
            }
    }

    pub(super) fn note_mode(&self, software: bool, force: bool) {
        if self.route.software.swap(software, Ordering::AcqRel) != software || force {
            self.route.generation.fetch_add(1, Ordering::AcqRel);
        }
    }
    /// Reserve time to send the handback even if the device hears us but its answers are lost.
    pub fn release(&self, limit: &Limit, has_failed: bool, is_taken: impl FnOnce() -> bool) -> DeviceResult<bool> {
        let mut call = self.call(limit);
        call.wait = Duration::from_millis(100);
        let _guard = call.acquire()?;
        // A slow status request must not exhaust every subsequent attempt.
        if !has_failed {
            let question = call.limit.at_most(call.limit.remaining() / 3);
            if self.call(&question).confirms(1).unwrap_or(false) {
                self.note_mode(false, false);
                return Ok(false);
            }
        }
        if is_taken() {
            return Err(DeviceError::stopped());
        }
        call.switch(1, true)?;
        Ok(true)
    }
}

impl Call<'_> {
    /// A gesture is a user setting, even when it enables an event. Compare and verify in the same turn.
    pub fn edit_tilt(&mut self, product: u16, address: u16, expected: u8, wanted: u8) -> DeviceResult<()> {
        let valid = |value: u8| match address {
            0xb7..=0xba => (10..=80).contains(&value) && value.is_multiple_of(10),
            0xbb..=0xbf => value <= 1,
            _ => false,
        };
        if !self.wire.supports_tilt(product) || !valid(expected) || !valid(wanted) {
            return Err(DeviceError::not_allowed("Choose a supported mouse gesture setting."));
        }
        let _turn = self.acquire()?;
        let invalid = || DeviceError::bad_reply("The mouse did not confirm its gesture setting.");
        let property = Property::<1>::kept(address)?;
        let [current] = self.read_property(property)?;
        if current == wanted {
            return Ok(());
        }
        if current != expected {
            return Err(invalid());
        }
        let [lo, hi] = address.to_le_bytes();
        self.write_once(&[1, lo, hi, wanted])?;
        if self.read_property(property)? != [wanted] {
            return Err(invalid());
        }
        Ok(())
    }

    fn read_property<const N: usize>(&self, prop: Property<N>) -> DeviceResult<[u8; N]> {
        let [lo, hi] = prop.id.to_le_bytes();
        let check = if prop.id == 3 { Check::Mode } else { Check::One };
        let reply = self.wire.exchange(&[2, lo, hi], false, true, check, &self.limit)?;
        reply.get(..N).and_then(|p| p.try_into().ok()).ok_or_else(|| DeviceError::bad_reply("The device returned an incomplete property."))
    }
    pub fn property<const N: usize>(&mut self, prop: Property<N>) -> DeviceResult<[u8; N]> {
        let _turn = self.acquire()?;
        self.read_property(prop)
    }
    /// Only for a changed user option. Compare under the same lock and never retry the write.
    pub fn set_kept<const N: usize>(&mut self, prop: Property<N>, value: [u8; N]) -> DeviceResult<bool> {
        if prop.class != Some(WriteClass::Kept) || (prop.id == 0xd4 && !matches!(value.as_slice(), [0] | [2])) {
            return Err(DeviceError::not_allowed("This property cannot be changed."));
        }
        let _turn = self.acquire()?;
        if self.read_property(prop)? == value {
            return Ok(false);
        }
        let mut bytes = vec![1];
        bytes.extend(prop.id.to_le_bytes());
        bytes.extend(value);
        self.write_once(&bytes)?;
        Ok(true)
    }
    pub fn firmware(&mut self) -> DeviceResult<[u8; 4]> {
        self.property(Property::FIRMWARE)
    }

    pub fn mode(&mut self) -> DeviceResult<DeviceMode> {
        let _turn = self.acquire()?;
        let mode = match self.read_property(Property::MODE)? {
            [1] => DeviceMode::Onboard,
            [2] => DeviceMode::Software,
            _ => return Err(DeviceError::bad_reply("The device reported an unknown mode.")),
        };
        self.wire.note_mode(mode == DeviceMode::Software, false);
        Ok(mode)
    }
    pub fn set_mode(&mut self, mode: DeviceMode) -> DeviceResult<()> {
        let _turn = self.acquire()?;
        self.switch(
            match mode {
                DeviceMode::Onboard => 1,
                DeviceMode::Software => 2,
            },
            true,
        )
    }
    pub fn software(&mut self, mode: SoftwareMode) -> DeviceResult<()> {
        let _turn = self.acquire()?;
        self.switch(mode as u8, true)
    }
    /// Shared jobs budget their own attempts, including both confirmations.
    pub(super) fn hand_back_once(&mut self) -> DeviceResult<()> {
        let _turn = self.acquire()?;
        self.switch(1, false)
    }
    fn switch(&self, value: u8, retry: bool) -> DeviceResult<()> {
        // Even a lost ack can mean the open files have been reset.
        self.wire.note_mode(false, true);
        self.wire.exchange(&[1, 3, 0, value], false, retry, Check::One, &self.limit)?;
        if !self.confirms(value)? {
            return Err(DeviceError::bad_reply("The device did not confirm the mode change."));
        }
        self.wire.note_mode(value != 1, false);
        Ok(())
    }
    fn confirms(&self, value: u8) -> DeviceResult<bool> {
        Ok(self.read_property(Property::MODE)? == [value] && self.read_property(Property::MODE)? == [value])
    }
}
