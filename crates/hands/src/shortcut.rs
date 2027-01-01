// SPDX-License-Identifier: GPL-3.0-or-later
//! Text shared by the desktop editor and the offline keyboard library.
use nocue_core::key::Press;

use crate::{Job, MAX_STEPS, Play, Step};

// Physical USB keyboard positions, restricted to keys the editor can round trip.
fn names() -> impl Iterator<Item = (&'static str, Press)> {
    let ranges = [
        (4u8, "A B C D E F G H I J K L M N O P Q R S T U V W X Y Z 1 2 3 4 5 6 7 8 9 0 Enter Esc Backspace Tab Space"),
        (45, "Minus Equals LBracket RBracket Backslash"),
        (51, "Semicolon Quote Backquote Comma Period Slash"),
        (58, "F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12"),
        (73, "Insert Home PageUp Delete End PageDown Right Left Down Up"),
        (104, "F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24"),
        (224, "Ctrl Shift Alt Win RCtrl RShift RAlt RWin"),
    ];
    ranges.into_iter().flat_map(|(start, names)| names.split_ascii_whitespace().zip(start..=u8::MAX).map(|(s, n)| (s, Press::Key(n))))
}

fn key(text: &str) -> Result<Press, &'static str> {
    names()
        .find(|(name, _)| name.eq_ignore_ascii_case(text.trim()))
        .map(|(_, key)| key)
        .ok_or("Choose a key, a pause like 200ms or a move like Move 20 -5.")
}

fn playback(text: &str) -> Result<Play, &'static str> {
    match text.trim().to_ascii_lowercase().as_str() {
        "once" => Ok(Play::Once),
        "hold" => Ok(Play::WhileHeld),
        "toggle" => Ok(Play::UntilPressedAgain),
        other => other
            .strip_suffix('x')
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse().ok())
            .map(Play::Repeat)
            .ok_or("Start with once:, hold:, toggle: or a count like 3x:."),
    }
}

fn step(text: &str) -> Result<Step, &'static str> {
    let lower = text.to_ascii_lowercase();
    if let Some(ms) = lower.strip_suffix("ms") {
        return ms
            .trim()
            .parse()
            .ok()
            .filter(|_| !ms.starts_with('+'))
            .map(Step::Pause)
            .ok_or("Enter a pause in milliseconds, like 200ms.");
    }
    let mut words = lower.split_ascii_whitespace();
    match (words.next(), words.next(), words.next(), words.next()) {
        (Some("down"), Some(k), None, _) if !k.contains('+') => return Ok(Step::Down(key(k)?)),
        (Some("up"), Some(k), None, _) if !k.contains('+') => return Ok(Step::Up(key(k)?)),
        (Some("move"), Some(x), Some(y), None) => {
            let amount = |n: &str| n.parse().map_err(|_| "Use two whole numbers, like Move 20 -5.");
            return Ok(Step::Move { x: amount(x)?, y: amount(y)? });
        }
        _ => {}
    }
    let keys = text.split('+').map(key).collect::<Result<Vec<_>, _>>()?;
    Ok(match keys.as_slice() {
        [key] => Step::Press(*key),
        _ => Step::Combination(keys),
    })
}

/// A bare key or chord stays down with its trigger. An explicit mode always
/// makes a macro, even for just one step.
pub fn parse_shortcut(text: &str) -> Result<Job, &'static str> {
    if text.len() > 4096 {
        return Err("Use a shorter sequence.");
    }
    let (mode, text) = match text.split_once(':') {
        Some((prefix, rest)) => (Some(playback(prefix)?), rest),
        None => (None, text),
    };
    let steps = text.split(',').take(MAX_STEPS + 1).map(|s| step(s.trim())).collect::<Result<Vec<_>, _>>()?;
    if steps.iter().all(|s| matches!(s, Step::Pause(_))) {
        return Err("Add at least one key or mouse movement.");
    }
    let job = match (mode, steps.as_slice()) {
        (None, [Step::Press(key)]) => Job::Press(*key),
        (None, [Step::Combination(keys)]) => Job::Combination(keys.clone()),
        _ => Job::Macro { steps, play: mode.unwrap_or(Play::Once) },
    };
    job.validate()?;
    if describe_shortcut(&job).is_none_or(|text| text.len() > 4096) {
        return Err("Shorten the formatted sequence to 4096 characters.");
    }
    Ok(job)
}

/// Never display a lossy approximation of a job the editor cannot represent.
pub fn describe_shortcut(job: &Job) -> Option<String> {
    let key = |k: &Press| names().find(|(_, p)| p == k).map(|a| a.0);
    let chord = |keys: &[Press]| Some(keys.iter().map(key).collect::<Option<Vec<_>>>()?.join("+"));
    match job {
        Job::Press(k) => chord(&[*k]),
        Job::Combination(keys) if keys.len() > 1 => chord(keys),
        Job::Macro { steps, play } => {
            let prefix = match play {
                Play::Once if matches!(steps.as_slice(), [Step::Press(_) | Step::Combination(_)]) => "once: ".into(),
                Play::Once => String::new(),
                Play::Repeat(n) => format!("{n}x: "),
                Play::WhileHeld => "hold: ".into(),
                Play::UntilPressedAgain => "toggle: ".into(),
            };
            let parts = steps
                .iter()
                .map(|step| match step {
                    Step::Press(k) => chord(&[*k]),
                    Step::Combination(keys) if keys.len() > 1 => chord(keys),
                    Step::Pause(ms) => Some(format!("{ms}ms")),
                    Step::Down(k) => Some(format!("Down {}", key(k)?)),
                    Step::Up(k) => Some(format!("Up {}", key(k)?)),
                    Step::Move { x, y } => Some(format!("Move {x} {y}")),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            Some(prefix + &parts.join(", "))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_and_sequences_round_trip() {
        for (name, press) in names() {
            assert!(parse_shortcut(name).ok() == Some(Job::Press(press)), "{name}");
        }
        for text in [
            "ctrl + shift + s",
            "Ctrl+C, 200MS, ctrl+v",
            "Alt+Tab",
            "0",
            "F12",
            "Win+Left",
            "once: Shift+A",
            "3x: Down Ctrl, 20ms, Move 12 -3, RShift, Up Ctrl",
            "hold: 0",
            "toggle: Move 0 -1",
            "Down, Up, Down Down, Up Down",
            "Down +Left, Up +Right",
        ] {
            let job = parse_shortcut(text).expect("valid keys");
            assert!(parse_shortcut(&describe_shortcut(&job).expect("editable")).ok() == Some(job), "{text}");
        }
        assert!(matches!(parse_shortcut("once: A"), Ok(Job::Macro { play: Play::Once, .. })));
        assert!(matches!(parse_shortcut("A"), Ok(Job::Press(Press::Key(4)))));
        for invalid in [
            "",
            "20ms",
            "Shift+shift",
            "Ctrl++S",
            "F25",
            "a, 60001ms",
            "Alt,",
            "Alt+, B",
            "cmd.exe",
            "Move -32768 1",
            "Move 1",
            "Move 1 -1 1",
            "Move 0 0",
            "0x: A",
            "101x: A",
            "6x: A, 60000ms",
            "hold: 3x: A",
            "Down A, Down A",
            "Up A",
            "Win+L",
            "Down Ctrl, Alt+Delete",
            "RAlt+RCtrl+Delete",
        ] {
            assert!(parse_shortcut(invalid).is_err(), "{invalid}");
        }
        assert!(parse_shortcut(&("a,".repeat(256) + "a")).is_err());
    }
}
