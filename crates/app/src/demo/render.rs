// SPDX-License-Identifier: GPL-3.0-or-later
//! Draws the app off screen to PNG files, so its looks can be judged and compared without opening a window.

use std::{path::Path, rc::Rc, sync::Arc, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{EffectKind, ScreenFace},
    screen::WallClock,
};
use nocue_window::{MainWindow, Page};
use slint::{
    ComponentHandle, LogicalPosition,
    platform::{PointerEventButton, WindowEvent, software_renderer::MinimalSoftwareWindow},
};

use super::{
    DemoDesk,
    builds::BUILDS,
    data::{self, OWN_PROFILE},
    full, parts,
    service::{COOLER, Case, DemoService, MEMORY, Pc},
};
use crate::{
    app::{App, Clock},
    desktop::{Contrast, Looks},
    headless,
    logic::{
        advice::Fix,
        history,
        session::{Pace, Whose},
    },
    mail::Mail,
    runtime::Ui,
    shell::Body,
};

/// The space inside a window of 720 by 520, 1000 by 700 and 1360 by 900.
pub const SMALL: (f32, f32) = (704.0, 481.0);
pub const NORMAL: (f32, f32) = (984.0, 661.0);
pub const LARGE: (f32, f32) = (1344.0, 861.0);
/// The whole of a 4K screen at 150%.
const HUGE: (f32, f32) = (2560.0, 1400.0);

/// The whole app around a pretend service, with a window in memory. `headless::install` has to be called first on this thread.
pub struct Scene {
    pub service: Arc<DemoService>,
    pub ui: Rc<Ui>,
    pub window: MainWindow,
    pub screen: Rc<MinimalSoftwareWindow>,
}

impl Scene {
    pub fn new(pc: Pc, case: Case, size: (f32, f32), scale: f32) -> Result<Self, String> {
        Self::with_desk(pc, case, size, scale, Arc::default())
    }

    pub fn with_desk(pc: Pc, case: Case, size: (f32, f32), scale: f32, desk: Arc<DemoDesk>) -> Result<Self, String> {
        let service = Arc::new(DemoService::on(pc, case));
        let mail = Mail::without_threads();
        // The same evening every time.
        let wall = || WallClock { year: 2026, month: 12, day: 30, weekday: 3, hour: 21, minute: 47, second: 12, millisecond: 0 };
        let app = App::new(parts(service.clone()), desk, mail.clone(), Clock { now: headless::now, wall }, Looks::default());
        let ui = Ui::new(app);
        nocue_core::ipc::ServiceClient::listen(&*service, Box::new(move |event| mail.post(move |app| app.on_event(event))));
        ui.settle();
        let window = ui.make_window().map_err(|e| e.to_string())?;
        let screen = headless::newest().ok_or("There is no window in memory.")?;
        window.show().map_err(|e| e.to_string())?;
        headless::resize(&screen, size.0, size.1, scale);
        let scene = Self { service, ui, window, screen };
        scene.pass(0);
        Ok(scene)
    }

    /// Lets seconds pass. The service reports after each of them.
    pub fn pass(&self, seconds: usize) {
        for _ in 0..seconds {
            headless::pass(Duration::from_secs(1));
            self.service.advance();
            self.ui.settle();
        }
        self.catch_up();
    }

    /// Lets the window work through what has changed. Some of it only happens after a frame has been drawn.
    pub fn catch_up(&self) {
        for _ in 0..3 {
            headless::pass(Duration::from_millis(20));
            headless::picture(&self.screen);
            self.ui.settle();
        }
    }

    pub fn act(&self, step: impl FnOnce(&mut App) + 'static) {
        self.ui.act(step);
        self.catch_up();
    }

    pub fn look(&self, looks: Looks) {
        self.act(move |app| {
            app.core.looks = looks;
            app.show_looks();
        });
    }

    pub fn scroll_to_end(&self) {
        let size = self.window.window().size().to_logical(self.window.window().scale_factor());
        let position = LogicalPosition::new(size.width / 2.0, size.height / 2.0);
        let _ = self.window.window().dispatch_event_with_result(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -5000.0 });
        headless::pass(Duration::from_secs(1));
        let _ = self.window.window().dispatch_event_with_result(WindowEvent::PointerExited);
        self.catch_up();
    }
}

type Prepare = fn(&Scene);

pub struct Shot {
    pub name: &'static str,
    page: Page,
    pc: Pc,
    case: Case,
    prepare: Prepare,
    all_sizes: bool,
}

impl Shot {
    /// The window as it is on the picture, after the service has run for some seconds.
    pub fn scene(&self, size: (f32, f32), scale: f32, seconds: usize) -> Result<Scene, String> {
        let scene = Scene::new(self.pc, self.case, size, scale)?;
        scene.pass(seconds);
        let page = self.page;
        scene.act(move |app| app.go_to(page));
        (self.prepare)(&scene);
        scene.pass(2);
        Ok(scene)
    }
}

const fn shot(name: &'static str, page: Page, case: Case, prepare: Prepare) -> Shot {
    Shot { name, page, pc: Pc::Small, case, prepare, all_sizes: false }
}

/// Drawn in every size, and in high contrast as well.
const fn in_all_sizes(name: &'static str, page: Page, prepare: Prepare) -> Shot {
    Shot { name, page, pc: Pc::Small, case: Case::Normal, prepare, all_sizes: true }
}

const fn in_all_sizes_of(name: &'static str, page: Page, case: Case, prepare: Prepare) -> Shot {
    Shot { case, ..in_all_sizes(name, page, prepare) }
}

/// The PC full of devices.
const fn big(name: &'static str, page: Page, case: Case, prepare: Prepare) -> Shot {
    Shot { pc: Pc::Full, ..shot(name, page, case, prepare) }
}

/// The home page of one of the PCs in `builds.rs`.
const fn built(place: usize) -> Shot {
    Shot { pc: Pc::Built(&BUILDS[place]), ..shot(BUILDS[place].name, Page::Home, Case::Normal, NOTHING) }
}

const fn big_in_all_sizes(name: &'static str, page: Page, prepare: Prepare) -> Shot {
    Shot { all_sizes: true, ..big(name, page, Case::Normal, prepare) }
}

const NOTHING: Prepare = |_| {};

pub static SHOTS: &[Shot] = &[
    in_all_sizes("home", Page::Home, NOTHING),
    shot("home-icue", Page::Home, Case::IcueRunning, NOTHING),
    shot("home-too-hot", Page::Home, Case::TooHot, NOTHING),
    shot("home-pump-stopped", Page::Home, Case::PumpStopped, NOTHING),
    shot("home-pump-silent", Page::Home, Case::PumpSilent, NOTHING),
    shot("home-failsafe", Page::Home, Case::Failsafe, NOTHING),
    shot("home-troubles", Page::Home, Case::Troubles, NOTHING),
    shot("home-no-cooler", Page::Home, Case::NoCooler, NOTHING),
    shot("home-only-memory", Page::Home, Case::OnlyMemory, NOTHING),
    shot("home-small-cooler", Page::Home, Case::SmallCooler, NOTHING),
    shot("home-no-service", Page::Home, Case::NoService, |s| s.pass(20)),
    in_all_sizes("cooling", Page::Cooling, NOTHING),
    in_all_sizes("cooling-own", Page::Cooling, |s| {
        use_own(s);
        s.act(|app| app.cooling(|page, _| page.select(Some(2))));
    }),
    shot("cooling-hover", Page::Cooling, Case::Normal, |s| {
        use_own(s);
        move_mouse(s, 0.62, 0.62);
    }),
    shot("cooling-list", Page::Cooling, Case::Normal, |s| {
        use_own(s);
        click(s, PointerEventButton::Left, 0.545, 0.32);
        move_mouse(s, 0.545, 0.42);
    }),
    shot("cooling-menu", Page::Cooling, Case::Normal, |s| {
        use_own(s);
        click(s, PointerEventButton::Left, 0.724, 0.17);
        move_mouse(s, 0.74, 0.29);
    }),
    shot("cooling-remove", Page::Cooling, Case::Normal, |s| {
        use_own(s);
        click(s, PointerEventButton::Right, 0.5677, 0.6587);
    }),
    shot("cooling-tooltip", Page::Cooling, Case::Normal, |s| {
        use_own(s);
        move_mouse(s, 0.737, 0.046);
    }),
    shot("cooling-pump-fixed", Page::Cooling, Case::Normal, |s| {
        use_own(s);
        s.act(|app| app.cooling(|page, cx| page.choose_part(cx, "*pumps")));
    }),
    shot("cooling-pump", Page::Cooling, Case::Normal, |s| s.act(|app| app.cooling(|page, cx| page.choose_part(cx, "*pumps")))),
    shot("cooling-one-fan", Page::Cooling, Case::Normal, |s| {
        use_own(s);
        s.act(|app| app.cooling(|page, cx| page.choose_part(cx, &format!("{COOLER}/3"))));
    }),
    in_all_sizes("lighting", Page::Lighting, NOTHING),
    shot("lighting-one-fan", Page::Lighting, Case::Normal, |s| {
        s.act(|app| {
            app.lighting(|page, cx| {
                page.choose_part(format!("{COOLER}/fan2").into());
                page.choose_effect(cx, EffectKind::Spinner.name());
                page.choose_color(Some(0));
            });
        });
    }),
    shot("lighting-temperature", Page::Lighting, Case::Normal, |s| {
        s.act(|app| app.lighting(|page, cx| page.choose_effect(cx, EffectKind::Temperature.name())))
    }),
    shot("lighting-small-cooler", Page::Lighting, Case::SmallCooler, NOTHING),
    shot("lighting-icue", Page::Lighting, Case::IcueRunning, NOTHING),
    shot("lighting-off", Page::Lighting, Case::Normal, |s| s.act(|app| app.lighting(|page, cx| page.set_on(cx, false)))),
    in_all_sizes("screen", Page::Screen, NOTHING),
    shot("screen-dual", Page::Screen, Case::Normal, |s| {
        s.act(|app| {
            app.screen(|page, cx| {
                page.choose_face(cx, "dual", None);
                page.choose_color(Some(0));
            });
        });
    }),
    shot("screen-clock", Page::Screen, Case::Normal, |s| s.act(|app| app.screen(|page, cx| page.choose_face(cx, "clock", None)))),
    in_all_sizes("screen-picture", Page::Screen, |s| {
        s.service.add_samples();
        s.act(|app| {
            app.screen(|page, cx| {
                page.forget_library();
                page.choose_picture(cx, format!("{:032x}", 2).into());
            });
        });
    }),
    in_all_sizes("screen-no-pictures", Page::Screen, use_picture),
    shot("screen-none-chosen", Page::Screen, Case::Normal, |s| {
        s.service.add_samples();
        s.act(|app| app.screen(|page, _| page.forget_library()));
        use_picture(s);
    }),
    shot("screen-drop", Page::Screen, Case::Normal, |s| s.act(|app| app.hold_file(true))),
    shot("screen-none", Page::Screen, Case::SmallCooler, NOTHING),
    shot("screen-off", Page::Screen, Case::Normal, |s| s.act(|app| app.screen(|page, cx| page.set_on(cx, false)))),
    in_all_sizes("settings", Page::Settings, NOTHING),
    in_all_sizes("sensors", Page::Sensors, NOTHING),
    shot("settings-about", Page::Settings, Case::Normal, Scene::scroll_to_end),
    in_all_sizes("settings-test", Page::Settings, |s| s.act(|app| app.settings(|page, cx| page.test_warning(cx)))),
    in_all_sizes("settings-import", Page::Settings, |s| s.act(|app| app.settings(|page, cx| page.import(cx)))),
    shot("ask-close-icue", Page::Home, Case::IcueRunning, |s| s.act(|app| app.fix(Fix::CloseIcue))),
    shot("ask-name", Page::Cooling, Case::Normal, |s| {
        s.act(|app| app.cooling(|page, cx| page.create(cx)));
        s.act(|app| {
            if let Some(Body::Name { value, .. }) = app.open.as_mut().and_then(|open| open.shell.question()).map(|q| &mut q.body) {
                *value = "Quiet".into();
            }
        });
    }),
    shot("ask-copy", Page::Cooling, Case::Normal, |s| s.act(|app| app.cooling(|page, cx| page.set_fixed(cx, 50)))),
    shot("refused", Page::Cooling, Case::Normal, |s| {
        s.service.refuse(Some("The settings couldn't be saved. The disk may be full."));
        s.act(|app| app.cooling(|page, cx| page.set_limit(cx, 50)));
    }),
    shot("cooling-failsafe", Page::Cooling, Case::Failsafe, NOTHING),
    shot("lighting-pump-stopped", Page::Lighting, Case::PumpStopped, NOTHING),
    shot("restarting", Page::Cooling, Case::Normal, |s| {
        s.service.connect(false);
        s.ui.settle();
    }),
    shot("wrong-version", Page::Home, Case::WrongVersion, NOTHING),
    // A cooler that nobody has tried, and one that noCUE is to leave alone
    in_all_sizes_of("home-new-cooler", Page::Home, Case::NewCooler, NOTHING),
    shot("home-left-alone", Page::Home, Case::Normal, |s| s.act(|app| app.permit(COOLER, false))),
    shot("device-new-cooler", Page::Devices, Case::NewCooler, |s| open_device(s, COOLER)),
    // Where the fans are: asked at the first start, and PCs that are put together differently
    in_all_sizes_of("home-first-start", Page::Home, Case::FirstStart, NOTHING),
    in_all_sizes("home-white", Page::Home, be_white),
    built(0),
    built(1),
    built(2),
    built(3),
    built(4),
    built(5),
    built(6),
    built(7),
    built(8),
    built(9),
    built(10),
    built(11),
    built(12),
    built(13),
    // Scenes
    shot("scenes-none", Page::Scenes, Case::Normal, NOTHING),
    in_all_sizes("scenes", Page::Scenes, |s| have_scenes(s, Some("night"))),
    in_all_sizes("scene-page", Page::Scenes, |s| {
        have_scenes(s, None);
        s.act(|app| app.scenes(|page, _| page.open("game")));
    }),
    in_all_sizes("home-scenes", Page::Home, |s| have_scenes(s, Some("night"))),
    in_all_sizes("lighting-scene", Page::Lighting, |s| have_scenes(s, Some("night"))),
    shot("lighting-scene-usual", Page::Lighting, Case::Normal, |s| {
        have_scenes(s, Some("night"));
        s.act(|app| app.core.session.set_whose(Whose::Usual));
    }),
    shot("lighting-scene-open", Page::Lighting, Case::Normal, |s| {
        have_scenes(s, None);
        s.act(|app| app.core.session.set_whose(Whose::Scene("game".into())));
    }),
    shot("lighting-scene-none", Page::Lighting, Case::Normal, |s| have_scenes(s, None)),
    shot("cooling-scene", Page::Cooling, Case::Normal, |s| have_scenes(s, Some("night"))),
    shot("screen-scene", Page::Screen, Case::Normal, |s| have_scenes(s, Some("night"))),
    // Devices
    in_all_sizes("devices", Page::Devices, NOTHING),
    in_all_sizes("fan-groups", Page::Devices, |s| s.act(|app| app.devices(|page, cx| page.edit_groups(cx)))),
    shot("devices-icue", Page::Devices, Case::IcueRunning, NOTHING),
    shot("device-cooler", Page::Devices, Case::Normal, |s| open_device(s, COOLER)),
    shot("device-not-found", Page::Devices, Case::Troubles, |s| open_device(s, MEMORY)),
    // Faces that can't be made here yet
    shot("screen-design", Page::Screen, Case::Normal, |s| use_face(s, ScreenFace::Design)),
    shot("screen-slides", Page::Screen, Case::Normal, |s| use_face(s, ScreenFace::Slides)),
    // The PC full of devices
    big_in_all_sizes("full-home", Page::Home, NOTHING),
    big("full-home-troubles", Page::Home, Case::Troubles, NOTHING),
    big("full-home-pump-stopped", Page::Home, Case::PumpStopped, NOTHING),
    big("full-home-pump-silent", Page::Home, Case::PumpSilent, NOTHING),
    big("full-home-new-cooler", Page::Home, Case::NewCooler, NOTHING),
    big_in_all_sizes("full-cooling", Page::Cooling, |s| {
        s.act(|app| app.cooling(|page, cx| page.choose_controller(cx.core, full::HUB)));
    }),
    big("full-cooling-all-fans", Page::Cooling, Case::Normal, NOTHING),
    big("full-cooling-own-controller", Page::Cooling, Case::Normal, |s| {
        s.act(|app| app.cooling(|page, cx| page.choose_controller(cx.core, full::CASE)));
    }),
    big("full-cooling-one-fan", Page::Cooling, Case::Normal, |s| {
        s.act(|app| app.cooling(|page, cx| page.choose_part(cx, &format!("{}/4", full::CASE))));
    }),
    big("full-cooling-pump", Page::Cooling, Case::Normal, |s| s.act(|app| app.cooling(|page, cx| page.choose_part(cx, "*pumps")))),
    big("full-cooling-troubles", Page::Cooling, Case::Troubles, |s| {
        s.act(|app| app.cooling(|page, cx| page.choose_controller(cx.core, full::CASE)));
    }),
    big("full-cooling-absent", Page::Cooling, Case::Normal, |s| {
        s.act(|app| {
            let now = app.core.now();
            app.core.session.change_cooling(Pace::Click, now, |config| {
                if let Some(profile) = config.profiles.first_mut() {
                    profile.overrides.insert("commander-pro:OLD/2".into(), profile.fans.clone());
                }
            });
        });
        // The note stands below the list.
        s.scroll_to_end();
    }),
    big_in_all_sizes("full-lighting", Page::Lighting, NOTHING),
    big("full-lighting-device", Page::Lighting, Case::Normal, |s| choose_light(s, full::HUB)),
    big("full-lighting-part", Page::Lighting, Case::Normal, |s| {
        s.act(|app| {
            app.lighting(|page, cx| {
                page.choose_part(format!("{}/chain-07", full::HUB).into());
                page.choose_effect(cx, EffectKind::Spinner.name());
            });
        });
    }),
    big_in_all_sizes("full-lighting-keyboard", Page::Lighting, |s| choose_light(s, full::KEYBOARD)),
    big("full-lighting-mouse", Page::Lighting, Case::Normal, |s| choose_light(s, full::MOUSE)),
    big("full-lighting-strips", Page::Lighting, Case::Normal, |s| choose_light(s, full::NODE)),
    big_in_all_sizes("full-screen", Page::Screen, NOTHING),
    big("full-screen-own", Page::Screen, Case::Normal, |s| s.act(|app| app.screen(|page, _| page.choose_screen(full::BLOCK_SCREEN)))),
    big("full-screen-follows", Page::Screen, Case::Normal, |s| s.act(|app| app.screen(|page, _| page.choose_screen(full::HUB_SCREEN)))),
    big_in_all_sizes("full-devices", Page::Devices, NOTHING),
    big("full-devices-troubles", Page::Devices, Case::Troubles, NOTHING),
    big_in_all_sizes("full-sensors", Page::Sensors, NOTHING),
    // What noCUE can't control yet stands at the end.
    big("full-devices-end", Page::Devices, Case::Normal, Scene::scroll_to_end),
    big("full-device-hub", Page::Devices, Case::Normal, |s| open_device(s, full::HUB)),
    big_in_all_sizes("full-device-controller", Page::Devices, |s| open_device(s, full::CASE)),
    big("full-device-keyboard", Page::Devices, Case::Normal, |s| open_device(s, full::KEYBOARD)),
    big_in_all_sizes("full-device-mouse", Page::Devices, |s| open_device(s, full::MOUSE)),
    Shot { all_sizes: true, ..big("firmware-mouse", Page::Devices, Case::FirmwareMouse, |s| open_device(s, full::KATAR)) },
    Shot { all_sizes: true, ..big("firmware-paused", Page::Devices, Case::FirmwarePaused, NOTHING) },
    big("full-device-options", Page::Devices, Case::Normal, |s| {
        open_device(s, full::MOUSE);
        s.scroll_to_end();
    }),
    big("full-device-colour", Page::Devices, Case::Normal, |s| {
        open_device(s, full::KEYBOARD);
        s.act(|app| app.devices(|page, _| page.choose_color("lock.color")));
        s.scroll_to_end();
    }),
    big_in_all_sizes("full-device-power", Page::Devices, |s| open_device(s, full::POWER)),
    big("full-device-gone", Page::Devices, Case::Troubles, |s| open_device(s, full::HEADSET)),
    big("full-device-new-cooler", Page::Devices, Case::NewCooler, |s| open_device(s, full::NEW)),
    big("full-device-absent", Page::Devices, Case::Normal, |s| {
        s.act(|app| {
            let now = app.core.now();
            app.core.session.change_device("k95:OLD", Pace::Click, now, |config| config.name = Some("Old keyboard".into()));
        });
        open_device(s, "k95:OLD");
    }),
    big("full-ask-rename", Page::Devices, Case::Normal, |s| {
        open_device(s, full::HUB);
        s.act(|app| app.devices(|page, cx| page.rename_part(cx, Some(3))));
    }),
];

/// The way the settings can be from an earlier version, or once the last picture has been deleted.
fn use_picture(scene: &Scene) {
    use_face(scene, ScreenFace::Image);
}

/// One that somebody else has made, or an earlier version of the app.
fn use_face(scene: &Scene, face: ScreenFace) {
    scene.act(move |app| {
        let now = app.core.now();
        app.core.session.change_screen(None, Pace::Click, now, |c| c.face = face);
    });
}

/// Three of them, and the one that the user has chosen.
fn have_scenes(scene: &Scene, chosen: Option<&'static str>) {
    scene.act(move |app| {
        let now = app.core.now();
        app.core.session.change_scenes(Pace::Click, now, |all| *all = data::scenes());
        app.core.session.choose_scene(chosen);
    });
    scene.pass(2);
}

fn be_white(scene: &Scene) {
    scene.act(|app| {
        let now = app.core.now();
        app.core.session.change_lighting(Pace::Click, now, |lighting| *lighting = data::white());
    });
}

fn open_device(scene: &Scene, id: &'static str) {
    scene.act(move |app| app.devices(|page, cx| page.open(cx, id)));
}

fn choose_light(scene: &Scene, id: &'static str) {
    scene.act(move |app| app.lighting(|page, _| page.choose_device(id)));
}

fn use_own(scene: &Scene) {
    scene.act(|app| app.choose_profile(OWN_PROFILE));
}

/// To a place given as parts of the window.
fn move_mouse(scene: &Scene, x: f32, y: f32) -> LogicalPosition {
    let size = scene.window.window().size().to_logical(scene.window.window().scale_factor());
    let position = LogicalPosition::new(size.width * x, size.height * y);
    let _ = scene.window.window().dispatch_event_with_result(WindowEvent::PointerMoved { position });
    scene.catch_up();
    position
}

fn click(scene: &Scene, button: PointerEventButton, x: f32, y: f32) {
    let position = move_mouse(scene, x, y);
    let _ = scene.window.window().dispatch_event_with_result(WindowEvent::PointerPressed { position, button });
    let _ = scene.window.window().dispatch_event_with_result(WindowEvent::PointerReleased { position, button });
    scene.catch_up();
}

/// Windows 11's contrast theme "Aquatic".
const CONTRAST: Contrast = Contrast {
    window: Rgb::new(0x20, 0x20, 0x20),
    window_text: Rgb::WHITE,
    button: Rgb::new(0x20, 0x20, 0x20),
    button_text: Rgb::WHITE,
    highlight: Rgb::new(0x8E, 0xE3, 0xF0),
    highlight_text: Rgb::new(0x26, 0x3B, 0x50),
    gray_text: Rgb::new(0xA6, 0xA6, 0xA6),
};

pub fn run(folder: &Path, only: Option<&str>) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("The folder can't be made: {e}"))?;
    headless::install().map_err(|e| e.to_string())?;
    let light = Looks { dark: false, dark_taskbar: false, ..Looks::default() };
    let contrast = Looks { contrast: Some(CONTRAST), ..Looks::default() };
    let looks = [("dark", Looks::default()), ("light", light), ("contrast", contrast)];
    let sizes = [(NORMAL, "", 1.25), (SMALL, "-small", 1.25), (LARGE, "-large", 1.25), (HUGE, "-huge", 1.5), (NORMAL, "-100", 1.0)];
    for shot in SHOTS {
        for (size, suffix, scale) in sizes {
            if !suffix.is_empty() && !shot.all_sizes {
                continue;
            }
            let is_wanted = |look: &str| only.is_none_or(|only| format!("{}{suffix}-{look}", shot.name).contains(only));
            if !looks.iter().any(|(look, _)| is_wanted(look)) {
                continue;
            }
            // The lines start five minutes ago.
            let has_lines = matches!(shot.page, Page::Home | Page::Sensors);
            let scene = shot.scene(size, scale, if has_lines { history::SECONDS } else { 10 })?;
            for (look, looks) in looks {
                if !is_wanted(look) || !matches!(look, "dark" | "light") && !(shot.all_sizes && suffix.is_empty()) {
                    continue;
                }
                scene.look(looks);
                let path = folder.join(format!("{}{suffix}-{look}.png", shot.name));
                headless::save(&headless::picture(&scene.screen), &path)
                    .map_err(|e| format!("{} can't be written: {e}", path.display()))?;
            }
        }
    }
    Ok(())
}
