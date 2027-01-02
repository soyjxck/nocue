// SPDX-License-Identifier: GPL-3.0-or-later
//! Connects the app with the outside: what the user does in the window, what other threads post, the clock, and the tray icon.
//!
//! Everything the app does is a step, and there is one place where steps are carried out: `Ui::settle`. After them it sends what is
//! due, updates the window and the tray icon, and sets the clock for the next thing that happens by itself.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::{Rc, Weak},
    time::Duration,
};

#[cfg(any(windows, test))]
use crate::app::LAST_WORDS;
#[cfg(any(windows, test))]
use std::{thread, time::Instant};

pub use crate::runner::Timer;
#[cfg(any(test, feature = "demo"))]
pub use crate::runner::{advance_timers, reset_timers};
use nocue_core::{option::OptionValue, scene::Cue};
use nocue_window::{
    ColorData, CoolingData, CurveData, CurveKey, DevicesData, HomeData, LightingData, MainWindow, Numbers, Page, QuestionData,
    RadiatorData, SceneData, ScreenData, SettingsData, ShellData, Spot, StageData, Theme, WhoseData,
};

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
    rows::place,
    runner::{self, Event},
    shell::Body,
};

type Step = Box<dyn FnOnce(&mut App)>;

/// Whoever hasn't touched the PC for longer may have left it, even with the window in front.
const STILL_THERE: Duration = Duration::from_secs(60);
const BACKGROUND_FRAME: Duration = Duration::from_secs(1);
/// More failures than this within `RECENTLY` close the window instead of failing on and on.
const MOST_FAILURES: usize = 5;
const RECENTLY: Duration = Duration::from_secs(10);

pub struct Ui {
    app: RefCell<App>,
    waiting: RefCell<VecDeque<Step>>,
    /// Wakes the app when something is due.
    alarm: Timer,
    alarm_at: Cell<Option<Duration>>,
    /// Draws the next frame of a preview.
    frames: Timer,
    last_frame: Cell<Option<(Page, Duration)>>,
    #[cfg(target_os = "linux")]
    failed: Cell<bool>,
    #[cfg(windows)]
    tray: RefCell<Option<TrayIcon>>,
    failures: RefCell<VecDeque<Duration>>,
}

#[cfg(windows)]
use crate::{
    desktop::notification_icon::Tray,
    rows::Rows,
    tray::{self, TrayView},
};
#[cfg(windows)]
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
    fn request_quit(&self) {
        if let Some(ui) = self.0.upgrade() {
            ui.request_quit();
        }
    }

    pub fn act(&self, step: impl FnOnce(&mut App) + 'static) {
        if let Some(ui) = self.0.upgrade() {
            #[cfg(target_os = "linux")]
            mark_activity();
            ui.act(step);
        }
    }
}

thread_local! {
    static UI: RefCell<Weak<Ui>> = const { RefCell::new(Weak::new()) };
    #[cfg(target_os = "linux")]
    static LAST_ACTIVITY: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

// Wayland does not generally expose the last input to other applications. At least
// pause after a minute without interaction with this window or a fresh activation.
#[cfg(target_os = "linux")]
pub(crate) fn mark_activity() {
    LAST_ACTIVITY.set(crate::now());
}

fn idle_time() -> Duration {
    let idle = desktop::idle_time();
    #[cfg(target_os = "linux")]
    let idle = idle.max(crate::now().saturating_sub(LAST_ACTIVITY.get()));
    idle
}

/// A temperature warning must be presented after the current step and only once the window is open.
pub(crate) fn warn_about_heat() {
    #[cfg(any(test, feature = "demo"))]
    if !runner::running() {
        Timer::single_shot(Duration::ZERO, || {
            if let Some(ui) = UI.with_borrow(Weak::upgrade)
                && ui.warning()
            {
                ui.act(crate::thermal_actions::present);
            }
        });
        return;
    }
    runner::post(Event::Heat);
}

/// A notification was clicked. Called on the window's thread, with what it leads to.
pub fn follow(target: String) {
    if let Some(ui) = UI.with_borrow(Weak::upgrade) {
        ui.act(move |app| app.follow(&target));
    }
}

impl Ui {
    pub fn new(app: App) -> Rc<Self> {
        let ui = Rc::new(Self {
            app: RefCell::new(app),
            waiting: RefCell::default(),
            alarm: Timer::default(),
            alarm_at: Cell::new(None),
            frames: Timer::default(),
            last_frame: Cell::default(),
            #[cfg(target_os = "linux")]
            failed: Cell::default(),
            #[cfg(windows)]
            tray: RefCell::new(None),
            failures: RefCell::default(),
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
        if let Some(is_watched) = is_watched(&app) {
            app.is_watched = is_watched;
        }
        self.careful(&mut app, App::speak_up);
        self.careful(&mut app, App::show);
        #[cfg(windows)]
        self.show_tray(&app);
        #[cfg(target_os = "linux")]
        if self.failed.get() && !app.core.backups.busy() {
            quit();
            return;
        }
        if app.ready_to_quit() {
            quit();
            return;
        }
        let now = app.core.now();
        let next = app.next_wake();
        drop(app);

        // A distant update check or profile deadline can stay unchanged over thousands of reports.
        // Keep a single wait in the scheduler until its deadline actually changes.
        if self.alarm_at.replace(next) != next {
            if let Some(at) = next {
                let weak = Rc::downgrade(self);
                let delay = at.saturating_sub(now).saturating_add(Duration::from_millis(1));
                self.alarm.start(delay, move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.alarm_at.set(None);
                        ui.settle();
                    }
                });
            } else {
                self.alarm.stop();
            }
        }
        // Alerts, dialog changes and other UI updates must still paint while previews are paused.
        self.draw_frame(true);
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
            crate::thermal_actions::unavailable(app);
            self.close_soon(app);
            #[cfg(target_os = "linux")]
            {
                // There is no tray on Linux from which to recreate the window.
                eprintln!("noCUE encountered repeated errors and will close. Your cooling is unaffected.");
                self.failed.set(true);
                if app.core.backups.busy() {
                    runner::post(Event::Hide);
                } else {
                    quit();
                }
            }
        }
    }

    /// Service reports can also ask for frames, so limiting the timer alone is insufficient.
    fn draw_frame(self: &Rc<Self>, settled: bool) {
        self.frames.stop();
        let Ok(mut app) = self.app.try_borrow_mut() else { return };
        let Some(open) = app.open.as_ref().filter(|open| open.window.is_visible() && !open.window.is_minimized()) else {
            self.last_frame.set(None);
            return;
        };
        if settled {
            runner::refresh();
        }
        let page = open.shell.page;
        let now = app.core.now();
        let front = foreground(&app);
        let idle = if front.is_some() { idle_time() } else { Duration::ZERO };
        let active = front.unwrap_or_else(|| open.window.is_active());
        let last = self.last_frame.get().filter(|(on, _)| *on == page).map(|(_, at)| at);
        let Some(wait) = preview_wait(now, last, active, idle) else {
            self.last_frame.set(None);
            return;
        };
        let mut next = Some(wait);
        if wait.is_zero() {
            next = None;
            self.careful(&mut app, |app| next = app.draw());
            self.last_frame.set(Some((page, now)));
            if !settled {
                runner::refresh();
            }
        }
        if let Some(next) = next {
            let link = self.link();
            self.frames.start(next, move || {
                if let Some(ui) = link.0.upgrade() {
                    ui.draw_frame(false);
                }
            });
        }
    }

    // The window

    pub fn warning(&self) -> bool {
        self.app.try_borrow().is_ok_and(|app| app.core.thermal.warning())
    }

    /// The window with everything in it, but not on the screen yet.
    pub fn make_window(self: &Rc<Self>) -> Result<MainWindow, String> {
        let window = MainWindow::default();
        let plan = Rc::default();
        connect(&window, &self.link(), &plan);
        window.set_window_icon(icons::app(64));
        show_presets(&window);
        let theirs = window.clone();
        self.act(move |app| {
            app.opened(theirs, plan);
            app.show_looks();
        });
        Ok(window)
    }

    /// Ask the event loop to release the native window after any current callbacks have returned.
    fn close_soon(&self, app: &mut App) {
        // What the user set last isn't lost.
        app.devices(DevicesPage::let_go);
        app.core.session.expire_scene_undo();
        if app.core.thermal.warning() {
            crate::thermal_actions::cancel(app);
        }
        let Some(open) = app.open.take() else { return };
        if open.window.hwnd() != 0 {
            runner::post(Event::Hide);
        }
        open.window.set_visible(false);
        self.frames.stop();
        self.last_frame.set(None);
    }

    /// A number editor may enqueue its change through a nested callback. Queue the close
    /// behind that change even when we are already inside a controller step.
    fn after_edit(self: &Rc<Self>, step: impl FnOnce(&mut App) + 'static) {
        let ui = self.clone();
        self.act(move |app| {
            if let Some(open) = &app.open {
                open.window.commit_number();
            }
            ui.act(step);
        });
    }

    pub fn close_window(self: &Rc<Self>) {
        let ui = self.clone();
        self.after_edit(move |app| ui.close_soon(app));
    }

    pub fn request_quit(self: &Rc<Self>) {
        self.after_edit(App::request_quit);
    }

    /// Windows wants the program to end: Setup is about to replace it, or the user signs out. What the user did last still reaches the
    /// service. That is waited for right here, because once this returns Windows may end the program at any moment. The tray icon goes
    /// together with the program: its menu may be open right now.
    #[cfg(any(windows, test))]
    pub fn end(self: &Rc<Self>) {
        self.after_edit(App::finish);
        let start = Instant::now();
        while self.app.try_borrow().map_or(true, |app| app.is_saving()) && start.elapsed() < LAST_WORDS {
            thread::sleep(Duration::from_millis(5));
            self.settle();
        }
        quit();
    }

    // The tray icon

    #[cfg(windows)]
    pub fn add_tray_icon(self: &Rc<Self>) -> Result<(), String> {
        let icon = Tray::new()?;
        let link = self.link();
        icon.on_open(|| runner::post(Event::Show));
        icon.on_choose_profile({
            let link = link.clone();
            move |id| link.act(move |app| app.choose_profile_now(&id))
        });
        icon.on_choose_scene({
            let link = link.clone();
            move |id| link.act(move |app| app.core.session.choose_scene(Some(id.as_str()).filter(|id| !id.is_empty())))
        });
        icon.on_quit(move || link.request_quit());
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

    #[cfg(windows)]
    fn show_tray(&self, app: &App) {
        let mut tray = self.tray.borrow_mut();
        let Some(tray) = tray.as_mut() else { return };
        let mut view = tray::describe(&app.core);
        if app.core.thermal.armed() {
            view.tip.push_str("\nHigh temperature action armed");
        }
        if app.core.has_pending_problem() {
            view.is_alert = true;
            view.tip.push_str("\nOpen noCUE to check a problem");
        }
        let on_dark = app.core.looks.dark_taskbar;
        if tray.shown.as_ref().is_some_and(|(before, dark)| *before == view && *dark == on_dark) {
            return;
        }
        if tray.shown.as_ref().is_none_or(|(before, dark)| before.is_alert != view.is_alert || *dark != on_dark) {
            tray.icon.set_picture(icons::tray(on_dark, view.is_alert, desktop::tray_icon_size()));
        }
        tray.icon.set_tip(view.tip.clone());
        let choices = tray.profiles.choices(view.profiles.iter().cloned(), &view.active);
        tray.icon.set_profiles(choices.items);
        tray.icon.set_current(choices.current);
        let choices = tray.scenes.choices(view.scenes.iter().cloned(), &view.scene);
        tray.icon.set_scenes(choices.items);
        tray.icon.set_scene(choices.current);
        tray.shown = Some((view, on_dark));
    }

    /// Windows looks different now: other colours, another contrast, or another size of icons.
    #[cfg(windows)]
    pub fn looks_changed(self: &Rc<Self>) {
        if let Some(tray) = self.tray.borrow_mut().as_mut() {
            tray.shown = None;
        }
        self.act(|app| {
            app.core.looks = desktop::looks();
            app.show_looks();
        });
    }

    #[cfg(test)]
    pub fn with<T>(&self, look: impl FnOnce(&mut App) -> T) -> T {
        look(&mut self.app.borrow_mut())
    }
}

fn quit() {
    runner::post(Event::Quit);
}

/// None pauses until the next activation, input or service report.
fn preview_wait(now: Duration, last: Option<Duration>, active: bool, idle: Duration) -> Option<Duration> {
    if idle >= STILL_THERE {
        None
    } else if let Some(last) = last
        && !active
    {
        Some(BACKGROUND_FRAME.saturating_sub(now.saturating_sub(last)))
    } else {
        Some(Duration::ZERO)
    }
}

/// Whether somebody sees the window. `None` for one that exists only in memory.
fn is_watched(app: &App) -> Option<bool> {
    Some(foreground(app)? && idle_time() < STILL_THERE)
}

pub(crate) fn foreground(app: &App) -> Option<bool> {
    let window = &app.open.as_ref()?.window;
    let visible = window.is_visible() && !window.is_minimized();
    #[cfg(windows)]
    {
        (window.hwnd() != 0).then(|| visible && WindowId(window.hwnd()).in_front())
    }
    #[cfg(target_os = "linux")]
    {
        #[cfg(any(test, feature = "demo"))]
        if !runner::running() {
            return None;
        }
        Some(visible && window.is_active())
    }
}

pub fn paint_title_bar(window: &MainWindow) {
    let theme = window.global::<Theme>();
    let own = |color: nocue_window::Color| (!theme.get_contrast()).then(|| (color.red(), color.green(), color.blue()));
    if window.hwnd() != 0 {
        desktop::paint_title_bar(WindowId(window.hwnd()), own(theme.get_back()), own(theme.get_ink()));
    }
}

fn owner(app: &App) -> Option<WindowId> {
    let handle = app.open.as_ref()?.window.hwnd();
    (handle != 0).then_some(WindowId(handle))
}

/// Hands everything the user does in the window to the app.
fn connect(window: &MainWindow, link: &Link, plan: &Rc<RefCell<Plan>>) {
    let weak = window.as_weak();
    // Liquid Glass stretches one small texture across the window. Classic's pool
    // follows the hardware and depends on the page, window size and DPI.
    let last_light = Cell::new(None);
    window.on_light_moved(move |width, height, x, y, back, lit| {
        if let Some(window) = weak.upgrade() {
            let theme = window.global::<Theme>();
            let glass = theme.get_glass().then(|| theme.get_dark());
            let scale = window.scale_factor();
            let key = Some((glass, back, glass.is_none().then_some((width, height, x, y, scale, lit))));
            if key == last_light.get() {
                return;
            }
            window.set_backdrop(backdrop::draw(&Light { size: (width, height), middle: (x, y), scale, back, lit, glass }));
            last_light.set(key);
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

    on_app!(window,
        on_drop_files(files) => |app| app.drop_files(files);
        on_hold_file(over) => |app| app.hold_file(over);
    );
    window.global::<Numbers>().on_read(|text, number| {
        let typed = if number.is_clock { units::parse_clock(&text) } else { units::parse(&text) };
        // A time may be any minute. Only the arrows go in larger steps.
        units::nearest(typed, number.value, number.least, number.most, if number.is_clock { 1 } else { number.step })
    });
    window.global::<Numbers>().on_clock(units::clock);

    let shell = window.global::<ShellData>();
    on_app!(shell,
        on_open(page) => |app| app.go_to(page);
        on_dismiss_notice() => |app| if let Some(open) = &mut app.open { open.shell.dismiss_notice() };
        on_undo() => |app| app.undo();
    );
    let question = window.global::<QuestionData>();
    on_app!(question,
        on_tick_restore_keys(on) => |app| edit_question(app, |body| if let Body::Review { keys: Some(include), .. } = body { *include = on });
        on_entry_edited(text) => |app| edit_question(app, |body| if let Body::Name { value, .. } = body { *value = text });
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
        on_move(at, pressed) => |page, cx| {
            if !pressed {
                page.release();
            }
            page.moved(cx, at);
        };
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
        on_select_key(key) => |page, _cx| page.keys.select(key);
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
        on_choose(option, id) => |page, cx| page.set(cx, &option, OptionValue::Choice(id));
        on_edit_label(option, value) => |page, cx| page.edit_label(cx, &option, value);
        on_set_number(option, value, is_held) => |page, cx| page.change(cx, &option, OptionValue::Number(value), is_held);
        on_let_go() => |page, cx| page.let_go(cx);
        on_choose_color(option) => |page, _cx| page.choose_color(&option);
        on_back_to_usual(option) => |page, cx| page.back_to_usual(cx, &option);
    );

    let groups = window.global::<nocue_window::FanGroupsData>();
    wire!(groups, devices:
        on_build_profile() => |_page, cx| crate::pages::cooling::split::create(cx);
        on_select(id) => |page, _cx| page.groups.selected = id;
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
        on_option_choice(id, value) => |page, cx| page.edit_option(cx, &id, Some(OptionValue::Choice(value)));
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
    let quit = link.clone();
    settings.on_quit(move || quit.request_quit());
    on_app!(settings,
        on_choose_theme(id) => |app| app.choose_appearance(Some(&id), None);
        on_choose_color_mode(id) => |app| app.choose_appearance(None, Some(&id));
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
        on_copy_observations() => |page, cx| page.copy_observations(cx);
        on_open_community() => |page, cx| page.open_companion(cx, crate::parts::Companion::Community);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo::service::Case, headless, tests::scene};

    #[test]
    fn previews_pause_on_idle_and_resume_immediately_in_front() {
        let now = Duration::from_secs(9);
        let last = Some(now - Duration::from_millis(10));
        for active in [false, true] {
            assert_eq!(preview_wait(now, last, active, STILL_THERE), None);
            assert_eq!(preview_wait(now, None, active, STILL_THERE), None);
        }
        assert_eq!(preview_wait(now, last, false, Duration::ZERO), Some(Duration::from_millis(990)));
        assert_eq!(preview_wait(now, last, true, Duration::ZERO), Some(Duration::ZERO));
    }

    #[test]
    fn reports_cannot_speed_up_background_previews() {
        let s = scene(Case::Normal);
        s.ui.act(|app| app.go_to(Page::Lighting));
        s.window.set_active(false);
        let first = s.ui.last_frame.get();
        assert!(matches!(first, Some((Page::Lighting, _))));
        for _ in 0..9 {
            headless::pass(Duration::from_millis(100));
            s.ui.settle();
            assert_eq!(s.ui.last_frame.get(), first);
        }
        headless::pass(Duration::from_millis(100));
        s.ui.settle();
        assert_ne!(s.ui.last_frame.get(), first);
        s.window.set_minimized(true);
        s.ui.settle();
        assert_eq!(s.ui.last_frame.get(), None);
        s.window.set_minimized(false);
        s.window.set_active(true);
        s.ui.settle();
        assert_eq!(s.ui.last_frame.get(), Some((Page::Lighting, headless::now())));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn repeated_errors_retire_the_linux_window_and_request_exit() {
        let s = scene(Case::Normal);
        for _ in 1..MOST_FAILURES {
            s.ui.act(|_| panic!("simulated page failure"));
            assert!(!s.ui.failed.get());
        }
        s.ui.act(|_| panic!("simulated page failure"));
        assert!(s.ui.failed.get());
        assert!(!s.window.is_visible());
        assert!(s.ui.with(|app| app.open.is_none()));
    }
}
