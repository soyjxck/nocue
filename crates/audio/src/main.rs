// SPDX-License-Identifier: GPL-3.0-or-later
//! Single-output EQ and filtered playback routing for Windows.
#![deny(unsafe_code)]
#[allow(unsafe_code)]
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod processor;
#[cfg(windows)]
mod system;
#[cfg(windows)]
use nocue_headset::equalizer::{Equalizer, MAX_PRESET_BYTES, Preset};
#[cfg(windows)]
use processor::Processor;
#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::io::{self, IsTerminal, Read, Write};
#[cfg(windows)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(windows)]
const DIALOGUE: &str = include_str!("../../../integrations/audio/noCUE-Dialogue.txt");
#[cfg(windows)]
const HELP: &str = "nocue-audio --system [PRESET.txt]   One output with Equalizer APO\n\
    nocue-audio --system-status         Check the managed section of config.txt\n\
    nocue-audio --system-off            Remove only the noCUE filters\n\
    nocue-audio --driver-status         Inspect a playback driver's own EQ\n\
    nocue-audio --driver [PRESET.txt]   Temporarily adjust a supported stereo driver EQ\n\
    nocue-audio --route [PRESET.txt]    Play an EQ copy on a second output\n\
    nocue-audio --list                  List active playback devices\n\
    Run without arguments for the menu. Use a preset saved with Keep channel layout.\n\
    The default is Dialogue. A preset filename alone still starts the two-output route.";

#[cfg(windows)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub default: bool,
}

// Device names come from drivers. Keep each choice on one line in the console.
#[cfg(windows)]
fn label(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| match c {
            '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '?',
            c if c.is_control() => '?',
            c => c,
        })
        .collect()
}

#[cfg(windows)]
fn choose<'a>(devices: &'a [Endpoint], input: &str) -> Result<Option<&'a Endpoint>, String> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    let selected = input
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|index| devices.get(index))
        .ok_or("Choose a number from the list.")?;
    let key = label(&selected.name).to_lowercase();
    if key.is_empty()
        || selected.id.is_empty()
        || devices.iter().filter(|d| d.id == selected.id || label(&d.name).to_lowercase() == key).count() != 1
    {
        return Err("Give each playback device a unique name in Windows Sound settings first.".into());
    }
    Ok(Some(selected))
}

#[cfg(windows)]
fn prompt(text: &str) -> Result<String, String> {
    print!("{text} ");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(line)
}

#[cfg(windows)]
fn route(devices: &[Endpoint], mut ask: impl FnMut(&str) -> Result<String, String>) -> Result<Option<(&str, &str)>, String> {
    let Some(source) = choose(devices, &ask("Source number (blank cancels):")?)? else { return Ok(None) };
    let Some(target) = choose(devices, &ask("Headset or second output number:")?)? else { return Ok(None) };
    if source.id == target.id {
        return Err("Choose two different outputs.".into());
    }
    println!("All shared playback from {} will also play on {}.", label(&source.name), label(&target.name));
    println!(
        "Turn the headset volume down first. Avoid any route back to the source.\n\
        The original output keeps playing. Use a spare output with its speakers switched off.\n\
        No microphone, recording to disk or Windows settings changes."
    );
    Ok((ask("Type PLAY to listen or press Enter to cancel:")?.trim() == "PLAY").then_some((source.id.as_str(), target.id.as_str())))
}

#[derive(Debug, PartialEq)]
#[cfg(windows)]
enum Mode {
    Driver,
    DriverStatus,
    System,
    Status,
    Off,
    Route,
    List,
    Help,
}

#[cfg(windows)]
fn parse(args: &[OsString]) -> Result<(Mode, Option<&OsString>), String> {
    let Some(first) = args.first() else { return Err(HELP.into()) };
    let (mode, path) = match first.to_str() {
        Some("--driver") => (Mode::Driver, args.get(1)),
        Some("--driver-status") => (Mode::DriverStatus, None),
        Some("--system") => (Mode::System, args.get(1)),
        Some("--route") => (Mode::Route, args.get(1)),
        Some("--system-status") => (Mode::Status, None),
        Some("--system-off") => (Mode::Off, None),
        Some("--list") => (Mode::List, None),
        Some("--help" | "-h") => (Mode::Help, None),
        _ if args.len() == 1 && !first.to_string_lossy().starts_with('-') => return Ok((Mode::Route, Some(first))),
        _ => return Err(HELP.into()),
    };
    if args.len() != 1 + usize::from(path.is_some()) || path.is_some_and(|p| p.to_string_lossy().starts_with('-')) {
        return Err(HELP.into());
    }
    Ok((mode, path))
}

#[cfg(windows)]
fn menu() -> Result<Vec<OsString>, String> {
    println!(
        "noCUE Audio\n1  Apply EQ to one output with Equalizer APO\n2  Check the Equalizer APO configuration\n\
        3  Remove noCUE filters from Equalizer APO\n4  Play a filtered copy on a second output\n\
        5  Inspect this device's driver EQ\n6  Try a temporary driver EQ"
    );
    let mode = match prompt("Choose a number or press Enter to cancel:")?.trim() {
        "1" => "--system",
        "2" => "--system-status",
        "3" => "--system-off",
        "4" => "--route",
        "5" => "--driver-status",
        "6" => "--driver",
        "" => return Ok(Vec::new()),
        _ => return Err("Choose a number from the menu.".into()),
    };
    let mut args = vec![OsString::from(mode)];
    if matches!(mode, "--system" | "--route" | "--driver") {
        let line = prompt("Preset .txt file (press Enter for Dialogue):")?;
        let path = line.trim().trim_matches('"');
        if !path.is_empty() {
            args.push(path.into());
        }
    }
    Ok(args)
}

#[cfg(windows)]
fn driver(device: &Endpoint, profile: Preset<'_>, listening: &mut bool) -> Result<(), String> {
    use std::{sync::mpsc, time::Duration};
    let guard = native::ConsoleGuard::register()?;
    let changed = native::driver_eq::run(
        &device.id,
        profile.attenuated_bands(),
        |preview| {
            println!("{}\n{preview}", label(&device.name));
            println!("This changes the device EQ for all playback. Turn down the volume and close other sound tools.");
            println!("Press Enter to restore the EQ before signing out or shutting down.");
            println!("Unplugging, force-quitting or a forced shutdown can leave the EQ changed.");
            Ok(prompt("Type APPLY to continue or press Enter to cancel:")?.trim() == "APPLY" && guard.begin())
        },
        || {
            println!("Driver EQ is active. Press Enter to restore the original settings.");
            let (sender, receiver) = mpsc::channel();
            std::thread::Builder::new()
                .spawn(move || {
                    let _ = io::stdin().read_line(&mut String::new());
                    let _ = sender.send(());
                })
                .map_err(|e| e.to_string())?;
            *listening = true;
            while !guard.cancelled() {
                if !matches!(receiver.recv_timeout(Duration::from_millis(60)), Err(mpsc::RecvTimeoutError::Timeout)) {
                    *listening = false;
                    break;
                }
            }
            Ok(())
        },
    )?;
    if changed {
        println!("Original driver EQ restored and checked.")
    }
    Ok(())
}

#[cfg(windows)]
fn run(listening: &mut bool) -> Result<(), String> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let terminal = io::stdin().is_terminal() && io::stdout().is_terminal();
    if args.is_empty() && terminal {
        args = menu()?;
        if args.is_empty() {
            return Ok(());
        }
    }
    let (mode, path) = parse(&args)?;
    match mode {
        Mode::Help => {
            println!("{HELP}");
            return Ok(());
        }
        Mode::Status => return system::run(system::Action::Status),
        Mode::List => {}
        _ if !terminal => return Err("Open a terminal to choose and confirm the output.".into()),
        Mode::Off => return system::run(system::Action::Off),
        _ => {}
    }
    let mut text = String::new();
    let preset = if let Some(path) = path {
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_PRESET_BYTES as u64 + 1).read_to_string(&mut text))
            .map_err(|e| format!("Could not read the preset. {e}"))?;
        text.as_str()
    } else {
        DIALOGUE
    };
    let profile = Preset::parse(preset)?;
    let devices = native::endpoints()?;
    println!("Windows playback devices");
    for (i, device) in devices.iter().enumerate() {
        println!("  {}. {}{}", i + 1, label(&device.name), if device.default { " (default)" } else { "" });
    }
    if mode == Mode::List {
        return Ok(());
    }
    if devices.is_empty() {
        return Err("Connect a playback device and try again.".into());
    }
    if mode != Mode::DriverStatus {
        println!("Preset: {}", profile.name)
    }
    if matches!(mode, Mode::System | Mode::Driver | Mode::DriverStatus) {
        let Some(device) = choose(&devices, &prompt("Playback output number (blank cancels):")?)? else { return Ok(()) };
        if mode == Mode::DriverStatus {
            println!("{}", native::driver_eq::status(&device.id)?);
            return Ok(());
        }
        if mode == Mode::Driver {
            return driver(device, profile, listening);
        }
        return system::run(system::Action::Apply(device, preset));
    }
    if devices.len() < 2 {
        return Err("Connect a second playback device and try again.".into());
    }
    let eq = Equalizer::from_preset(processor::RATE, preset)?;
    let Some((source, target)) = route(&devices, prompt)? else { return Ok(()) };
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    println!("Press Enter to stop.");
    // A disconnected endpoint can end this console process without waiting for input.
    std::thread::Builder::new()
        .spawn(move || {
            let _ = io::stdin().read_line(&mut String::new());
            signal.store(true, Ordering::Release);
        })
        .map_err(|e| e.to_string())?;
    *listening = true;
    let mut processor = Processor::new(eq);
    native::run(source, target, &mut processor, &stop)?;
    println!("Stopped. Audio resynchronizations: {}", processor.resyncs);
    Ok(())
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let mut listening = false;
    let result = run(&mut listening);
    if let Err(error) = &result {
        eprintln!("{error}");
    }
    if !listening && io::stdin().is_terminal() && io::stdout().is_terminal() && std::env::args_os().len() == 1 {
        let _ = prompt("Press Enter to close.");
    }
    if result.is_err() { std::process::ExitCode::FAILURE } else { std::process::ExitCode::SUCCESS }
}

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;

    fn outputs() -> [Endpoint; 2] {
        ["Monitor", "Headset"].map(|s| Endpoint { id: format!("id-{s}"), name: s.into(), default: false })
    }

    #[test]
    fn one_output_never_falls_back_to_a_two_output_route() {
        let args = ["--system", "my preset.txt"].map(OsString::from);
        assert_eq!(parse(&["--driver".into()]).unwrap(), (Mode::Driver, None));
        assert_eq!(parse(&["--driver-status".into()]).unwrap(), (Mode::DriverStatus, None));
        assert!(parse(&["--driver-status".into(), "file".into()]).is_err());
        assert_eq!(parse(&args).unwrap(), (Mode::System, args.get(1)));
        assert_eq!(parse(&args[1..]).unwrap(), (Mode::Route, args.get(1)));
        for bad in [["--system", "--list"], ["--system-off", "extra"], ["--route", "--system"], ["--list", "file"]] {
            assert!(parse(&bad.map(OsString::from)).is_err());
        }
        assert!(parse(&["--unsupported".into()]).is_err());
    }

    #[test]
    fn routing_requires_two_distinct_choices_and_exact_confirmation() {
        let devices = outputs();
        let pick = |input: &[&str]| {
            let mut answers = input.iter();
            route(&devices, |_| Ok(answers.next().unwrap().to_string()))
        };
        assert_eq!(pick(&["1", "2", "PLAY\n"]).unwrap(), Some(("id-Monitor", "id-Headset")));
        assert!(pick(&["2", "2"]).is_err());
        assert!(pick(&["0"]).is_err());
        assert!(pick(&["1", "3"]).is_err());
        for cancel in [&[""][..], &["1", ""], &["1", "2", "play"]] {
            assert_eq!(pick(cancel).unwrap(), None);
        }
    }

    #[test]
    fn unsafe_names_and_ambiguous_outputs() {
        assert_eq!(label("X\n\u{1b}[2J\u{202e}"), "X??[2J?");
        let mut devices = outputs();
        devices[1].name = "MONITOR ".into();
        assert!(choose(&devices, "1").is_err());
        devices[1].name = "Headset".into();
        devices[1].id = devices[0].id.clone();
        assert!(choose(&devices, "2").is_err());
    }

    #[test]
    fn bundled_preset_is_valid_for_stereo_streaming() {
        assert!(Equalizer::from_preset(processor::RATE, DIALOGUE).is_ok());
    }
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), String> {
    Err("This Windows utility is unavailable on Linux.".into())
}
