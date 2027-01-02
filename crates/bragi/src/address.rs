// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{cc/cc,lsh/lsh,slipstream/slipstream,slipstreamV2/slipstreamV2,
// vanguard96/vanguard96,virtuosoWU/virtuosoWU}.go, transfer and getDeviceFirmware (GPL-3.0-or-later).
use nocue_core::device::{DeviceError, DeviceResult};

/// Addresses are the number of the target, without the request flag. Zero addresses the device itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrapping {
    V1(u8),
    Link(u8),
    Session { target: u8, session: u8 },
    ReportId(u8),
}

impl Wrapping {
    pub(super) fn check(self) -> DeviceResult<()> {
        match self {
            Self::V1(0..=7) | Self::ReportId(0..=1) | Self::Link(0..=25) | Self::Session { target: 0..=7, session: 0..=2 } => Ok(()),
            _ => Err(DeviceError::not_allowed("This device address is out of range.")),
        }
    }

    pub(super) fn prefix_len(self) -> usize {
        match self {
            Self::V1(_) | Self::ReportId(_) => 2,
            Self::Link(_) => 3,
            Self::Session { .. } => 4,
        }
    }

    pub(super) fn request(self, size: usize, command: &[u8]) -> DeviceResult<Vec<u8>> {
        let mut bytes = match self {
            Self::V1(n) => vec![0, 8 | n],
            Self::Link(n) => vec![0, n, 1],
            Self::Session { target, session } => vec![0, target, 1, session],
            Self::ReportId(n) => vec![2, 8 | n],
        };
        if command.len() > size.saturating_sub(bytes.len()) {
            return Err(DeviceError::not_allowed("The command is too long for the device."));
        }
        bytes.extend(command);
        bytes.resize(size, 0);
        Ok(bytes)
    }

    /// Returns the command, status and data for this address. A Windows report id is always present.
    /// The echo position for Link follows lsh.go getLedDeviceTypes (payload[2] == 08).
    /// A reply can clear the request flag. The target and session still have to match exactly.
    pub fn reply(self, bytes: &[u8]) -> Option<&[u8]> {
        let matches = match self {
            Self::V1(n) => bytes.starts_with(&[0, n]),
            Self::Link(n) => matches!(bytes, [0, address, 0 | 1, ..] if *address == n),
            Self::Session { target, session } => {
                matches!(bytes, [0, address, 0 | 1, number, ..] if *address == target && *number == session)
            }
            Self::ReportId(n) => bytes.starts_with(&[1, n]),
        };
        bytes.get(self.prefix_len()..).filter(|r| matches && r.len() >= 2)
    }

    pub fn is_control(self, bytes: &[u8]) -> bool {
        self.reply(bytes).is_some_and(|r| matches!(r[0], 5..=9 | 0x0d))
    }
}
