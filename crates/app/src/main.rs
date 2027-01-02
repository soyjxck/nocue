// SPDX-License-Identifier: GPL-3.0-or-later
//! The noCUE window and tray icon. Cooling, lights and screen belong to the service: this only shows and changes its settings.
#![windows_subsystem = "windows"]
#![deny(unsafe_code)]

mod app;
mod appearance;
mod backdrop;
mod composition;
#[cfg(any(test, debug_assertions, feature = "demo"))]
mod demo;
#[allow(unsafe_code)]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod desktop;
mod firmware;
#[cfg(any(test, feature = "demo"))]
mod headless;
mod icons;
mod integrations;
mod keys;
mod logic;
mod mail;
mod pages;
mod parts;
mod preview;
mod rows;
mod runner;
mod runtime;
mod shell;
mod stage;
#[cfg(test)]
mod tests;
mod thermal_actions;
#[cfg_attr(target_os = "linux", path = "linux_toasts.rs")]
mod toasts;
#[cfg(any(windows, test))]
mod tray;
mod troubles;
#[cfg_attr(target_os = "linux", path = "linux_updates.rs")]
mod updates;

use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, OnceLock},
    time::Duration,
};

#[cfg(windows)]
use desktop::News;
use desktop::{Startup, WindowId};
use logic::{
    advice::{self, Notifications},
    alarms::Order,
};
use parts::{AppParts, Companion, Desk};
use toasts::Toasts;

/// Start with only the tray icon, as at sign-in.
pub const TRAY_ONLY: &str = "--tray";
const DEMO: &str = "--demo";
const FULL: &str = "--full";
/// The name under which the installer registers the service.
const SERVICE: &str = "noCUE";

/// noCUE.exe                          opens the window and stays by the clock
/// noCUE.exe --tray                   only the icon by the clock
///
/// In debug builds, or with the feature "demo":
/// noCUE.exe --demo                   the same app with a pretend cooler, for trying things without hardware
/// noCUE.exe --demo --full            the same with a PC full of devices
///
/// With the feature "demo":
/// noCUE.exe --render-demo FOLDER     draws the pages to PNG files and exits, without showing a window. A word after the folder
///                                    draws only the pictures with that word in their name
fn main() -> ExitCode {
    let options: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(any(test, feature = "demo"))]
    if let [option, folder, rest @ ..] = options.as_slice()
        && option == "--render-demo"
    {
        return match demo::render::run(std::path::Path::new(folder), rest.first().map(String::as_str)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(problem) => {
                eprintln!("{problem}");
                ExitCode::FAILURE
            }
        };
    }
    if cfg!(target_os = "linux") && options.iter().any(|o| o == TRAY_ONLY) {
        eprintln!("No tray on Linux. Launch without --tray.");
        return ExitCode::from(2);
    }
    let has_demo = cfg!(any(test, debug_assertions, feature = "demo"));
    // A mistyped option must not open a window that nobody asked for.
    let has = |option| options.iter().any(|o| o == option);
    let is_demo = has_demo && has(DEMO);
    if options.iter().any(|o| o != TRAY_ONLY && !(is_demo && [DEMO, FULL].contains(&o.as_str()))) {
        return ExitCode::from(2);
    }
    match run(has(TRAY_ONLY), is_demo, has(FULL)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

fn run(tray_only: bool, is_demo: bool, is_full: bool) -> Result<(), String> {
    let name = if is_demo { "noCUE.App.Demo" } else { "noCUE.App" };
    #[cfg(target_os = "linux")]
    let _claim = {
        desktop::check_display(std::env::var_os("WAYLAND_DISPLAY").as_deref(), std::env::var_os("DISPLAY").as_deref())?;
        desktop::claim(name)?
    };
    #[cfg(windows)]
    let Some(_claim) = desktop::claim(name) else {
        if !tray_only {
            desktop::show_first(name);
        }
        return Ok(());
    };
    now();
    troubles::watch();
    #[cfg(windows)]
    desktop::introduce(toasts::APP_ID);
    logic::units::use_separators(desktop::separators());
    #[cfg(windows)]
    desktop::allow_dark_menus();
    #[cfg(windows)]
    let event_loop = runner::EventLoop::new()?;
    #[cfg(target_os = "linux")]
    let event_loop = std::panic::catch_unwind(runner::EventLoop::new)
        .map_err(|_| "Couldn't start the noCUE window. Check the desktop connection and Vulkan driver.")??;
    let mail = mail::Mail::new(runner::mail_ready);
    let (parts, desk) = outside(is_demo, is_full);
    let service = parts.service.clone();
    let clock = app::Clock { now, wall: desktop::local_time };
    let looks = desktop::looks();
    #[cfg(any(test, debug_assertions, feature = "demo"))]
    let looks = demo::looks().filter(|_| is_demo).unwrap_or(looks);
    let mut application = app::App::new(parts, desk, mail.clone(), clock, looks);
    if !is_demo {
        application.core.appearance = appearance::Appearance::load();
    }
    application.core.integrations.available = cfg!(windows) && !is_demo;
    application.core.firmware.enabled = cfg!(windows) && !is_demo;
    // A debug build can substitute an unverified fake service using NOCUE_PIPE.
    application.core.thermal.enabled = !is_demo && !cfg!(any(debug_assertions, test)) && desktop::ordinary_user();
    #[cfg(windows)]
    if !is_demo {
        updates::Updates::start(&mut application.core);
    }
    let user = (!is_demo).then(|| Arc::new(nocue_user::User::start(service.clone())));
    application.core.keys.attach(user.clone());
    let ui = runtime::Ui::new(application);

    // Without it, colours don't follow Windows and a second launch does nothing. No reason not to start.
    #[cfg(windows)]
    let _listener = {
        let looks_again = runtime::Timer::default();
        let link = std::rc::Rc::downgrade(&ui);
        let _listener = desktop::Listener::new(name, move |news| {
            let Some(ui) = link.upgrade() else { return };
            match news {
                News::ShowWindow => runner::post(runner::Event::Show),
                // Windows says so many times for one change. Once it is quiet is early enough.
                News::LooksChanged => looks_again.start(Duration::from_millis(80), move || ui.looks_changed()),
                News::End => ui.end(),
            }
        });

        if !is_demo {
            desktop::come_back_after_updates(TRAY_ONLY);
        }
        _listener
    };
    // An app that has closed its window still owes the device its media keys. The
    // worker receives releases and disconnects even while Windows is moving a window.
    let listener = user.as_ref().map(Arc::downgrade);
    service.listen(Box::new(move |event| {
        let received = now();
        if let Some(user) = listener.as_ref().and_then(std::sync::Weak::upgrade) {
            user.hear(&event);
        }
        if !matches!(event, nocue_core::ipc::ServiceEvent::Key(_)) {
            mail.post(move |app| {
                thermal_actions::receive(app, &event, received);
                app.on_event_at(event, received);
            });
        }
    }));
    #[cfg(any(test, debug_assertions, feature = "demo"))]
    let first_page = demo::first_page().filter(|_| is_demo);
    #[cfg(not(any(test, debug_assertions, feature = "demo")))]
    let first_page = None;
    let ended = event_loop.run(ui.clone(), tray_only, first_page);
    if let Some(user) = user {
        user.close();
    }
    service.close();
    if ended.is_ok()
        && let Err(error) = ui.update_on_exit()
    {
        desktop::update_error(&error);
    }
    ended
}

fn outside(is_demo: bool, is_full: bool) -> (AppParts, Arc<dyn Desk>) {
    #[cfg(any(test, debug_assertions, feature = "demo"))]
    if is_demo {
        return demo::live(is_full, on_click);
    }
    debug_assert!(!is_demo && !is_full);
    (composition::parts(composition::service()), Arc::new(UserDesk::new()))
}

/// A notification was clicked. Windows says so on a thread of its own.
fn on_click(target: &str) {
    runner::post(runner::Event::Follow(target.to_owned()));
}

/// Since the program started.
#[cfg(windows)]
fn now() -> Duration {
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// Include suspend time so a morning reading cannot follow last night's by just one second.
#[cfg(target_os = "linux")]
fn now() -> Duration {
    use rustix::time::{ClockId, clock_gettime};
    static START: OnceLock<Duration> = OnceLock::new();
    let stamp = clock_gettime(ClockId::Boottime);
    let since_boot = Duration::new(stamp.tv_sec as u64, stamp.tv_nsec as u32);
    since_boot.saturating_sub(*START.get_or_init(|| since_boot))
}

/// The real thing.
struct UserDesk {
    program: PathBuf,
    startup: Startup,
    toasts: Toasts,
}

impl UserDesk {
    fn new() -> Self {
        let program = std::env::current_exe().unwrap_or_else(|_| "noCUE.exe".into());
        Self { startup: Startup::for_this_user(&program), program, toasts: Toasts::new(on_click) }
    }
}

impl Desk for UserDesk {
    fn starts_with_windows(&self) -> bool {
        self.startup.is_on()
    }

    fn set_starts_with_windows(&self, on: bool) -> bool {
        self.startup.set(on)
    }

    fn choose_pictures(&self, owner: Option<WindowId>) -> Result<Vec<PathBuf>, String> {
        desktop::choose_pictures(owner)
    }

    fn choose_backup(&self, owner: Option<WindowId>, save: bool) -> Result<Option<PathBuf>, String> {
        desktop::choose_backup(owner, save)
    }

    fn copy(&self, text: &str) -> bool {
        desktop::copy(text)
    }

    fn open_licence(&self) -> bool {
        // The installer puts it next to the program.
        let licence = self.program.with_file_name("LICENSE.txt");
        licence.exists() && desktop::open(&licence)
    }

    fn open_companion(&self, tool: Companion) -> bool {
        let Some(folder) = self.program.parent().filter(|p| p.is_absolute()) else { return false };
        let installed = folder.join(tool.file());
        if installed.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return desktop::open(&installed);
        }
        #[cfg(debug_assertions)]
        {
            // The development fallback is for static pages only. Never
            // search the checkout, current directory or PATH for a binary.
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(tool.file());
            tool != Companion::Audio && source.is_file() && desktop::open(&source)
        }
        #[cfg(not(debug_assertions))]
        false
    }

    fn open_firmware(&self) -> bool {
        desktop::open_firmware()
    }

    fn notify(&self, order: &Order) -> bool {
        // Whoever switched the service off knows that it isn't running.
        let is_missing = matches!(order, Order::Show(message) if message.code == advice::SERVICE);
        is_missing && desktop::is_switched_off(SERVICE) || self.toasts.carry_out(order)
    }

    fn notifications(&self) -> Notifications {
        self.toasts.state()
    }
}
