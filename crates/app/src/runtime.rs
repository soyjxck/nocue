// SPDX-License-Identifier: GPL-3.0-or-later
//! Connects the app with the outside: what the user does in the window, what other threads post, the clock, and the tray icon.
//!
//! Everything the app does is a step, and there is one place where steps are carried out: `Ui::settle`. After them it sends what is
//! due, updates the window and the tray icon, and sets the clock for the next thing that happens by itself.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    rc::{Rc, Weak},
    thread,
    time::{Duration, Instant},
};

use nocue_core::{option::OptionValue, scene::Cue};
use nocue_window::{
    ColorData, CoolingData, CurveData, CurveKey, DevicesData, HomeData, LightingData, MainWindow, Numbers, Page, QuestionData,
    RadiatorData, SceneData, ScreenData, SettingsData, ShellData, Spot, StageData, Theme, Tray, WhoseData,
};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, PhysicalPosition, PhysicalSize, PlatformError, Timer, TimerMode};

use crate::{
    app::App,
    backdrop::{self, Light},
    desktop::{self, WindowId},
    icons,
    logic::{colors, colors::Hsv, curve_editor::Key, units},
    pages::{
        colors::show_presets,
        cooling::{Plan, Sizes, ticks},
        devices::DevicesPage,
    },
    rows::{Rows, place},
    shell::Body,
    tray::{self, TrayView},
};

type Step = Box<dyn FnOnce(&mut App)>;

const SIZE: LogicalSize = LogicalSize::new(984.0, 661.0);
/// Whoever hasn't touched the PC for longer may have left it, even with the window in front.
const STILL_THERE: Duration = Duration::from_secs(60);
/// How long the end of the program may wait for the service. Setup and a sign-out both give up after a few seconds.
const LAST_WORDS: Duration = Duration::from_millis(1200);
/// More failures than this within `RECENTLY` close the window instead of failing on and on.
const MOST_FAILURES: usize = 5;
const RECENTLY: Duration = Duration::from_secs(10);

pub struct Ui {
    app: RefCell<App>,
    waiting: RefCell<VecDeque<Step>>,
    /// Wakes the app when something is due.
    alarm: Timer,
    /// Draws the next frame of a preview.
    frames: Timer,
    tray: RefCell<Option<TrayIcon>>,
    failures: RefCell<VecDeque<Duration>>,
    /// Where the last window was and how large, for as long as the app runs.
    last_place: Cell<Option<(PhysicalPosition, PhysicalSize)>>,
    was_maximized: Cell<bool>,
}

struct TrayIcon {
    icon: Tray,
    profiles: Rows<nocue_window::Choice>,
    scenes: Rows<nocue_window::Choice>,
    shown: Option<(TrayView, bool)>,
}

/// How callbacks reach the app without keeping it alive.
#[derive(Clone)]
pub struct Link(Weak<Ui>);

impl Link {
    pub fn act(&self, step: impl FnOnce(&mut App) + 'static) {
        if let Some(ui) = self.0.upgrade() {
            ui.act(step);
        }
    }
}

thread_local! {
    static UI: RefCell<Weak<Ui>> = const { RefCell::new(Weak::new()) };
}

/// Something has been posted from another thread. Called on the window's thread.
pub fn collect_mail() {
    if let Some(ui) = UI.with_borrow(Weak::upgrade) {
        ui.settle();
    }
}

/// The application is currently mutably borrowed by settle. Raise its window on the next turn.
pub(crate) fn warn_about_heat() {
    Timer::single_shot(Duration::ZERO, || {
        if let Some(ui) = UI.with_borrow(Weak::upgrade) {
            if !ui.app.try_borrow().is_ok_and(|app| app.core.thermal.warning()) {
                return;
            }
            if ui.open_window().is_ok() {
                ui.act(crate::thermal_actions::present);
            } else {
                ui.act(crate::thermal_actions::cancel);
            }
        }
    });
}

/// A notification was clicked. Called on the window's thread, with what it leads to.
pub fn follow(target: String) {
    if let Some(ui) = UI.with_borrow(Weak::upgrade) {
        // Without a window there is nobody to tell. The tray icon is still there.
        let _ = ui.open_window();
        ui.act(move |app| app.follow(&target));
    }
}

impl Ui {
    pub fn new(app: App) -> Rc<Self> {
        let ui = Rc::new(Self {
            app: RefCell::new(app),
            waiting: RefCell::default(),
            alarm: Timer::default(),
            frames: Timer::default(),
            tray: RefCell::new(None),
            failures: RefCell::default(),
            last_place: Cell::new(None),
            was_maximized: Cell::new(false),
        });
        UI.set(Rc::downgrade(&ui));
        ui
    }

    pub fn link(self: &Rc<Self>) -> Link {
        Link(Rc::downgrade(self))
    }

    /// Does something with the app and everything that follows from it. When the app is busy, that is: when this is called from
    /// within a step, it is done right after.
    pub fn act(self: &Rc<Self>, step: impl FnOnce(&mut App) + 'static) {
        self.waiting.borrow_mut().push_back(Box::new(step));
        self.settle();
    }

    pub fn settle(self: &Rc<Self>) {
        let Ok(mut app) = self.app.try_borrow_mut() else { return };
        loop {
            // Taken out first: a step may add others.
            let step = self.waiting.borrow_mut().pop_front();
            let step = step.or_else(|| app.core.mail.collect().map(|step| step as Step));
            match step {
                Some(step) => self.careful(&mut app, step),
                None => {
                    self.careful(&mut app, App::send);
                    // Without threads, the answers are already there.
                    if app.core.mail.is_empty() && self.waiting.borrow().is_empty() {
                        break;
                    }
                }
            }
        }
        self.careful(&mut app, App::show);
        self.show_tray(&app);
        if let Some(is_watched) = is_watched(&app) {
            app.is_watched = is_watched;
        }
        self.careful(&mut app, App::speak_up);
        let now = app.core.now();
        let next = app.next_wake();
        let wants_to_quit = app.open.as_ref().is_some_and(|open| open.shell.wants_to_quit);
        if wants_to_quit {
            app.core.updates.explicit_quit();
        }
        drop(app);

        match next {
            Some(at) => {
                let link = self.link();
                self.alarm.start(TimerMode::SingleShot, at.saturating_sub(now) + Duration::from_millis(1), move || link.act(|_| {}));
            }
            None => self.alarm.stop(),
        }
        self.draw_frame();
        if wants_to_quit {
            quit();
        }
    }

    /// A mistake in the app must never take the tray icon with it. One that keeps coming back closes the window.
    fn careful(&self, app: &mut App, step: impl FnOnce(&mut App)) {
        if catch_unwind(AssertUnwindSafe(|| step(app))).is_ok() {
            return;
        }
        let now = app.core.now();
        let mut failures = self.failures.borrow_mut();
        failures.push_back(now);
        failures.retain(|at| now.saturating_sub(*at) < RECENTLY);
        if failures.len() < MOST_FAILURES {
            app.complain("Something went wrong in the app. Your cooling isn't affected.");
        } else {
            failures.clear();
            self.close_soon(app);
        }
    }

    /// Previews only run while they can be seen.
    fn draw_frame(self: &Rc<Self>) {
        self.frames.stop();
        let Ok(mut app) = self.app.try_borrow_mut() else { return };
        if app.open.as_ref().is_none_or(|open| open.window.window().is_minimized()) {
            return;
        }
        let mut next = None;
        self.careful(&mut app, |app| next = app.draw());
        if let Some(next) = next {
            let link = self.link();
            self.frames.start(TimerMode::SingleShot, next, move || {
                if let Some(ui) = link.0.upgrade() {
                    ui.draw_frame();
                }
            });
        }
    }

    // The window

    /// Opens the window, or brings the open one to the front.
    pub fn open_window(self: &Rc<Self>) -> Result<(), PlatformError> {
        // Busy means that the window is being opened or closed right now.
        let Ok(open) = self.app.try_borrow().map(|app| app.open.as_ref().map(|open| open.window.clone_strong())) else { return Ok(()) };
        if let Some(window) = open {
            bring_forward(&window);
            return Ok(());
        }
        let window = self.make_window()?;
        let is_visible = |(at, size): &(PhysicalPosition, PhysicalSize)| desktop::is_on_a_screen(at.x + size.width as i32 / 2, at.y + 16);
        match self.last_place.get().filter(is_visible) {
            Some((position, size)) => {
                window.window().set_size(size);
                window.window().set_position(position);
            }
            None => {
                window.window().set_size(SIZE);
                if let Some((x, y)) = desktop::centre(SIZE.width, SIZE.height) {
                    window.window().set_position(PhysicalPosition::new(x, y));
                }
            }
        }
        window.window().set_maximized(self.was_maximized.get());
        window.show()?;
        paint_title_bar(&window);
        listen_to_windows(&window, &self.link());
        bring_forward(&window);
        Ok(())
    }

    /// The window with everything in it, but not on the screen yet.
    pub fn make_window(self: &Rc<Self>) -> Result<MainWindow, PlatformError> {
        let window = MainWindow::new()?;
        let plan = Rc::default();
        connect(&window, &self.link(), &plan);
        window.invoke_relight();
        window.set_window_icon(icons::app(64));
        show_presets(&window);
        let theirs = window.clone_strong();
        self.act(move |app| {
            app.opened(theirs, plan);
            app.show_looks();
        });
        Ok(window)
    }

    /// Frees the window and everything in it. Not while the window itself is calling, so a moment later.
    fn close_soon(&self, app: &mut App) {
        // What the user set last isn't lost.
        app.devices(DevicesPage::let_go);
        if app.core.thermal.warning() {
            crate::thermal_actions::cancel(app);
        }
        let Some(open) = app.open.take() else { return };
        let window = open.window.window();
        self.was_maximized.set(window.is_maximized());
        // A maximised or minimised window is not where it belongs.
        if !window.is_maximized() && !window.is_minimized() {
            self.last_place.set(Some((window.position(), window.size())));
        }
        Timer::single_shot(Duration::ZERO, move || {
            let _ = open.window.hide();
            drop(open);
            // Give Slint a moment to let go of what it kept for the window.
            Timer::single_shot(Duration::from_millis(500), desktop::give_back_memory);
        });
    }

    pub fn close_window(self: &Rc<Self>) {
        let link = self.clone();
        self.act(move |app| link.close_soon(app));
    }

    /// Windows wants the program to end: Setup is about to replace it, or the user signs out. What the user did last still reaches the
    /// service. That is waited for right here, because once this returns Windows may end the program at any moment. The tray icon goes
    /// together with the program: its menu may be open right now.
    pub fn end(self: &Rc<Self>) {
        self.act(App::finish);
        let start = Instant::now();
        while self.app.try_borrow().map_or(true, |app| app.is_saving()) && start.elapsed() < LAST_WORDS {
            thread::sleep(Duration::from_millis(5));
            self.settle();
        }
        quit();
    }

    // The tray icon

    pub fn add_tray_icon(self: &Rc<Self>) -> Result<(), PlatformError> {
        let icon = Tray::new()?;
        let link = self.link();
        icon.on_open({
            let link = link.clone();
            move || {
                if let Some(ui) = link.0.upgrade() {
                    // Without a window there is nobody to tell. The icon stays, and the next click tries again.
                    let _ = ui.open_window();
                }
            }
        });
        icon.on_choose_profile({
            let link = link.clone();
            move |id| link.act(move |app| app.choose_profile_now(&id))
        });
        icon.on_choose_scene({
            let link = link.clone();
            move |id| link.act(move |app| app.core.session.choose_scene(Some(id.as_str()).filter(|id| !id.is_empty())))
        });
        icon.on_quit(move || {
            link.act(|app| {
                if app.core.backups.writing() {
                    app.complain("Wait for the backup to finish before quitting.");
                    return;
                }
                app.core.updates.explicit_quit();
                quit();
            })
        });
        let tray = TrayIcon { icon, profiles: Rows::default(), scenes: Rows::default(), shown: None };
        tray.icon.show()?;
        self.tray.replace(Some(tray));
        self.settle();
        Ok(())
    }

    pub fn update_on_exit(&self) -> Result<(), String> {
        let app = self.app.borrow();
        if crate::firmware::install_block(&app.core).is_some() {
            return Ok(());
        }
        app.core.updates.on_exit()
    }

    fn show_tray(&self, app: &App) {
        let mut tray = self.tray.borrow_mut();
        let Some(tray) = tray.as_mut() else { return };
        let view = tray::describe(&app.core);
        let on_dark = app.core.looks.dark_taskbar;
        if tray.shown.as_ref().is_some_and(|(before, dark)| *before == view && *dark == on_dark) {
            return;
        }
        if tray.shown.as_ref().is_none_or(|(before, dark)| before.is_alert != view.is_alert || *dark != on_dark) {
            tray.icon.set_picture(icons::tray(on_dark, view.is_alert, desktop::tray_icon_size()));
        }
        tray.icon.set_tip(view.tip.as_str().into());
        let choices = tray.profiles.choices(view.profiles.iter().cloned(), &view.active);
        tray.icon.set_profiles(choices.items);
        tray.icon.set_current(choices.current);
        let choices = tray.scenes.choices(view.scenes.iter().cloned(), &view.scene);
        tray.icon.set_scenes(choices.items);
        tray.icon.set_scene(choices.current);
        tray.shown = Some((view, on_dark));
    }

    /// Windows looks different now: other colours, another contrast, or another size of icons.
    pub fn looks_changed(self: &Rc<Self>) {
        if let Some(tray) = self.tray.borrow_mut().as_mut() {
            tray.shown = None;
        }
        self.act(|app| {
            app.core.looks = desktop::looks();
            app.show_looks();
            if let Some(open) = &app.open {
                paint_title_bar(&open.window);
            }
        });
    }

    #[cfg(test)]
    pub fn with<T>(&self, look: impl FnOnce(&mut App) -> T) -> T {
        look(&mut self.app.borrow_mut())
    }
}

fn quit() {
    // The service carries on. Only fails when the app is ending anyway.
    let _ = slint::quit_event_loop();
}

fn bring_forward(window: &MainWindow) {
    use slint::winit_030::WinitWindowAccessor;
    window.window().set_minimized(false);
    window.window().with_winit_window(|window| window.focus_window());
}

/// Whether somebody sees the window. `None` for one that exists only in memory.
fn is_watched(app: &App) -> Option<bool> {
    Some(foreground(app)? && desktop::idle_time() < STILL_THERE)
}

pub(crate) fn foreground(app: &App) -> Option<bool> {
    use slint::winit_030::WinitWindowAccessor;
    let window = app.open.as_ref()?.window.window();
    Some(window.with_winit_window(|window| window.has_focus())? && !window.is_minimized())
}

/// On Windows 11 the title bar takes the colours of the window, so that both are one piece. Windows 10 ignores this.
fn paint_title_bar(window: &MainWindow) {
    use slint::winit_030::{
        WinitWindowAccessor,
        winit::platform::windows::{Color, WindowExtWindows},
    };
    let theme = window.global::<Theme>();
    // In high contrast Windows knows best.
    let own = |color: slint::Color| (!theme.get_contrast()).then(|| Color::from_rgb(color.red(), color.green(), color.blue()));
    let (back, ink) = (own(theme.get_back()), own(theme.get_ink()));
    window.window().with_winit_window(|window| {
        window.set_title_background_color(back);
        window.set_title_text_color(ink.unwrap_or(Color::SYSTEM_DEFAULT));
    });
}

fn owner(app: &App) -> Option<WindowId> {
    use slint::winit_030::{
        WinitWindowAccessor,
        winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    };
    app.open.as_ref()?.window.window().with_winit_window(|window| match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(WindowId(handle.hwnd.get())),
        _ => None,
    })?
}

/// What Slint doesn't pass on: files from Explorer, and a window that is shown again after it was minimised, or comes to the front.
fn listen_to_windows(window: &MainWindow, link: &Link) {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
    let link = link.clone();
    let dropped: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    window.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::HoveredFile(_) => link.act(|app| app.hold_file(true)),
            WindowEvent::HoveredFileCancelled => link.act(|app| app.hold_file(false)),
            // Several files arrive one by one. They are collected and added together.
            WindowEvent::DroppedFile(file) => {
                dropped.borrow_mut().push(file.clone());
                if dropped.borrow().len() == 1 {
                    let (link, dropped) = (link.clone(), dropped.clone());
                    Timer::single_shot(Duration::ZERO, move || {
                        let files = dropped.take();
                        link.act(move |app| app.drop_files(files));
                    });
                }
            }
            WindowEvent::Resized(_) | WindowEvent::Focused(_) => {
                // Not from inside the event: the window doesn't know its new state yet.
                let link = link.clone();
                Timer::single_shot(Duration::ZERO, move || link.act(|_| {}));
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

/// Hands everything the user does in the window to the app.
fn connect(window: &MainWindow, link: &Link, plan: &Rc<RefCell<Plan>>) {
    let weak = window.as_weak();
    window.on_light_moved(move |width, height, x, y, back, lit| {
        if let Some(window) = weak.upgrade() {
            let scale = window.window().scale_factor();
            window.set_backdrop(backdrop::draw(&Light { size: (width, height), middle: (x, y), scale, back, lit }));
        }
    });
    /// `on_something(a, b) => page.method;` calls the method of that page with what it works on and the arguments.
    macro_rules! wire {
        ($data:expr, $page:ident: $($on:ident($($arg:ident),*) => |$self:ident, $cx:ident| $step:expr;)*) => {$({
            let link = link.clone();
            $data.$on(move |$($arg),*| link.act(move |app| app.$page(move |$self, $cx| $step)));
        })*};
    }
    macro_rules! on_app {
        ($data:expr, $($on:ident($($arg:ident),*) => |$app:ident| $step:expr;)*) => {$({
            let link = link.clone();
            $data.$on(move |$($arg),*| link.act(move |$app| $step));
        })*};
    }

    window.window().on_close_requested({
        let link = link.clone();
        move || {
            if let Some(ui) = link.0.upgrade() {
                ui.close_window();
            }
            CloseRequestResponse::HideWindow
        }
    });
    window.global::<Numbers>().on_read(|text, number| {
        let typed = if number.is_clock { units::parse_clock(&text) } else { units::parse(&text) };
        // A time may be any minute. Only the arrows go in larger steps.
        units::nearest(typed, number.value, number.least, number.most, if number.is_clock { 1 } else { number.step })
    });
    window.global::<Numbers>().on_clock(|minutes| units::clock(minutes).into());

    let shell = window.global::<ShellData>();
    on_app!(shell,
        on_open(page) => |app| app.go_to(page);
        on_dismiss_notice() => |app| if let Some(open) = &mut app.open { open.shell.dismiss_notice() };
        on_undo() => |app| app.undo();
    );
    let question = window.global::<QuestionData>();
    on_app!(question,
        on_tick_restore_keys(on) => |app| edit_question(app, |body| if let Body::Review { keys: Some(include), .. } = body { *include = on });
        on_entry_edited(text) => |app| edit_question(app, |body| if let Body::Name { value, .. } = body { *value = text.into() });
        on_tick_profile(i, on) => |app| edit_question(app, |body| if let Body::Import(plan) = body && let Some(tick) = place(i).and_then(|i| plan.profiles.get_mut(i)) { tick.on = on });
        on_tick_picture(i, on) => |app| edit_question(app, |body| if let Body::Import(plan) = body && let Some(tick) = place(i).and_then(|i| plan.pictures.get_mut(i)) { tick.on = on });
        on_accepted() => |app| app.accept_question();
        on_refused() => |app| app.refuse_question();
    );
    let home = window.global::<HomeData>();
    on_app!(home,
        on_fix_status(other) => |app| fix(app, 0, other);
        on_fix_other(i, other) => |app| if let Some(i) = place(i) { fix(app, i + 1, other) };
        on_choose_profile(id) => |app| app.choose_profile(&id);
        on_open_group(id) => |app| app.open_group(&id);
        on_open_device(id) => |app| app.open_device(&id);
    );
    let radiator = window.global::<RadiatorData>();
    wire!(radiator, home:
        on_flash() => |page, cx| page.radiator.replay(cx.core);
        on_tick(i) => |page, cx| page.radiator.tick(cx.core, place(i));
        on_accepted() => |page, cx| page.radiator.answer(cx, true);
        on_skipped() => |page, cx| page.radiator.answer(cx, false);
    );
    on_app!(window.global::<StageData>(), on_resized(width, height) => |app| app.resize_stage(width, height););

    let cooling = window.global::<CoolingData>();
    on_app!(cooling, on_choose_profile(id) => |app| app.choose_profile(&id); on_undo() => |app| app.undo(););
    wire!(cooling, cooling:
        on_new() => |page, cx| page.create(cx);
        on_copy() => |page, cx| page.copy(cx);
        on_rename() => |page, cx| page.rename(cx);
        on_delete() => |page, cx| page.delete(cx);
        on_choose_part(id) => |page, cx| page.choose_part(cx, &id);
        on_add_single_fan(id) => |page, cx| page.add_single_fan(cx, &id);
        on_follow_others() => |page, cx| page.follow_others(cx);
        on_forget_absent() => |page, cx| page.forget_absent(cx);
        on_choose_kind(id) => |page, cx| page.choose_kind(cx, &id);
        on_choose_sensor(id) => |page, cx| page.choose_sensor(cx, id);
        on_set_fixed(percent) => |page, cx| page.set_fixed(cx, percent);
        on_set_limit(degrees) => |page, cx| page.set_limit(cx, degrees);
        on_reset_calibration() => |_page, cx| cx.core.calibration.clear();
        on_calibrate_fan(fan) => |page, cx| page.calibrate(cx, &fan);
    );
    let curve = window.global::<CurveData>();
    wire!(curve, cooling:
        on_press(at) => |page, cx| page.press(cx, at);
        on_move(at, _pressed) => |page, cx| page.moved(cx, at);
        on_release() => |page, _cx| page.release();
        on_leave() => |page, _cx| page.leave();
        on_focus(on) => |page, cx| page.focus(cx, on);
        on_key(key, big) => |page, cx| page.key(cx, to_key(key), big);
        on_select(i) => |page, _cx| page.select(place(i));
        on_remove() => |page, cx| page.remove_point(cx);
        on_set_degrees(degrees) => |page, cx| page.set_degrees(cx, degrees);
        on_set_percent(percent) => |page, cx| page.set_percent(cx, percent);
    );
    curve.on_right_press({
        let link = link.clone();
        move |at| {
            // The menu opens at once or not at all, so this one can't wait for its turn.
            let Some(ui) = link.0.upgrade() else { return false };
            let can_remove = ui.app.try_borrow_mut().is_ok_and(|mut app| {
                let app = &mut *app;
                app.open.as_mut().is_some_and(|open| open.cooling.right_press(&app.core, &at))
            });
            ui.settle();
            can_remove
        }
    });
    curve.on_ticks(ticks);
    // Asked for while the window is being drawn, so it only looks at the plan that the page leaves here for it.
    curve.on_place({
        let plan = plan.clone();
        move |second, now_width, chosen_width, height, limit_width, width, tall, _| {
            let (x, y) = plan.borrow().place(second, Sizes { now_width, chosen_width, height, limit_width, plot: (width, tall) });
            Spot { x, y, width, height: tall }
        }
    });

    let color = window.global::<ColorData>();
    on_app!(color,
        on_preset(i) => |app| if let Some(preset) = place(i).and_then(|i| colors::PRESETS.get(i)) { app.pick_color(|now| now.moved_to(*preset)) };
        on_set_hue(hue) => |app| app.pick_color(|now| Hsv { hue, ..now });
        on_set_square(strength, brightness) => |app| app.pick_color(|now| Hsv { strength, brightness, ..now });
        on_set_code(text) => |app| if let Some(typed) = colors::parse(&text) { app.pick_color(|now| now.moved_to(typed)) };
    );

    let lighting = window.global::<LightingData>();
    on_app!(lighting, on_undo() => |app| app.undo(););
    wire!(lighting, lighting:
        on_set_on(on) => |page, cx| page.set_on(cx, on);
        on_set_brightness(percent) => |page, cx| page.set_brightness(cx, percent);
        on_choose_part(key) => |page, _cx| page.choose_part(key);
        on_follow_others() => |page, cx| page.follow_others(cx);
        on_identify() => |page, cx| page.identify(cx);
        on_choose_effect(id) => |page, cx| page.choose_effect(cx, &id);
        on_hover_effect(i) => |page, _cx| page.hover(i);
        on_choose_color(i) => |page, _cx| page.choose_color(place(i));
        on_add_color() => |page, cx| page.add_color(cx);
        on_remove_color(i) => |page, cx| page.remove_color(cx, place(i));
        on_choose_sensor(id) => |page, cx| page.choose_sensor(cx, id);
        on_set_cold(degrees) => |page, cx| page.set_cold(cx, degrees);
        on_set_hot(degrees) => |page, cx| page.set_hot(cx, degrees);
        on_set_speed(speed) => |page, cx| page.set_speed(cx, speed);
        on_set_backwards(on) => |page, cx| page.set_backwards(cx, on);
    );

    let screen = window.global::<ScreenData>();
    on_app!(screen,
        on_undo() => |app| app.undo();
        on_add() => |app| { let owner = owner(app); app.screen(|page, cx| page.choose_files(cx, owner)) };
        on_choose_face(id) => |app| { let owner = owner(app); app.screen(|page, cx| page.choose_face(cx, &id, owner)) };
    );
    wire!(screen, screen:
        on_set_on(on) => |page, cx| page.set_on(cx, on);
        on_set_brightness(percent) => |page, cx| page.set_brightness(cx, percent);
        on_choose_target(id) => |page, _cx| page.choose_target(id);
        on_follow_others() => |page, cx| page.follow_others(cx);
        on_resized(size) => |page, _cx| page.resize(size);
        on_choose_first(id) => |page, cx| page.choose_first(cx, id);
        on_choose_second(id) => |page, cx| page.choose_second(cx, id);
        on_choose_clock(id) => |page, cx| page.choose_clock(cx, &id);
        on_choose_picture(id) => |page, cx| page.choose_picture(cx, id);
        on_delete() => |page, cx| page.delete(cx);
        on_set_reading(on) => |page, cx| page.set_reading(cx, on);
        on_choose_color(i) => |page, _cx| page.choose_color(place(i));
        on_choose_rotation(id) => |page, cx| page.choose_rotation(cx, &id);
    );

    let devices = window.global::<DevicesData>();
    on_app!(devices,
        on_check_firmware() => |app| crate::firmware::ask(app, crate::firmware::Action::Check);
        on_copy_firmware() => |app| crate::firmware::copy_report(app);
        on_resume_firmware() => |app| crate::firmware::ask(app, crate::firmware::Action::Resume);
        on_clear_pause() => |app| crate::firmware::ask(app, crate::firmware::Action::Clear);
        on_undo() => |app| app.undo();
        on_fix(i, other) => |app| {
            let fix = app.open.as_ref().zip(place(i)).map(|(open, i)| open.devices.fix(i, other)).unwrap_or_default();
            app.fix(fix);
        };
        on_copy_report() => |app| app.settings(|page, cx| page.copy_diagnostics(cx));
        on_open_cooling() => |app| app.open_from_device(Page::Cooling);
        on_open_lighting() => |app| app.open_from_device(Page::Lighting);
        on_open_screen() => |app| app.open_from_device(Page::Screen);
        on_assign(action) => |app| crate::keys::assign(app, &action);
    );
    wire!(devices, devices:
        on_select_key(key) => |page, _cx| page.keys.select(key.into());
        on_edit_groups() => |page, cx| page.edit_groups(cx);
        on_pairing_guide() => |page, cx| page.pairing_guide(cx);
        on_pairing_copy() => |page, cx| page.pairing.copy(cx);
        on_watch_toggle() => |page, cx| page.pairing.toggle_watch(cx.core);
        on_bt_scan() => |page, cx| page.pairing.discover(cx);
        on_bt_pick(id) => |page, _cx| page.pairing.pick(&id);
        on_bt_pair() => |page, cx| page.pairing.ask(cx);
        on_pairing_mode(id) => |page, _cx| page.pairing.mode(&id);
        on_pairing_model(i, id) => |page, _cx| page.pairing.select(i, &id);
        on_open(id) => |page, cx| page.open(cx, &id);
        on_back() => |page, cx| page.back(cx);
        on_rename() => |page, cx| page.rename(cx);
        on_rename_part(i) => |page, cx| page.rename_part(cx, place(i));
        on_flash(i) => |page, cx| page.flash(cx, place(i));
        on_permit(on) => |page, cx| page.permit(cx, on);
        on_forget() => |page, cx| page.forget(cx);
        on_turn(option, on) => |page, cx| page.set(cx, &option, OptionValue::Switch(on));
        on_choose(option, id) => |page, cx| page.set(cx, &option, OptionValue::Choice(id.into()));
        on_edit_label(option, value) => |page, cx| page.edit_label(cx, &option, value.into());
        on_set_number(option, value, is_held) => |page, cx| page.change(cx, &option, OptionValue::Number(value), is_held);
        on_let_go() => |page, cx| page.let_go(cx);
        on_choose_color(option) => |page, _cx| page.choose_color(&option);
        on_back_to_usual(option) => |page, cx| page.back_to_usual(cx, &option);
    );

    let groups = window.global::<nocue_window::FanGroupsData>();
    wire!(groups, devices:
        on_build_profile() => |_page, cx| crate::pages::cooling::split::create(cx);
        on_select(id) => |page, _cx| page.groups.selected = id.into();
        on_create() => |page, cx| page.groups.name(cx, true);
        on_rename() => |page, cx| page.groups.name(cx, false);
        on_remove() => |page, cx| page.groups.remove(cx);
        on_mount(id) => |page, cx| page.groups.mount(cx, &id);
        on_assign(key, member) => |page, cx| page.groups.assign(cx, &key, member);
        on_move_fan(key, direction) => |page, cx| page.groups.shift(cx, &key, direction);
        on_flash(key) => |_page, cx| crate::pages::fan_groups::flash(cx, &key);
    );

    let scenes = window.global::<SceneData>();
    on_app!(scenes, on_undo() => |app| app.undo(); on_edit(page) => |app| app.edit_scene(page););
    wire!(scenes, scenes:
        on_choose(id) => |page, cx| page.choose(cx, &id);
        on_new() => |page, cx| page.create(cx);
        on_add_idea(id) => |page, cx| page.add_idea(cx, &id);
        on_open(id) => |page, _cx| page.open(&id);
        on_back() => |page, _cx| page.back();
        on_rename() => |page, cx| page.rename(cx);
        on_copy() => |page, cx| page.copy(cx);
        on_delete() => |page, cx| page.delete(cx);
        on_choose_profile(id) => |page, cx| page.choose_profile(cx, &id);
        on_leave(what) => |page, cx| page.leave(cx, what);
        on_forget_options() => |page, cx| page.forget_options(cx);
        on_add_option(id) => |page, cx| page.edit_option(cx, &id, None);
        on_option_switch(id, on) => |page, cx| page.edit_option(cx, &id, Some(OptionValue::Switch(on)));
        on_option_number(id, value) => |page, cx| page.edit_option(cx, &id, Some(OptionValue::Number(value)));
        on_option_choice(id, value) => |page, cx| page.edit_option(cx, &id, Some(OptionValue::Choice(value.into())));
        on_remove_option(id) => |page, cx| page.remove_option(cx, &id);
        on_add_time() => |page, cx| page.add_time(cx);
        on_add_program() => |page, cx| page.add_program(cx);
        on_add_locked() => |page, cx| page.add_cue(cx, Cue::Locked);
        on_add_dark() => |page, cx| page.add_cue(cx, Cue::Dark);
        on_add_sensor() => |page, cx| page.add_sensor(cx);
        on_add_alert() => |page, cx| page.add_cue(cx, Cue::Alert { critical: false });
        on_require_matches(all) => |page, cx| page.require_all(cx, all);
        on_toggle_day(i, bit) => |page, cx| page.toggle_day(cx, place(i), bit);
        on_choose_sensor(i, id) => |page, cx| page.choose_sensor(cx, place(i), &id);
        on_set_above(i, above) => |page, cx| page.set_above(cx, place(i), above);
        on_set_threshold(i, value, margin) => |page, cx| page.set_threshold(cx, place(i), value, margin);
        on_set_critical(i, critical) => |page, cx| page.set_critical(cx, place(i), critical);
        on_remove_cue(i) => |page, cx| page.remove_cue(cx, place(i));
        on_set_from(i, minutes) => |page, cx| page.set_time(cx, place(i), |from, _| *from = minutes.clamp(0, 1439) as u16);
        on_set_until(i, minutes) => |page, cx| page.set_time(cx, place(i), |_, until| *until = minutes.clamp(0, 1439) as u16);
        on_set_front(i, front) => |page, cx| page.set_front(cx, place(i), front);
        on_move_by(by) => |page, cx| page.move_by(cx, by);
    );
    on_app!(window.global::<WhoseData>(), on_choose(id) => |app| app.choose_whose(&id); on_follow() => |app| app.same_as_usual(););

    let settings = window.global::<SettingsData>();
    on_app!(settings,
        on_choose_thermal_source(id) => |app| app.core.thermal.choose(id.as_str());
        on_set_thermal_limit(value) => |app| app.core.thermal.limit(value, app.core.session.fahrenheit());
        on_arm_thermal(shutdown) => |app| { let window = owner(app); crate::thermal_actions::arm(app, window, shutdown) };
        on_disarm_thermal() => |app| crate::thermal_actions::cancel(app);
        on_save_backup() => |app| { let owner = owner(app); crate::pages::settings::backup::choose(app, owner, true) };
        on_restore_backup() => |app| { let owner = owner(app); crate::pages::settings::backup::choose(app, owner, false) };
        on_check_updates() => |app| crate::updates::Updates::check(&mut app.core,true);
        on_install_update() => |app| crate::updates::Updates::install(app);
        on_choose_update_mode(id) => |app| crate::updates::Updates::change(&mut app.core,Some(id.as_str()),None);
        on_set_update_previews(on) => |app| crate::updates::Updates::change(&mut app.core,None,Some(on));
    );
    on_app!(settings, on_quit() => |app| if app.core.backups.writing() {
        app.complain("Wait for the backup to finish before quitting.");
    } else if let Some(open) = &mut app.open { open.shell.wants_to_quit = true };);
    wire!(settings, settings:
        on_set_recording(on) => |page, cx| page.record(cx,on);
        on_set_web_enabled(on) => |page, cx| page.connect(cx, crate::integrations::Kind::Web, on);
        on_open_integrations() => |page, cx| page.open_companion(cx, crate::parts::Companion::Guide);
        on_open_audio() => |page, cx| page.open_companion(cx, crate::parts::Companion::Audio);
        on_open_presets() => |page, cx| page.open_companion(cx, crate::parts::Companion::Presets);
        on_open_onboard() => |page, cx| page.open_companion(cx, crate::parts::Companion::Onboard);
        on_set_rgb_enabled(on) => |page, cx| page.connect(cx, crate::integrations::Kind::Rgb, on);
        on_choose_unit(id) => |page, cx| page.choose_unit(cx, &id);
        on_set_starts_with_windows(on) => |page, cx| page.set_starts_with_windows(cx, on);
        on_test_warning() => |page, cx| page.test_warning(cx);
        on_import() => |page, cx| page.import(cx);
        on_copy_diagnostics() => |page, cx| page.copy_diagnostics(cx);
        on_read_licence() => |page, cx| page.read_licence(cx);
    );
}

fn edit_question(app: &mut App, edit: impl FnOnce(&mut Body)) {
    if let Some(question) = app.open.as_mut().and_then(|open| open.shell.question()) {
        edit(&mut question.body);
    }
}

fn fix(app: &mut App, message: usize, is_other: bool) {
    let fix = app.open.as_ref().map(|open| open.home.fix(message, is_other)).unwrap_or_default();
    app.fix(fix);
}

fn to_key(key: CurveKey) -> Key {
    match key {
        CurveKey::Left => Key::Left,
        CurveKey::Right => Key::Right,
        CurveKey::Up => Key::Up,
        CurveKey::Down => Key::Down,
        CurveKey::Next => Key::Next,
        CurveKey::Previous => Key::Previous,
        CurveKey::First => Key::First,
        CurveKey::Last => Key::Last,
        CurveKey::Add => Key::Add,
        CurveKey::Remove => Key::Remove,
    }
}
