// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{k55,k65rgb,k65rgbRF,k68rgb,k70rgb,k70rgbRF,k70lux,k70luxrgb,k95,k95platinum,strafergb}/<model>.go
// setupPerformance, setupKeyAssignment and triggerKeyAssignment, and database/keyboard/<model>*.json.
// src/devices/{glaivergb,m65prorgb,ironclaw,nightswordrgb,scimitarrgb,darkcorergbseWU,darkcorergbseW,...}/<model>.go
// loadKeyAssignments, backendListener and writeKeyAssignmentData (GPL-3.0-or-later).
// MK.2 assignment modes from OpenRGB CorsairPeripheralController.cpp
// SetupK55AndK95LightingControl (GPL-2.0-or-later). Profile key address 70 and
// LED 125 cross-checked against ckb-next src/gui/keymap.cpp and src/daemon/keymap.c.
use crate::{
    layout::{MACROS, Map},
    model::{Format, Keyboard, Model, MouseKind},
};
use nocue_core::{
    device::Place,
    key::{KeyInfo, Press},
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Native,
    Brightness(u8),
    Lock,
    Profile,
    ProfileDown,
    Cycle,
    Up,
    Down,
    Sniper,
    Side,
}

pub(crate) struct Binding {
    pub bit: u8,
    pub action: Action,
}

#[derive(Default)]
pub(crate) struct Bindings {
    pub info: Vec<KeyInfo>,
    pub bindings: Vec<Binding>,
    // (assignment address, default mode). Normal typing is never decoded from the reports.
    table: Vec<(u8, u8)>,
}

impl Bindings {
    pub fn new(model: Model, iso: bool, map: &Map) -> Self {
        let mut list = Self::default();
        if let Some(kb) = model.keyboard() {
            list.keyboard(kb, iso, map);
        }
        if let Format::Mouse(kind) = model.format {
            list.mouse(kind);
        }
        list
    }

    fn add(&mut self, bit: u8, id: &str, name: &str, action: Action, place: Option<Place>) {
        self.bindings.push(Binding { bit, action });
        self.info.push(KeyInfo { id: id.into(), name: name.into(), usual: None, is_dial: false, place });
    }

    fn keyboard(&mut self, kb: Keyboard, iso: bool, map: &Map) {
        use Keyboard::*;
        let place = |slot| {
            let idx = map.slots.iter().position(|x| *x == slot)?;
            map.zones.first()?.places.get(idx).copied()
        };
        let step = if matches!(kb, K55 | K95 | Platinum) { 20 } else { 33 };
        self.add(71, "brightness", "Brightness key", Action::Brightness(step), place(137));
        self.add(96, "lock", "Windows lock key", Action::Lock, place(8));
        if matches!(kb, Platinum | Mk2) {
            self.add(70, "profile", "Profile key", Action::Profile, place(125));
        }
        if matches!(kb, K55 | Platinum) {
            for i in 0..6 {
                self.add(120 + i, &format!("g{}", i + 1), &format!("G{}", i + 1), Action::Native, place(10 + 12 * i));
            }
        }
        if kb == K95 {
            // G11 follows the volume wheel, record and three mode keys in report 03.
            for (i, slot) in MACROS.into_iter().enumerate() {
                let bit = if i < 10 { 120 + i } else { 136 + i - 10 };
                self.add(bit as u8, &format!("g{}", i + 1), &format!("G{}", i + 1), Action::Native, place(slot));
            }
            for (bit, id, name, slot) in
                [(132, "mr", "Record key", 11), (133, "m1", "M1", 23), (134, "m2", "M2", 35), (135, "m3", "M3", 47)]
            {
                self.add(bit, id, name, Action::Native, place(slot));
            }
        }
        // OLH leaves media with the firmware. Assign them to the app only when explicitly requested.
        for (bit, id, name, slot) in [
            (97, "mute", "Mute key", 20),
            (98, "stop", "Stop key", 32),
            (99, "previous", "Previous track key", 44),
            (100, "play", "Play key", 56),
            (101, "next", "Next track key", 68),
            (130, "volume.up", "Volume up", 130),
            (131, "volume.down", "Volume down", 142),
        ] {
            if kb == Strafe || kb == K65 && (98..=101).contains(&bit) {
                continue;
            }
            let slot = match (kb, bit) {
                (K65, 130) => 32,
                (K65, 131) => 44,
                _ => slot,
            };
            self.add(bit, id, name, Action::Native, place(slot));
            if bit >= 130
                && matches!(kb, K70 | Lux | K95 | Rapid | Platinum | Mk2)
                && let Some(key) = self.info.last_mut()
            {
                key.is_dial = true;
            }
        }
        // Keep ordinary keys on the device. The K65 includes Fn at 146, but no keypad.
        for id in 0..=146 {
            let skip = match id {
                49 => !iso,
                63 | 65 | 66 | 83 | 85 | 111 | 144 | 145 => true,
                68 => matches!(kb, K55 | K65),
                70 => !matches!(kb, Platinum | Mk2),
                71 => matches!(kb, K70 | Rapid | Strafe),
                96 => matches!(kb, K70 | Lux | Rapid | Strafe),
                80 => iso,
                81 => !iso,
                97 | 130 | 131 => kb == Strafe,
                98..=101 => matches!(kb, K65 | Strafe),
                102..=110 | 112..=119 => kb == K65,
                120..=125 => !matches!(kb, K55 | Platinum | K95),
                126..=129 | 133..=143 => kb != K95,
                132 => !matches!(kb, K55 | K95),
                146 => !matches!(kb, K55 | K65),
                _ => false,
            };
            if !skip {
                self.table.push((id, if id == 71 && !matches!(kb, K95 | Mk2) { 0xc1 } else { 0xc0 }));
            }
        }
    }

    fn mouse(&mut self, kind: MouseKind) {
        use MouseKind::*;
        let side = matches!(kind, Scimitar | ScimitarElite);
        self.table.extend(if kind == HarpoonPro { [(1, 0xc0), (3, 0xc0), (2, 0xc0)] } else { [(1, 0xc0), (2, 0xc0), (3, 0xc0)] });
        if !side {
            self.add(3, "back", "Back button", Action::Native, None);
            self.add(4, "forward", "Forward button", Action::Native, None);
        }
        if side {
            self.add(5, "profile", "Profile button", Action::Profile, None);
            self.add(6, "dpi", "DPI button", Action::Cycle, None);
            for i in 0..12 {
                self.add(8 + i, &format!("side{}", i + 1), &format!("Side button {}", i + 1), Action::Side, None);
                if let Some(key) = self.info.last_mut() {
                    key.usual = Some(Press::Key(if i < 10 { 0x1e + i } else { 0x2d + i - 10 }));
                }
            }
        } else if matches!(kind, Glaive | HarpoonPro | Ironclaw) {
            self.add(5, "dpi", "DPI button", Action::Cycle, None);
        } else {
            self.add(5, "dpi.up", "DPI up", Action::Up, None);
            self.add(6, "dpi.down", "DPI down", Action::Down, None);
        }
        if matches!(kind, M65Pro | M65Elite | Nightsword | DarkCore { .. }) {
            self.add(7, "sniper", "Sniper button", Action::Sniper, None);
        }
        // The profile buttons are in the fourth byte of the bitmap, not next to DPI.
        if matches!(kind, Ironclaw | DarkCore { .. }) {
            self.add(24, "profile", "Profile button", Action::Profile, None);
        } else if kind == Nightsword {
            self.add(24, "profile.up", "Profile up", Action::Profile, None);
            self.add(25, "profile.down", "Profile down", Action::ProfileDown, None);
        }
        for b in &self.bindings {
            let mode = if matches!(b.action, Action::Sniper | Action::Side) { 0x40 } else { 0xc0 };
            self.table.push((b.bit + 1, mode));
        }
    }

    pub fn needs_hands(&self) -> bool {
        self.info.iter().any(|k| k.usual.is_some())
    }

    pub fn packets(&self, keyboard: bool, taken: &BTreeSet<String>) -> Vec<Vec<u8>> {
        self.table
            .chunks(30)
            .map(|pairs| {
                let mut bytes = vec![7, 0x40, pairs.len() as u8, 0];
                for &(address, default) in pairs {
                    let selected =
                        self.bindings.iter().zip(&self.info).any(|(b, k)| b.bit + u8::from(!keyboard) == address && taken.contains(&k.id));
                    bytes.extend([address, if selected { 0x40 } else { default }]);
                }
                bytes
            })
            .collect()
    }

    // Only retain bits from the extra-key allow list. Never record or compare a whole typing bitmap.
    pub fn pressed(&self, report: &[u8]) -> u32 {
        let mut mask = 0;
        for (i, b) in self.bindings.iter().enumerate() {
            if report.get(1 + usize::from(b.bit / 8)).is_some_and(|v| v & (1 << (b.bit % 8)) != 0) {
                mask |= 1 << i;
            }
        }
        mask
    }
}
