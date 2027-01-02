// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(unsafe_code)]
mod commands;
mod community;
mod firmware;
mod groups;
mod mcp;
mod monitor;
mod pairing;
#[allow(unsafe_code)]
#[cfg(windows)]
mod permission;
#[cfg(target_os = "linux")]
mod permission {
    pub fn ask(_: &str, _: &crate::mcp::Cancellation) -> bool {
        false
    }
}

use commands::Access;
use monitor::{Backend, Demo, Live};
use std::{
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "noCUE command line

  nocuectl [--demo] [--json] status|diagnose|devices|channels|sensors|alerts|controls|scenes|history
  nocuectl [--demo] [--json] profiles|groups|settings|lcd|zones
  nocuectl [--demo] [--json] firmware
  nocuectl [--demo] [--json] community       (redacted readings for the local reviewer)
  nocuectl [--json] replay FILE [status|channels|sensors|devices|zones]
  nocuectl [--json] firmware PID [version]    (offline Corsair USB lookup)
  nocuectl [--demo] [--json] pairing         (receiver status)
  nocuectl [--json] pairing watch PID        (live Fn + Delete guide for 2B02, 2B0F or 2B21)
  nocuectl [--json] pairing [receiver] PID [PID [PID]]
  nocuectl [--json] pairing bluetooth PID
  nocuectl set profile|scene|effect ID
  nocuectl set brightness|speed|lcd-brightness 0..100
  nocuectl set lights|reverse|fahrenheit|lcd|lcd-clock24 on|off
  nocuectl set color \"#RRGGBB\"
  nocuectl set lcd-face gauge|dual|clock
  nocuectl set lcd-rotation 0|90|180|270
  nocuectl identify ZONE_ID
  nocuectl set zone ZONE_ID EFFECT_ID
  nocuectl clear-zone ZONE_ID
  nocuectl clear-scene
  nocuectl [--demo] mcp [--allow-control]

The default command is status. Use --json for compact machine-readable output.
Pairing with peripheral cable IDs gives offline steps unless you choose watch.
Two or three IDs check SLIPSTREAM Multipoint. No pairing command writes to a device.
The stdio MCP server offers reads by default. Every enabled MCP change also
requires Windows desktop confirmation. Linux denies MCP changes. Demo mode never opens the service.";

fn run() -> Result<(), String> {
    let mut args =
        std::env::args_os().skip(1).map(|s| s.into_string().map_err(|_| "Arguments must be valid text.")).collect::<Result<Vec<_>, _>>()?;
    let mut demo = false;
    let mut compact = false;
    while let Some(first) = args.first() {
        match first.as_str() {
            "--demo" if !demo => demo = true,
            "--json" if !compact => compact = true,
            "-h" | "--help" => {
                return written(writeln!(io::stdout(), "{HELP}"));
            }
            "--version" => {
                return written(writeln!(io::stdout(), "nocuectl {}", env!("CARGO_PKG_VERSION")));
            }
            _ => break,
        }
        args.remove(0);
    }
    if let [action, tail @ ..] = args.as_slice()
        && action == "replay"
    {
        if demo {
            return Err("Replay already uses offline data. Omit --demo.".into());
        }
        return output(community::replay(tail)?, compact);
    }
    let mut backend: Box<dyn Backend + Send> = if demo { Box::<Demo>::default() } else { Box::<Live>::default() };
    #[cfg(debug_assertions)]
    if !demo && args.first().is_some_and(|a| a == "--simulated") {
        demo = true;
        args.remove(0);
        backend = Box::new(Live::simulated()?);
    }
    if args.first().is_some_and(|s| s == "mcp") {
        let access = match &args[1..] {
            [] => Access::Read,
            [flag] if flag == "--allow-control" && cfg!(target_os = "linux") => {
                return Err("MCP changes require Windows desktop confirmation.".into());
            }
            [flag] if flag == "--allow-control" => Access::Confirm(permission::ask),
            _ => return Err("Usage: nocuectl mcp [--allow-control]".into()),
        };
        return written(mcp::serve(backend, access));
    }
    let result = if matches!(args.as_slice(), [action] if action == "community") {
        let report = nocue_engine::public::community::capture(&backend.snapshot()?.state, demo)?;
        serde_json::from_str(&report).map_err(|_| "Could not prepare the observation list.")?
    } else if let [command, mode, tail @ ..] = args.as_slice()
        && command == "pairing"
        && mode == "watch"
    {
        pairing::watch::run(&mut *backend, tail, &mut io::stderr())?
    } else {
        let (key, fields) = commands::parse(&args)?;
        commands::run(&mut *backend, &Access::Console, &key, &fields)?
    };
    output(result, compact)
}

fn output(result: serde_json::Value, compact: bool) -> Result<(), String> {
    written(write_json(io::stdout().lock(), &result, compact))
}

fn write_json(mut out: impl Write, result: &serde_json::Value, compact: bool) -> io::Result<()> {
    if compact {
        serde_json::to_writer(&mut out, result)?
    } else {
        serde_json::to_writer_pretty(&mut out, result)?
    }
    writeln!(out)?;
    out.flush()
}

fn written(result: io::Result<()>) -> Result<(), String> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other.map_err(|error| error.to_string()),
    }
}

fn main() -> ExitCode {
    if let Err(e) = run() {
        let _ = writeln!(io::stderr(), "noCUE: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests;
