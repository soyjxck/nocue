// SPDX-License-Identifier: GPL-3.0-or-later
//! Standalone companion. Build directly with rustc so it needs neither Cargo nor the Windows service.
#![forbid(unsafe_code)]
pub mod pwm;

use std::{env, process::ExitCode};

const USAGE: &str = "nocue-board-pwm simulate PERCENT
Linux only, sch311x supplemental case fans on pwm1, pwm2 or pwm3
nocue-board-pwm inspect dme1737.N pwm2
nocue-board-pwm boost dme1737.N pwm2 PERCENT SECONDS --supplemental-case-fan --verified-full-speed-curve";

fn run(args: &[String]) -> Result<String, pwm::Error> {
    match args {
        [action] if action == "--help" => Ok(USAGE.into()),
        [action, percent] if action == "simulate" => {
            let result = pwm::simulate(percent.parse().map_err(|_| pwm::Error::Range)?)?;
            Ok(format!(
                "Simulated SCH311x automatic minimum out of 255, original {}, requested {}, confirmed {}, restored {}.",
                result.original_raw, result.requested_raw, result.applied_raw, result.restored_raw
            ))
        }
        #[cfg(any(target_os = "linux", test))]
        _ => pwm::hwmon::run(args),
        #[cfg(not(any(target_os = "linux", test)))]
        _ => Err(pwm::Error::Unsupported),
    }
}

fn main() -> ExitCode {
    let args = env::args_os().skip(1).map(|arg| arg.into_string().ok()).collect::<Option<Vec<_>>>();
    match args.ok_or(pwm::Error::Unsupported).and_then(|args| run(&args)) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}
