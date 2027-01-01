// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(unsafe_code)]
mod commands;
mod firmware;
mod mcp;
mod monitor;
#[allow(unsafe_code)]
mod permission;

use commands::Access;
use monitor::{Backend, Demo, Live};
use std::{
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "noCUE command line

  nocuectl [--demo] [--json] status|diagnose|devices|channels|sensors|alerts|controls|scenes|history
  nocuectl [--demo] [--json] firmware
  nocuectl [--json] firmware PID [version]    (offline Corsair USB lookup)
  nocuectl set profile|scene|effect ID
  nocuectl set brightness 0..100
  nocuectl set lights on|off
  nocuectl clear-scene
  nocuectl [--demo] mcp [--allow-control]

The default command is status. Use --json for compact machine-readable output.
The stdio MCP server offers reads by default. Every enabled MCP change also
needs confirmation on the Windows desktop. Demo mode never opens the service.";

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
                return writeln!(io::stdout(), "{HELP}").map_err(|e| e.to_string());
            }
            "--version" => {
                return writeln!(io::stdout(), "nocuectl {}", env!("CARGO_PKG_VERSION")).map_err(|e| e.to_string());
            }
            _ => break,
        }
        args.remove(0);
    }
    let mut backend: Box<dyn Backend + Send> = if demo { Box::<Demo>::default() } else { Box::<Live>::default() };
    #[cfg(debug_assertions)]
    if !demo && args.first().is_some_and(|a| a == "--simulated") {
        args.remove(0);
        backend = Box::new(Live::simulated()?);
    }
    if args.first().is_some_and(|s| s == "mcp") {
        let access = match &args[1..] {
            [] => Access::Read,
            [flag] if flag == "--allow-control" => Access::Confirm(permission::ask),
            _ => return Err("Usage: nocuectl mcp [--allow-control]".into()),
        };
        return mcp::serve(backend, access).map_err(|e| e.to_string());
    }
    let result = if args.first().is_some_and(|a| a == "firmware") {
        match &args[1..] {
            [] => firmware::status(&backend.snapshot()?.state),
            lookup => firmware::offline(lookup)?,
        }
    } else {
        let (key, fields) = commands::parse(&args)?;
        commands::run(&mut *backend, &Access::Console, &key, &fields)?
    };
    let mut out = io::stdout().lock();
    (if compact { serde_json::to_writer(&mut out, &result) } else { serde_json::to_writer_pretty(&mut out, &result) })
        .map_err(|e| e.to_string())?;
    writeln!(out).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    if let Err(e) = run() {
        eprintln!("noCUE: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests;
