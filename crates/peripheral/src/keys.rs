// SPDX-License-Identifier: GPL-3.0-or-later
// The maps are ported from OpenLinkHub, src/devices/{m75WU,k70core,vanguard96,k65rm}/*.go (setupKeyAssignment), by Nikola Jurkovic,
// GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
//! What the keys and buttons are called, and who handles them.
use std::collections::BTreeSet;

use nocue_core::{
    device::Place,
    key::{KeyInfo, Press},
};

use crate::{
    board::ISO_KEYS,
    model::{Body, Button, Dial, Job, Key, KeyMap, Keyboard, MapKind, Model, Mouse},
};

pub(crate) const FN: u8 = 122;

/// Something that can report, and what it did before.
pub(crate) struct Slot {
    pub key: Key,
    pub job: Option<Job>,
}

/// All keys that can report. **A key that types is not among them.** `places` is where the lights of the keys are.
pub(crate) fn slots(model: &Model, places: &[(u8, Place)]) -> (Vec<KeyInfo>, Vec<Slot>) {
    let mut slots = Vec::new();
    let mut names = Vec::new();
    match &model.body {
        Body::Mat(_) => {}
        Body::Mouse(mouse) => {
            for (number, button) in (0u8..).zip(mouse.buttons).filter(|(_, button)| **button != Button::Left) {
                slots.push(Slot { key: Key::Alone(number), job: button.job() });
                names.push(button_name(*button));
            }
        }
        Body::Keyboard(keyboard) => {
            let jobs = keyboard.jobs.iter().map(|&(key, job)| Slot { key, job: Some(job) });
            slots.extend(jobs);
            slots.extend(keyboard.specials.iter().map(|&number| Slot { key: Key::Alone(number), job: None }));
            if keyboard.dial != Dial::None {
                slots.push(Slot { key: Key::DialLeft, job: Some(Job::Press(Press::VolumeDown)) });
                slots.push(Slot { key: Key::DialRight, job: Some(Job::Press(Press::VolumeUp)) });
            }
            if let Dial::TurnsAndClicks(number) = keyboard.dial {
                slots.push(Slot { key: Key::Alone(number), job: Some(Job::Press(Press::Mute)) });
            }
            slots.sort_by_key(|slot| slot.key);
            names = slots.iter().map(|slot| key_name(keyboard, slot.key)).collect();
        }
    }
    let info = |(slot, (id, name)): (&Slot, (String, String))| KeyInfo {
        id,
        name,
        usual: if let Some(Job::Press(press)) = slot.job { Some(press) } else { None },
        is_dial: matches!(slot.key, Key::DialLeft | Key::DialRight),
        place: match slot.key {
            Key::Alone(number) | Key::WithFn(number) => places.iter().find(|(light, _)| *light == number).map(|(_, place)| *place),
            Key::DialLeft | Key::DialRight | Key::Tilt(_) => None,
        },
    };
    (slots.iter().zip(names).map(info).collect(), slots)
}

fn button_name(button: Button) -> (String, String) {
    let (id, name) = match button {
        Button::Left => ("left", "Left button"),
        Button::Right => ("right", "Right button"),
        Button::Middle => ("middle", "Wheel button"),
        Button::Forward => ("forward", "Forward button"),
        Button::Back => ("back", "Back button"),
        Button::LeftForward => ("left.forward", "Forward button on the left"),
        Button::LeftBack => ("left.back", "Back button on the left"),
        Button::RightForward => ("right.forward", "Forward button on the right"),
        Button::RightBack => ("right.back", "Back button on the right"),
        Button::WheelLeft => ("wheel.left", "Wheel to the left"),
        Button::WheelRight => ("wheel.right", "Wheel to the right"),
        Button::Dpi => ("dpi", "DPI button"),
        Button::DpiUp => ("dpi.up", "DPI up"),
        Button::DpiDown => ("dpi.down", "DPI down"),
        Button::Sniper => ("sniper", "Sniper button"),
        Button::Profile => ("profile", "Profile button"),
        Button::ProfileUp => ("profile.up", "Next profile"),
        Button::ProfileDown => ("profile.down", "Previous profile"),
        Button::Extra => ("extra", "Extra button"),
        Button::StreamDeck => ("stream.deck", "Stream Deck button"),
        Button::Side(number) => return (format!("side{number}"), format!("Side button {number}")),
    };
    (id.into(), name.into())
}

fn key_name(keyboard: &Keyboard, key: Key) -> (String, String) {
    let is_dial = |number| matches!(keyboard.dial, Dial::TurnsAndClicks(click) if click == number);
    let (id, name) = match key {
        Key::Tilt(direction) => direction.key(),
        Key::DialLeft => ("dial.left", "Dial to the left"),
        Key::DialRight => ("dial.right", "Dial to the right"),
        Key::Alone(number) if is_dial(number) => ("dial.press", "Press on the dial"),
        Key::Alone(number) if let Some(&(_, id, name)) = keyboard.names.iter().find(|(renamed, ..)| *renamed == number) => (id, name),
        Key::Alone(0 | 114) => ("lock", "Windows lock key"),
        Key::Alone(102) => ("mute", "Mute key"),
        Key::Alone(103) => ("volume.up", "Volume up"),
        Key::Alone(104) => ("volume.down", "Volume down"),
        Key::Alone(113) => ("brightness", "Brightness key"),
        Key::Alone(123) => ("stop", "Stop key"),
        Key::Alone(124) => ("play", "Play key"),
        Key::Alone(125) => ("next", "Next track key"),
        Key::Alone(126) => ("previous", "Previous track key"),
        Key::Alone(127) => ("record", "Macro recording key"),
        Key::Alone(128) => ("profile", "Profile key"),
        Key::Alone(129) => ("logo", "Logo key"),
        Key::Alone(130) => ("game", "Game mode key"),
        Key::Alone(number @ 131..=136) => return (format!("g{}", number - 130), format!("G{}", number - 130)),
        Key::Alone(number) => return (format!("key{number}"), format!("Key {number}")),
        Key::WithFn(number) => {
            let (id, name) = match number {
                15 => ("l", "L"),
                16 => ("m", "M"),
                17 => ("n", "N"),
                27 => ("x", "X"),
                55 => ("period", "."),
                56 => ("slash", "/"),
                58..=69 => return (format!("fn+f{}", number - 57), format!("Fn + F{}", number - 57)),
                79 => ("right", "right arrow"),
                80 => ("left", "left arrow"),
                81 => ("down", "down arrow"),
                82 => ("up", "up arrow"),
                108 => ("windows", "Windows key"),
                _ => return (format!("fn+{number}"), format!("Fn + key {number}")),
            };
            return (format!("fn+{id}"), format!("Fn + {name}"));
        }
    };
    (id.into(), name.into())
}

/// The byte for a key that the device handles alone, and the one for a key that the program handles.
fn bytes_of(mouse: &Mouse) -> impl Iterator<Item = (Key, u8)> {
    let byte = |button: &Button| u8::from(!matches!(button.job(), Some(Job::Press(_))) && *button != Button::Sniper);
    (0u8..).zip(mouse.buttons).map(move |(number, button)| (Key::Alone(number), byte(button)))
}

/// Who handles what in software mode, one byte for each key. `taken` are the ones that the user has given another job.
pub(crate) fn map(model: &Model, taken: &BTreeSet<Key>) -> Option<Vec<u8>> {
    match &model.body {
        Body::Mat(_) => None,
        Body::Mouse(mouse) => Some(bytes_of(mouse).map(|(key, byte)| if taken.contains(&key) { 0 } else { byte }).collect()),
        Body::Keyboard(keyboard) => Some((0..keyboard.map.len).map(|number| key_byte(keyboard, number, taken)).collect()),
    }
}

/// The key alone, and together with Fn.
const ALONE: u8 = 0x01;
const WITH_FN: u8 = 0x02;

fn key_byte(keyboard: &Keyboard, number: u8, taken: &BTreeSet<Key>) -> u8 {
    let KeyMap { kind, with_fn, renamed, .. } = keyboard.map;
    let MapKind::Layers { empty, function } = kind else {
        let is_ours = taken.contains(&Key::Alone(number)) || is_pressed_by_hand(keyboard, number);
        return u8::from(!is_ours);
    };
    // The one key that reports as 0 has another number in the map.
    let has_job = number != 0 && keyboard.jobs.iter().any(|(key, _)| *key == Key::Alone(number));
    let is_special = has_job || keyboard.specials.contains(&number);
    // Every key that types gets this, also those that only some keyboards have. The reference forgets them where it has no map for that layout,
    // and then Shift would not work together with them.
    let normal = 0x39;
    let mut byte = match number {
        FN => function,
        105..=107 | 109..=111 => 0x3F,
        4..=101 | 108 => normal,
        _ if is_special || renamed.contains(&number) => normal,
        _ => return empty,
    };
    debug_assert!(!ISO_KEYS.contains(&number) || byte & ALONE != 0);
    if with_fn.iter().any(|&(from, to)| (from..=to).contains(&number)) {
        byte |= WITH_FN;
    }
    if taken.contains(&Key::WithFn(number)) {
        byte &= !WITH_FN;
    }
    if taken.contains(&Key::Alone(number)) || is_pressed_by_hand(keyboard, number) {
        byte &= !ALONE;
    }
    byte
}

fn is_pressed_by_hand(keyboard: &Keyboard, number: u8) -> bool {
    keyboard.jobs.iter().any(|(key, job)| *key == Key::Alone(number) && matches!(job, Job::Press(_)))
}
