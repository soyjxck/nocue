// SPDX-License-Identifier: GPL-3.0-or-later
//! The app without hardware: a pretend service with believable, changing numbers. For trying things out, for pictures and for tests.
//! Not part of the program people install.

// The interactive debug demo uses only a subset of the capture and test fixtures.
#![cfg_attr(not(any(test, feature = "demo")), allow(dead_code))]

pub mod builds;
pub mod data;
pub mod full;
#[cfg(any(test, feature = "demo"))]
pub mod render;
pub mod service;

fn rpm_duty(target: Option<u16>, intercept: f64, slope: f64) -> u8 {
    target.map_or(100, |rpm| ((f64::from(rpm) - intercept) / slope).round().clamp(20.0, 100.0) as u8)
}

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use nocue_window::Page;
use service::{Case, DemoService, Pc};

use crate::{
    app, composition,
    desktop::{Looks, WindowId},
    logic::{advice::Notifications, alarms::Order},
    parts::{AppParts, Desk},
    toasts::Toasts,
};

/// The real parts around a pretend service, and an iCUE folder with a couple of things in it.
pub fn parts(service: Arc<DemoService>) -> AppParts {
    AppParts { importer: Arc::new(data::DemoImporter), ..composition::parts(service) }
}

/// For --demo: one second every second, and notifications like the real ones. With `NOCUE_PUMP_STOPS=15` the pump stops after 15 seconds
/// and runs again half a minute later.
pub fn live(is_full: bool, on_click: fn(&str)) -> (AppParts, Arc<dyn Desk>) {
    let service = Arc::new(DemoService::on(if is_full { Pc::Full } else { Pc::Small }, Case::Normal));
    service.add_samples();
    let ticking = service.clone();
    let stops_at = std::env::var("NOCUE_PUMP_STOPS").ok().and_then(|second| second.parse::<u32>().ok());
    thread::spawn(move || {
        for second in 1..=u32::MAX {
            thread::sleep(Duration::from_secs(1));
            match stops_at.and_then(|at| second.checked_sub(at)) {
                Some(0) => ticking.turn_to(Case::PumpStopped),
                Some(30) => ticking.turn_to(Case::Normal),
                _ => {}
            }
            ticking.advance();
        }
    });
    (parts(service), Arc::new(DemoDesk { toasts: Some(Toasts::new(on_click)), ..DemoDesk::default() }))
}

/// The page to open first, for measuring what each of them costs.
pub fn first_page() -> Option<Page> {
    app::page_named(&std::env::var("NOCUE_PAGE").ok()?)
}

/// `NOCUE_LOOK=light` or `dark`, whatever Windows is set to, for pictures of the real window.
pub fn looks() -> Option<Looks> {
    let dark = match std::env::var("NOCUE_LOOK").ok()?.as_str() {
        "light" => false,
        "dark" => true,
        _ => return None,
    };
    Some(Looks { dark, dark_taskbar: dark, contrast: None })
}

/// Remembers the switch for as long as the program runs, and leaves the registry, the clipboard and the screen alone.
pub struct DemoDesk {
    pub starts: AtomicBool,
    /// What Windows' dialog would return, and how often it was opened.
    pub files: Vec<PathBuf>,
    pub dialogs: AtomicUsize,
    #[cfg(test)]
    pub firmware_visits: AtomicUsize,
    #[cfg(test)]
    pub companions: Mutex<Vec<crate::parts::Companion>>,
    /// Windows says no to everything.
    pub refuses: bool,
    pub notifications: Notifications,
    /// Everything that Windows was to show or take back, in order.
    pub told: Mutex<Vec<Order>>,
    /// Without them nothing is really shown.
    pub toasts: Option<Toasts>,
}

impl Default for DemoDesk {
    fn default() -> Self {
        Self {
            starts: AtomicBool::new(true),
            files: Vec::new(),
            dialogs: AtomicUsize::new(0),
            #[cfg(test)]
            firmware_visits: AtomicUsize::new(0),
            #[cfg(test)]
            companions: Mutex::default(),
            refuses: false,
            notifications: Notifications::On,
            told: Mutex::default(),
            toasts: None,
        }
    }
}

impl Desk for DemoDesk {
    fn starts_with_windows(&self) -> bool {
        self.starts.load(Ordering::Relaxed)
    }

    fn set_starts_with_windows(&self, on: bool) -> bool {
        if !self.refuses {
            self.starts.store(on, Ordering::Relaxed);
        }
        !self.refuses
    }

    fn choose_pictures(&self, _owner: Option<WindowId>) -> Result<Vec<PathBuf>, String> {
        self.dialogs.fetch_add(1, Ordering::Relaxed);
        if self.refuses { Err("There is no dialog to choose a picture with.".into()) } else { Ok(self.files.clone()) }
    }

    #[cfg(test)]
    fn choose_backup(&self, _owner: Option<WindowId>, _save: bool) -> Result<Option<PathBuf>, String> {
        self.dialogs.fetch_add(1, Ordering::Relaxed);
        Ok(self.files.first().cloned())
    }

    fn copy(&self, _text: &str) -> bool {
        !self.refuses
    }

    fn open_licence(&self) -> bool {
        !self.refuses
    }

    #[cfg(test)]
    fn open_companion(&self, tool: crate::parts::Companion) -> bool {
        self.companions.lock().unwrap_or_else(PoisonError::into_inner).push(tool);
        !self.refuses
    }

    #[cfg(test)]
    fn open_firmware(&self) -> bool {
        self.firmware_visits.fetch_add(1, Ordering::Relaxed);
        !self.refuses
    }

    fn notify(&self, order: &Order) -> bool {
        self.told.lock().unwrap_or_else(PoisonError::into_inner).push(order.clone());
        let Some(toasts) = &self.toasts else { return !self.refuses };
        let is_taken = toasts.carry_out(order);
        // Only seen by those who send the output to a file.
        println!("{order:?}\n{}", crate::troubles::report());
        is_taken
    }

    fn notifications(&self) -> Notifications {
        self.toasts.as_ref().map_or(self.notifications, Toasts::state)
    }
}
