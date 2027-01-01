// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB Documentation/OpenRGBSDK.md and RGBControllerAPI.md (GPL-2.0-or-later).
// Protocol 5 has two additional software modes. Older clients, including
// the noCUE game adapter, expect exactly one Direct mode.
use super::{string, word};
use nocue_core::color::Rgb;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Mode {
    #[default]
    Direct,
    Static,
    Saved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Modes {
    pub active: Mode,
    pub color: Rgb,
    pub brightness: u8,
}

impl Default for Modes {
    fn default() -> Self {
        Self { active: Mode::Direct, color: Rgb::WHITE, brightness: 100 }
    }
}

impl Modes {
    pub fn describe(self, out: &mut Vec<u8>, version: u32) {
        let extended = version >= 5;
        out.extend((if extended { 3u16 } else { 1 }).to_le_bytes());
        out.extend((if extended { self.active as u32 } else { 0 }).to_le_bytes());
        self.mode(out, version, Mode::Direct);
        if extended {
            self.mode(out, version, Mode::Static);
            self.mode(out, version, Mode::Saved);
        }
    }

    fn mode(self, out: &mut Vec<u8>, version: u32, mode: Mode) {
        let (name, flags, color_mode) = match mode {
            Mode::Direct => ("Direct", 1u32 << 5, 1u32),
            Mode::Static => ("Static", (1 << 6) | (1 << 4), 2),
            Mode::Saved => ("Saved", 0, 0),
        };
        let colors = u32::from(mode == Mode::Static);
        string(out, name);
        for n in [mode as u32, flags, 0, 0] {
            out.extend(n.to_le_bytes());
        }
        if version >= 3 {
            out.extend(0u32.to_le_bytes());
            out.extend((colors * 100).to_le_bytes());
        }
        for n in [colors, colors, 0] {
            out.extend(n.to_le_bytes());
        }
        if version >= 3 {
            out.extend((colors * u32::from(self.brightness)).to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        out.extend(color_mode.to_le_bytes());
        out.extend((colors as u16).to_le_bytes());
        if mode == Mode::Static {
            out.extend([self.color.r, self.color.g, self.color.b, 0]);
        }
    }

    pub fn update(self, data: &[u8]) -> Option<Self> {
        if word(data)? as usize != data.len() {
            return None;
        }
        let active = match word(data.get(4..)?)? {
            0 => Mode::Direct,
            1 => Mode::Static,
            2 => Mode::Saved,
            _ => return None,
        };
        let mut next = Self { active, ..self };
        let block = data.get(8..)?;
        if active == Mode::Static {
            // Fixed 7-byte "Static\0" name, then nine u32 fields before brightness.
            let brightness = word(block.get(2 + 7 + 9 * 4..)?)?;
            if brightness > 100 {
                return None;
            }
            let [.., r, g, b, _] = block else { return None };
            next.color = Rgb::new(*r, *g, *b);
            next.brightness = brightness as u8;
        }
        // Only the advertised inputs may change. Never interpret client-supplied
        // string lengths, flags, capability ranges or colour counts as instructions.
        let mut expected = Vec::new();
        next.mode(&mut expected, 5, active);
        if active == Mode::Static {
            *expected.last_mut()? = *block.last()?; // unused high byte of RGBx
        }
        (block == expected).then_some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_packets_require_one_complete_advertised_mode() {
        for active in [Mode::Direct, Mode::Static, Mode::Saved] {
            let mut packet = vec![0; 4];
            packet.extend((active as u32).to_le_bytes());
            let desired = Modes { active, brightness: 37, color: Rgb::new(10, 20, 30) };
            desired.mode(&mut packet, 5, active);
            let size = packet.len() as u32;
            packet[..4].copy_from_slice(&size.to_le_bytes());
            let before = Modes::default();
            let after = before.update(&packet).unwrap();
            assert_eq!(after.active, active);
            if active == Mode::Static {
                assert_eq!(after, desired);
                let mut invalid = packet.clone();
                invalid[53] = 101;
                assert_eq!(before.update(&invalid), None);
            }
            for end in 8..packet.len() {
                let mut truncated = packet[..end].to_vec();
                truncated[..4].copy_from_slice(&(end as u32).to_le_bytes());
                assert!(before.update(&truncated).is_none());
            }
            for offset in [0, 4, 8, 10, 18] {
                let mut invalid = packet.clone();
                invalid[offset] ^= 0x80;
                assert_eq!(before.update(&invalid), None);
            }
        }
    }
}
