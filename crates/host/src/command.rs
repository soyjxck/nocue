// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::channel,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{Factory, SECOND, attempt, care::is_good, consent::Consent, everyone::Everyone, lock, ms, spawn};
use nocue_core::{
    device::{CoolerRescue, Handback, Which},
    limit::Limit,
};

#[cfg(windows)]
use crate::{monitor, platform::Token, runtime, scm};
#[cfg(windows)]
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(windows)]
const USAGE: &str = "Usage: nocue-service.exe [--console [--data folder] | install | uninstall [--anyway] | start | stop [--anyway] | purge | release | rescue]";

#[cfg(windows)]
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Service,
    Console(Option<PathBuf>),
    Install,
    Uninstall { anyway: bool },
    Start,
    Stop { anyway: bool },
    Purge,
    Release,
    Rescue,
}

#[cfg(windows)]
pub(crate) fn parse(args: &[OsString]) -> Option<Command> {
    Some(match args {
        [] => Command::Service,
        [arg] => match arg.to_str()? {
            "service" => Command::Service,
            "--console" => Command::Console(None),
            "install" => Command::Install,
            "start" => Command::Start,
            "stop" => Command::Stop { anyway: false },
            "uninstall" => Command::Uninstall { anyway: false },
            "release" => Command::Release,
            "rescue" => Command::Rescue,
            "purge" => Command::Purge,
            _ => return None,
        },
        [a, b] if a == "stop" && b == "--anyway" => Command::Stop { anyway: true },
        [a, b] if a == "uninstall" && b == "--anyway" => Command::Uninstall { anyway: true },
        [a, b, p] if a == "--console" && b == "--data" && !p.to_string_lossy().trim().is_empty() => {
            Command::Console(Some(Path::new(p).to_owned()))
        }
        _ => return None,
    })
}

/// How long to go on.
#[derive(Clone, Copy)]
pub(crate) struct Effort {
    pub time: Duration,
    /// After this long without any cooler there is none. One that was reset is back within a second or two. `None` if there has to be one.
    pub none: Option<Duration>,
    /// Whoever says nothing for this long is stuck in Windows. Then another one tries, because it may get through.
    pub stuck: Duration,
}

/// Whether every cooler is looked after now: by itself, or by a program that talks to it. One that nobody controls is handed back.
/// `which` is asked before every look, by whoever looks, because it may take a while and things may have changed.
pub(crate) fn free(rescue: &Arc<dyn CoolerRescue>, which: impl Fn() -> Which + Clone + Send + 'static, effort: Effort) -> bool {
    let start = Instant::now();
    let (tx, rx) = channel();
    let (mut workers, mut is_stuck) = (0, true);
    while start.elapsed() < effort.time {
        if is_stuck && workers < 4 {
            let (rescue, which, tx) = (rescue.clone(), which.clone(), tx.clone());
            let look = move || attempt(|| rescue.hand_back(which(), &Limit::time_only(ms(800)))).unwrap_or(Handback::Failed);
            let _ = spawn("release", move || {
                while tx.send(look()).is_ok() {
                    thread::sleep(ms(200))
                }
            });
            workers += 1;
        }
        match rx.recv_timeout(effort.stuck.min(effort.time.saturating_sub(start.elapsed()))) {
            Ok(Handback::NoCooler) if effort.none.is_none_or(|none| start.elapsed() < none) => is_stuck = false,
            Ok(result) if is_good(result) => return true,
            Ok(_) => is_stuck = false,
            Err(_) => is_stuck = true,
        }
    }
    false
}

/// Which coolers to free, with iCUE and a noCUE service about, or without. Where neither runs there is nobody to listen to, and whoever talks
/// to the cooler only takes a look at it. Listening begins anew when somebody appears, and never ends with something heard long ago.
pub(crate) fn whoever_is_there(is_somebody: impl Fn() -> bool + Clone + Send + 'static) -> impl Fn() -> Which + Clone + Send + 'static {
    let since = Arc::new(Mutex::new(None));
    let is_asking = Arc::<AtomicBool>::default();
    move || {
        // Whoever looks at the processes may never come back, and nobody else may be left to free the cooler.
        let (tx, rx) = channel();
        if !is_asking.swap(true, SeqCst) {
            let (is_somebody, is_asking) = (is_somebody.clone(), is_asking.clone());
            let _ = spawn("process list", move || {
                let answer = attempt(is_somebody);
                is_asking.store(false, SeqCst);
                let _ = tx.send(answer);
            });
        }
        let is_nobody = rx.recv_timeout(SECOND * 2) == Ok(Some(false));
        let mut since = lock(&since);
        if is_nobody {
            *since = None;
            return Which::All;
        }
        // When in doubt, somebody is there.
        Which::Silent { patience: SECOND * 3, since: *since.get_or_insert_with(Instant::now) }
    }
}

/// Every cooler that noCUE may have had, for whoever comes after it.
pub(crate) fn everyone(factory: &Factory) -> Arc<dyn CoolerRescue> {
    let everyone = Everyone::recovering((factory.coolers)());
    Consent::recall(factory.memory).prepare(&everyone);
    Arc::new(everyone)
}

#[cfg(windows)]
fn release(factory: Factory, effort: Effort) -> i32 {
    let rescue = everyone(&factory);
    let which = whoever_is_there(|| monitor::is_running() != Ok(false) || scm::is_running() != Ok(false));
    if free(&rescue, which, effort) { 0 } else { 3 }
}

/// For after the service has stopped.
#[cfg(windows)]
fn is_safe(factory: Factory, must_be_there: bool) -> bool {
    let none = (!must_be_there).then_some(SECOND * 2);
    release(factory, Effort { time: SECOND * 12, none, stuck: SECOND * 4 }) == 0
}

/// Two programs must not control the cooler at once. Console mode is for trying noCUE without installing it, so there is no service that
/// Windows could start at any moment, and while it runs none can be installed. If nobody can say whether that is so, the answer is no.
#[cfg(windows)]
fn alone() -> Result<Token, String> {
    Token::take(r"Global\noCUE console").ok_or_else(|| "noCUE is running in console mode already. End that first.".into())
}

/// The folder has a lock, but the service does without it if it has to. So it is not enough that the lock is free.
#[cfg(windows)]
pub(crate) fn purge(factory: Factory, is_running: impl FnOnce() -> Result<bool, String>) -> Result<(), String> {
    if is_running()? {
        return Err("The noCUE service is running. Stop it first.".into());
    }
    (factory.purge)()
}

#[cfg(windows)]
fn execute(command: Command, factory: Factory) -> Result<i32, String> {
    match command {
        Command::Service => return scm::dispatch(factory),
        Command::Console(folder) => {
            let _alone = alone()?;
            if scm::is_installed()? {
                return Err("The noCUE service is installed. Console mode is only for a PC without it.".into());
            }
            return runtime::start(factory, folder.as_deref(), true, || Ok(()));
        }
        Command::Release => return Ok(release(factory, Effort { time: SECOND * 15, none: Some(SECOND * 2), stuck: SECOND * 5 })),
        // What Windows runs once the service has failed three times in a day. Nobody else may be left to look after the cooler, so this goes
        // on for as long as it may help. The cooler could be resetting itself at this very moment.
        Command::Rescue => return Ok(release(factory, Effort { time: SECOND * 600, none: Some(SECOND * 60), stuck: SECOND * 15 })),
        Command::Install => {
            let _lock = (factory.lock)(None)?.ok_or("The noCUE folder in ProgramData cannot be used. Delete it, then try again.")?;
            let _alone = alone()?;
            scm::install()?;
        }
        Command::Start => scm::start()?,
        Command::Stop { anyway } => return Ok(if scm::stop(anyway, |known| is_safe(factory, known))? { 0 } else { 3 }),
        Command::Uninstall { anyway } => return Ok(if scm::uninstall(anyway, |known| is_safe(factory, known))? { 0 } else { 3 }),
        Command::Purge => purge(factory, scm::is_running)?,
    }
    Ok(0)
}

/// Pass std::env::args_os().skip(1). A successful command returns zero.
/// 3 means that a cooler did not confirm its own mode. The installer asks the user then.
#[cfg(windows)]
pub fn run(args: impl IntoIterator<Item = OsString>, factory: Factory) -> i32 {
    command(args, factory, std::io::stderr())
}

#[cfg(windows)]
pub(crate) fn command(args: impl IntoIterator<Item = OsString>, factory: Factory, mut stderr: impl Write) -> i32 {
    let Some(command) = parse(&args.into_iter().collect::<Vec<_>>()) else {
        let _ = writeln!(stderr, "{USAGE}");
        return 2;
    };
    let console = matches!(command, Command::Console(_));
    let (code, message) = match attempt(|| execute(command, factory)) {
        Some(Ok(0)) => return 0,
        Some(Ok(3)) => (3, "Could not confirm onboard cooling. Check the cooler and its USB cable.".into()),
        Some(Ok(code)) => (code, format!("noCUE stopped with exit code {code}.")),
        Some(Err(e)) => (1, e),
        None => (1, "The service encountered an internal error.".into()),
    };
    let _ = writeln!(stderr, "{message}");
    if !console {
        let _ = attempt(|| (factory.log_error)(&message));
    }
    code
}
