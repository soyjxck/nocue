// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole app around a pretend service, with a window that exists only in memory.
//!
//! `pages` works through the properties and callbacks of the window, so everything between them and the service is covered. `window`
//! goes one step further and uses the mouse, the keyboard and what screen readers see. `many` does both on a PC full of devices. `pipe`
//! puts the real pipe in between, `alarms` looks at what Windows is told, and `end` at what becomes of the last changes.

mod alarms;
mod backups;
mod end;
mod firmware;
mod gpui;
mod groups;
#[cfg(windows)]
mod import;
mod many;
mod pages;
mod pipe;
mod radiator;
mod scenes;
mod window;

use std::{path::PathBuf, sync::Arc, time::Duration};

use nocue_window::{Global, Page, ShellData};

use crate::{
    demo::{
        DemoDesk,
        render::{NORMAL, Scene},
        service::{Case, Pc},
    },
    headless,
};

/// Every test has a thread of its own, and so its own time and its own windows.
pub(crate) fn scene(case: Case) -> Scene {
    scene_with(case, Arc::default())
}

fn scene_with(case: Case, desk: Arc<DemoDesk>) -> Scene {
    scene_on(Pc::Small, case, desk)
}

fn scene_on(pc: Pc, case: Case, desk: Arc<DemoDesk>) -> Scene {
    headless::install().expect("the first window on this thread");
    let scene = Scene::with_desk(pc, case, NORMAL, 1.0, desk).expect("a window in memory");
    scene.pass(5);
    scene.service.take_asked();
    scene
}

impl Scene {
    fn open(&self, page: Page) {
        self.window.global::<ShellData>().invoke_open(page);
        if matches!(page, Page::Lighting | Page::Screen) {
            // Their preview images are generated at the size reported by GPUI layout.
            self.screen.with(|_| ());
        }
        self.catch_up();
    }

    /// What the window shows, or does, about one thing.
    fn data<T: Global>(&self) -> T {
        self.window.global::<T>()
    }

    /// Long enough for a burst of changes to be sent and answered.
    fn wait(&self, milliseconds: u64) {
        for _ in 0..milliseconds.div_ceil(20) {
            headless::pass(Duration::from_millis(20));
            self.ui.settle();
        }
        self.screen.refresh();
    }

    fn notice(&self) -> String {
        self.data::<ShellData>().get_notice()
    }
}

/// A folder for the files of one test, gone again when it ends.
pub(crate) struct Folder(PathBuf);

impl Folder {
    pub(crate) fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("noCUE.Tests.{name}.{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder for the test");
        Self(folder)
    }

    pub(crate) fn write(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, content).expect("a file for the test");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
