// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks the drivers against the real devices in this PC. For the lead only: see AGENTS.md.
//!
//! `sensors`, `list` and `listen` send nothing to any device and may run beside iCUE. Everything else refuses while iCUE runs, ends by
//! itself, and hands the cooler back on every way out.
#![forbid(unsafe_code)]
#![deny(clippy::print_stdout)]

/// Whoever reads the output may go away. That must not end a check halfway, with the cooler in software mode, as `println!` would.
macro_rules! say {
    ($($text:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($text)*);
    }};
}

#[cfg(windows)]
mod cooler;
mod listen;
#[cfg(windows)]
mod screen;

#[cfg(windows)]
use std::{
    process::{Command, ExitCode},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
use nocue_core::{
    hid::HidSystem,
    sensor::{Values, ids},
};
#[cfg(windows)]
use nocue_hid::WindowsHid;

/// Counts what went wrong, so that the last line tells the truth.
#[derive(Default)]
pub struct Report {
    failures: u32,
}

impl Report {
    pub fn check(&mut self, what: &str, ok: bool, detail: impl std::fmt::Display) {
        if !ok {
            self.failures += 1;
        }
        say!("{} {what}: {detail}", if ok { "ok  " } else { "FAIL" });
    }
}

#[cfg(windows)]
fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    let mut report = Report::default();
    let hid: Arc<dyn HidSystem> = Arc::new(WindowsHid::new());
    if matches!(command.as_str(), "cooler" | "lights" | "memory" | "screen")
        && let Err(reason) = nobody_else(&hid)
    {
        say!("{reason} Two programs must not control the cooler at once.");
        return ExitCode::from(2);
    }
    match command.as_str() {
        "sensors" => sensors(&mut report),
        "list" => {
            if let Err(e) = list(&*hid) {
                say!("FAIL {e}");
                return ExitCode::from(5);
            }
        }
        "listen" => listen::check(&*hid, std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(10), &mut report),
        "cooler" => cooler::check(hid, &mut report),
        "lights" => cooler::lights(hid, &mut report),
        "memory" => cooler::memory(hid, &mut report),
        "screen" => screen::check(hid, std::env::args().nth(2).as_deref(), &mut report),
        // For after a check that was ended by force.
        "release" => cooler::release(hid, &mut report),
        _ => {
            say!("hardware-check list | sensors | listen [seconds] | cooler | lights | memory | screen [picture] | release");
            return ExitCode::from(1);
        }
    }
    say!("{}", if report.failures == 0 { "ALL CHECKS PASSED".into() } else { format!("{} CHECK(S) FAILED", report.failures) });
    if report.failures == 0 { ExitCode::SUCCESS } else { ExitCode::from(5) }
}

/// Neither a program that is known to control the cooler, nor one that is heard to.
#[cfg(windows)]
fn nobody_else(hid: &Arc<dyn HidSystem>) -> Result<(), String> {
    for name in ["iCUE.exe", "nocue-service.exe"] {
        let answer = Command::new("tasklist").args(["/fi", &format!("imagename eq {name}"), "/nh"]).output();
        let Some(list) = answer.ok().filter(|o| o.status.success()) else { return Err(format!("Cannot tell whether {name} is running.")) };
        if String::from_utf8_lossy(&list.stdout).to_ascii_lowercase().contains(&name.to_ascii_lowercase()) {
            return Err(format!("{name} is running. Close it first."));
        }
    }
    match listen::anybody(&**hid) {
        Ok(false) => Ok(()),
        Ok(true) => Err("Another program is talking to the cooler. Close it first.".into()),
        Err(e) => Err(format!("Cannot tell whether another program is talking to the cooler: {e}")),
    }
}

fn list(hid: &dyn HidSystem) -> Result<(), String> {
    let start = Instant::now();
    let found = hid.enumerate(0x1b1c);
    say!("     looked for {:.1?}", start.elapsed());
    match found {
        Ok(devices) => {
            for d in devices {
                say!(
                    "     {:04X}:{:04X} interface {:?} usage {:04X}/{} in {} out {} feature {}",
                    d.vendor_id,
                    d.product_id,
                    d.interface,
                    d.usage_page,
                    d.usage,
                    d.input_len,
                    d.output_len,
                    d.feature_len
                );
            }
        }
        Err(e) => return Err(e.to_string()),
    }
    Ok(())
}

#[cfg(windows)]
fn sensors(report: &mut Report) {
    let mut sources = nocue_board::sensor_sources();
    let mut values = Values::new();
    for _ in 0..4 {
        values.clear();
        let start = Instant::now();
        for source in &mut sources {
            source.read_into(&mut values);
        }
        say!("     {values:.1?} ({:.2} ms)", start.elapsed().as_secs_f64() * 1000.0);
        thread::sleep(Duration::from_secs(1));
    }
    let found = [ids::CPU_LOAD, ids::MEMORY_LOAD, ids::GPU_TEMPERATURE].iter().all(|&id| values.contains_key(id));
    report.check("CPU load, memory load and GPU", found, format_args!("PawnIO installed: {}", nocue_board::memory_driver_installed()));
}

#[cfg(target_os = "linux")]
use nocue_core::hid::HidSystem;
#[cfg(target_os = "linux")]
use std::time::Instant;

#[cfg(target_os = "linux")]
fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let hid = nocue_hid::LinuxHid;
    match args.as_slice() {
        [cmd] if cmd == "list" => list(&hid)?,
        [cmd, seconds] if cmd == "listen" => {
            let seconds = seconds.parse::<u64>().ok().filter(|n| (1..=60).contains(n)).ok_or("Choose 1–60 seconds.")?;
            let mut report = Report::default();
            listen::check(&hid, seconds, &mut report);
            if report.failures > 0 {
                return Err("Passive HID check failed.".into());
            }
        }
        _ => return Err("Linux diagnostics: hardware-check list | listen SECONDS".into()),
    }
    Ok(())
}
