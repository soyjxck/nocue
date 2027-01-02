// SPDX-License-Identifier: GPL-3.0-or-later
//! A saved report is a single observation. Serve it directly, without a host, controller, settings store or device factory.
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{BufRead, Read},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use nocue_core::{
    config::NoCueConfig,
    ipc::{Handler, Reply, Request, Response, ServiceInfo},
    key::{Hands, KeyJobs},
    state::{Alert, AlertLevel, SystemState},
    store::NoLog,
};
#[cfg(windows)]
use nocue_engine::public::community::file_path;
use nocue_engine::public::community::{self, MAX_REPORT};
use nocue_ipc::Server;

#[cfg(test)]
mod tests;

const USAGE: &str = "Use fake-pc --replay <report.json> [positive seconds].";
const PIPE: &str = "Set NOCUE_PIPE to an isolated name such as noCUE.Fake.Replay1.";
const FILE: &str = "Choose a local noCUE community report up to 64 KiB.";
const NOTICE: &str = "Offline replay. Readings are from a saved report. Controls are disabled.";

struct Replay {
    state: Arc<SystemState>,
    config: Arc<NoCueConfig>,
    diagnostics: String,
}

impl Replay {
    fn read(file: impl Read) -> Result<Self, &'static str> {
        // Check the byte limit even if the file grew after the metadata check.
        let mut bytes = Vec::new();
        file.take(MAX_REPORT as u64 + 1).read_to_end(&mut bytes).map_err(|_| FILE)?;
        let (mut state, context) = community::replay(&bytes)?;
        state.alerts.push(Alert::new("offline-replay", AlertLevel::Info, NOTICE));
        Ok(Self { state: Arc::new(state), config: Arc::default(), diagnostics: format!("{NOTICE}\n{context}") })
    }

    fn load(path: &Path) -> Result<Self, &'static str> {
        #[cfg(windows)]
        if !file_path(path) {
            return Err(FILE);
        }
        if !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX_REPORT as u64) {
            return Err(FILE);
        }
        let file = File::open(path).map_err(|_| FILE)?;
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Err(FILE);
        }
        Self::read(file)
    }
}

impl Handler for Replay {
    fn handle(&self, request: Request, file: Option<Vec<u8>>) -> Reply {
        let reply = match (request, file) {
            (Request::Info, None) => {
                Response::Info(ServiceInfo { version: env!("CARGO_PKG_VERSION").into(), read_only: false, memory_driver_installed: false })
            }
            (Request::Config, None) => Response::Config((*self.config).clone()),
            (Request::ListMedia, None) => Response::Media(vec![]),
            (Request::Diagnostics, None) => Response::Text(self.diagnostics.clone()),
            _ => Response::Error(NOTICE.into()),
        };
        (reply, None)
    }

    fn state(&self) -> Arc<SystemState> {
        self.state.clone()
    }

    fn config(&self) -> Arc<NoCueConfig> {
        self.config.clone()
    }

    // The pipe answers these subscriptions itself. Never retain a client, send a key or activate a scene.
    fn lend(&self, _: Arc<dyn Hands>, _: KeyJobs) {}
    fn cued(&self, _: Arc<dyn Hands>, _: Vec<String>) {}
}

fn options(mut arguments: impl Iterator<Item = OsString>, pipe: &str) -> Result<(PathBuf, Option<Duration>), &'static str> {
    // This must match the debug CLI's --simulated restriction. Never default to a shared pipe.
    if !pipe.strip_prefix("noCUE.Fake.").is_some_and(|s| (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric())) {
        return Err(PIPE);
    }
    let path = arguments.next().filter(|p| !p.is_empty() && p != "--replay").ok_or(USAGE)?;
    let lifetime = match arguments.next() {
        None => None,
        Some(value) => {
            let seconds = value.to_str().and_then(|s| s.parse::<u32>().ok()).filter(|s| *s > 0).ok_or(USAGE)?;
            Some(Duration::from_secs(seconds.into()))
        }
    };
    if arguments.next().is_some() {
        return Err(USAGE);
    }
    Ok((path.into(), lifetime))
}

pub fn run(arguments: impl Iterator<Item = OsString>) -> Result<(), String> {
    let pipe = env::var("NOCUE_PIPE").map_err(|_| PIPE)?;
    let (path, lifetime) = options(arguments, &pipe)?;
    let handler = Replay::load(&path)?;
    let _server = Server::start_as(&pipe, Arc::new(handler), Arc::new(NoLog))?;
    println!("{pipe}");
    let (keep_alive, done) = mpsc::channel();
    let quit = keep_alive.clone();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line.trim() == "quit" {
                let _ = quit.send(());
                break;
            }
        }
    });
    // A background test can have closed stdin. Keep serving until its deadline.
    if let Some(time) = lifetime {
        let _ = done.recv_timeout(time);
    } else {
        let _ = done.recv();
    }
    Ok(())
}
