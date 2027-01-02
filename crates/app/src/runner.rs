// SPDX-License-Identifier: GPL-3.0-or-later
//! The GPUI foreground task owns the native window. Even while Windows is dispatching a tray menu or
//! a file picker, callbacks only enqueue window operations. They never borrow GPUI a second time.

mod timer;
pub use timer::Timer;
#[cfg(any(test, feature = "demo"))]
pub use timer::{advance_timers, reset_timers};

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_channel::{Receiver, Sender};
use gpui::{
    AppContext, Application, AsyncApp, DisplayId, GraphicalEnvironment, QuitMode, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, WindowingRequest, px, size,
};
#[cfg(windows)]
use gpui::{Bounds, point};
use nocue_window::{MainWindow, Page, Root};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::{
    desktop::{self, WindowId},
    icons,
    runtime::{self, Ui},
    thermal_actions,
};

pub enum Event {
    Mail,
    Refresh,
    #[cfg(windows)]
    Show,
    Follow(String),
    Heat,
    Hide,
    #[cfg(target_os = "linux")]
    DesktopDark(bool),
    #[cfg(target_os = "linux")]
    Copy(String),
    Quit,
}

static EVENTS: OnceLock<Sender<Event>> = OnceLock::new();
static MAIL_PENDING: AtomicBool = AtomicBool::new(false);
thread_local! {
    static REFRESH_PENDING: Cell<bool> = const { Cell::new(false) };
}

#[cfg(any(test, feature = "demo"))]
pub fn running() -> bool {
    EVENTS.get().is_some()
}

/// May be called from the notification or service threads. The receiver goes away on exit.
pub fn post(event: Event) {
    if let Some(sender) = EVENTS.get() {
        let _ = sender.try_send(event);
    }
}

/// A single wake drains all the mail accumulated while the foreground thread was busy.
pub fn mail_ready() {
    if !MAIL_PENDING.swap(true, Ordering::Relaxed) {
        post(Event::Mail);
    }
}

pub fn refresh() {
    if EVENTS.get().is_some() && !REFRESH_PENDING.replace(true) {
        post(Event::Refresh);
    }
}

pub struct EventLoop {
    application: Application,
    events: Receiver<Event>,
}

impl EventLoop {
    pub fn new() -> Result<Self, String> {
        // Keep the Windows message loop and tray available without a D3D session or a vsync thread.
        #[cfg(windows)]
        let platform = gpui_platform_windows::WindowsPlatform::new(false).map_err(|e| e.to_string()).inspect_err(|problem| {
            startup_error("Could not start the Windows interface.", problem);
        })?;
        #[cfg(windows)]
        let application =
            Application::with_platform(Rc::new(platform)).with_quit_mode(QuitMode::Explicit).with_windowing(WindowingRequest::Headless);
        #[cfg(target_os = "linux")]
        let application = Application::with_platform(gpui_platform_linux::current_platform(false)).with_quit_mode(QuitMode::Explicit);
        let (send, events) = async_channel::unbounded();
        EVENTS.set(send).map_err(|_| "The window loop is already running.".to_owned())?;
        timer::set_executor(Some(application.foreground_executor()));
        Ok(Self { application, events })
    }

    pub fn run(self, ui: Rc<Ui>, tray_only: bool, first_page: Option<Page>) -> Result<(), String> {
        let result = Rc::new(RefCell::new(Ok(())));
        let report = result.clone();
        self.application.run(move |cx| {
            cx.spawn(async move |cx: &mut AsyncApp| {
                let ended = dispatch(cx, ui, self.events, tray_only, first_page).await;
                *report.borrow_mut() = ended;
                let _ = cx.try_update(|cx| cx.quit());
            })
            .detach();
        });
        timer::set_executor(None);
        result.replace(Ok(()))
    }
}

async fn dispatch(cx: &mut AsyncApp, ui: Rc<Ui>, events: Receiver<Event>, tray_only: bool, first_page: Option<Page>) -> Result<(), String> {
    let mut native = Native::default();
    #[cfg(windows)]
    ui.add_tray_icon().inspect_err(|problem| startup_error("Could not add the noCUE tray icon.", problem))?;
    if !tray_only {
        match native.open_window(cx, &ui).await {
            Ok(()) => {
                if let Some(page) = first_page {
                    ui.act(move |app| app.go_to(page));
                }
            }
            // Windows can keep monitoring and try again from the tray. Linux has no tray.
            #[cfg(windows)]
            Err(problem) => window_error(&problem),
            #[cfg(target_os = "linux")]
            Err(problem) => return Err(problem),
        }
    }
    while let Ok(event) = events.recv().await {
        match event {
            Event::Mail => {
                MAIL_PENDING.store(false, Ordering::Relaxed);
                ui.settle();
            }
            Event::Refresh => {
                REFRESH_PENDING.set(false);
                if let Some(handle) = native.open {
                    let _ = handle.update(cx, |_, _, cx| cx.notify());
                }
            }
            #[cfg(windows)]
            Event::Show => {
                // A failed attempt leaves the tray icon available to try again.
                let _ = native.show(cx, &ui).await;
            }
            Event::Follow(target) => {
                if native.show(cx, &ui).await.is_ok() {
                    runtime::follow(target);
                }
            }
            Event::Heat => {
                if ui.warning() {
                    if native.show(cx, &ui).await.is_ok() {
                        ui.act(thermal_actions::present);
                    } else {
                        ui.act(thermal_actions::unavailable);
                    }
                }
            }
            Event::Hide => native.hide(cx).await,
            #[cfg(target_os = "linux")]
            Event::DesktopDark(dark) => ui.act(move |app| {
                app.core.looks.dark = dark;
                app.show_looks();
            }),
            #[cfg(target_os = "linux")]
            Event::Copy(text) => {
                let item = gpui::ClipboardItem::new_string(text);
                let _ = cx.try_read(|cx| cx.write_clipboard(gpui::ClipboardKind::Standard, item));
            }
            Event::Quit => break,
        }
    }
    Ok(())
}

#[cfg(windows)]
fn startup_error(stage: &str, problem: &str) {
    desktop::show_error("noCUE", &error_message(stage, problem));
}

#[cfg(windows)]
fn error_message(stage: &str, problem: &str) -> String {
    // A platform error can include local paths. Only the user needs those details.
    crate::troubles::note(stage.into());
    format!("{stage}\n\n{problem}")
}

fn window_error(problem: &str) {
    #[cfg(target_os = "linux")]
    eprintln!("Could not open the noCUE window. {problem}");
    #[cfg(windows)]
    {
        let message = error_message("Could not open the noCUE window. Try again from the tray icon.", problem);
        // A modal dialog on the window thread would also stop the tray and temperature checks.
        static REPORTING: AtomicBool = AtomicBool::new(false);
        if REPORTING.swap(true, Ordering::Relaxed) {
            return;
        }
        if std::thread::Builder::new()
            .name("noCUE window error".into())
            .spawn(move || {
                desktop::show_error("noCUE", &message);
                REPORTING.store(false, Ordering::Relaxed);
            })
            .is_err()
        {
            REPORTING.store(false, Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
struct Native {
    open: Option<WindowHandle<Root>>,
    last: Option<(WindowBounds, f32, Option<DisplayId>)>,
    reclaim: Timer,
}

impl Native {
    fn options(&self, #[cfg(target_os = "linux")] cx: &gpui::App) -> WindowOptions {
        let previous = self.last.filter(|(bounds, scale, _)| {
            let bounds = bounds.get_bounds();
            let x = (f32::from(bounds.center().x) * scale) as i32;
            let y = (f32::from(bounds.origin.y) * scale) as i32;
            desktop::is_on_a_screen(x, y.saturating_add(16))
        });
        #[cfg(target_os = "linux")]
        let bounds = Some(WindowBounds::centered(None, size(px(1000.), px(700.)), cx));
        #[cfg(windows)]
        let bounds = previous.map(|(bounds, _, _)| bounds).or_else(|| {
            // GPUI sizes the entire frame, including the Windows title bar and borders.
            let (width, height) = (1000., 700.);
            let (x, y) = desktop::centre(width, height)?;
            Some(WindowBounds::Windowed(Bounds::new(point(px(x), px(y)), size(px(width), px(height)))))
        });
        WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("noCUE".into()), ..Default::default() }),
            window_bounds: bounds,
            display_id: previous.and_then(|(_, _, display)| display),
            window_min_size: Some(size(px(704.), px(481.))),
            // By this a Linux desktop knows whose window it is.
            #[cfg(target_os = "linux")]
            app_id: Some("nocue".into()),
            ..Default::default()
        }
    }

    async fn show(&mut self, cx: &mut AsyncApp, ui: &Rc<Ui>) -> Result<(), String> {
        self.open_window(cx, ui).await.inspect_err(|problem| window_error(problem))?;
        if let Some(handle) = self.open {
            handle
                .update(cx, |_, window, _| {
                    if let Ok(handle) = HasWindowHandle::window_handle(window)
                        && let RawWindowHandle::Win32(handle) = handle.as_raw()
                    {
                        WindowId(handle.hwnd.get()).reveal_if_hidden();
                    }
                })
                .map_err(|e| e.to_string())
                .inspect_err(|problem| window_error(problem))?;
        }
        Ok(())
    }

    async fn open_window(&mut self, cx: &mut AsyncApp, ui: &Rc<Ui>) -> Result<(), String> {
        if let Some(handle) = self.open {
            return handle.update(cx, |_, window, _| window.activate_window()).map_err(|e| e.to_string());
        }

        self.reclaim.stop();
        let connect = cx
            .try_read(|cx| {
                cx.graphical_environment()
                    .is_none()
                    .then(|| cx.request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect())))
            })
            .map_err(|e| e.to_string())?;
        if let Some(connect) = connect {
            connect.await.map_err(|e| e.to_string())?;
        }
        let main = ui.make_window()?;
        let weak = Rc::downgrade(ui);
        #[cfg(windows)]
        let options = self.options();
        #[cfg(target_os = "linux")]
        let options = cx.try_read(|cx| self.options(cx)).map_err(|e| e.to_string())?;
        let opening = cx.open_window(options, move |window, cx| {
            if let Ok(handle) = HasWindowHandle::window_handle(window)
                && let RawWindowHandle::Win32(handle) = handle.as_raw()
            {
                main.set_hwnd(handle.hwnd.get());
                icons::apply(WindowId(main.hwnd()));
                runtime::paint_title_bar(&main);
            }
            sync_window(&main, window);
            // GPUI subscribes to portal colour changes on both Wayland and X11.
            #[cfg(target_os = "linux")]
            if desktop::look_override().is_none() {
                window
                    .observe_window_appearance(|window, _| {
                        post(Event::DesktopDark(matches!(
                            window.appearance(),
                            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
                        )));
                    })
                    .detach();
            }
            window.on_window_should_close(cx, move |_, _| {
                if let Some(ui) = weak.upgrade() {
                    #[cfg(target_os = "linux")]
                    ui.request_quit();
                    #[cfg(windows)]
                    ui.close_window();
                    // The deferred removal lets any in-flight update finish before GPUI frees the window.
                    false
                } else {
                    true
                }
            });
            cx.new(|cx| {
                let bounds = main.clone();
                cx.observe_window_bounds(window, move |_, window, _| sync_window(&bounds, window)).detach();
                let active = main.clone();
                cx.observe_window_activation(window, move |_, window, _| sync_window(&active, window)).detach();
                let visible = main.clone();
                cx.observe_window_visibility(window, move |_, _, window, _| sync_window(&visible, window)).detach();
                Root::new(main, window, cx)
            })
        });
        match opening.await {
            Ok(handle) => {
                self.open = Some(handle);
                Ok(())
            }
            Err(error) => {
                ui.act(thermal_actions::unavailable);
                ui.close_window();
                self.release_graphics(cx).await;
                Err(error.to_string())
            }
        }
    }

    async fn hide(&mut self, cx: &mut AsyncApp) {
        let Some(handle) = self.open.take() else { return };
        let _ = handle.update(cx, |_, window, cx| {
            if window.visibility().is_visible() {
                let display = window.display(cx).map(|display| display.id());
                self.last = Some((window.window_bounds(), window.scale_factor(), display));
            }
            window.remove_window();
        });
        self.release_graphics(cx).await;
    }

    async fn release_graphics(&self, cx: &AsyncApp) {
        if let Ok(release) = cx.try_read(|cx| cx.request_windowing(WindowingRequest::Headless)) {
            let _ = release.await;
        }
        self.reclaim.start(Duration::from_millis(500), desktop::give_back_memory);
    }
}

fn sync_window(main: &MainWindow, window: &Window) {
    let visible = window.visibility().is_visible();
    #[cfg(target_os = "linux")]
    if visible && window.is_window_active() && (!main.is_visible() || !main.is_active()) {
        runtime::mark_activity();
    }
    main.set_visible(visible);
    main.set_minimized(!visible);
    main.set_active(window.is_window_active());
    let size = window.viewport_size();
    let size = (f32::from(size.width), f32::from(size.height));
    if visible && (size != main.get_size() || main.scale_factor() != window.scale_factor()) {
        main.set_scale_factor(window.scale_factor());
        main.set_size(size.0, size.1);
    }
    // The controller rechecks idle time and resumes or stops previews outside this callback.
    mail_ready();
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{demo::service::Case, tests::scene};

    #[test]
    fn a_desktop_can_tell_whose_window_it_is() {
        let options = scene(Case::Normal).screen.with(|cx| cx.update(|_, cx| Native::default().options(cx)));
        assert_eq!(options.app_id.as_deref(), Some("nocue"));
        assert_eq!(options.window_bounds.map(|bounds| bounds.get_bounds().size), Some(size(px(1000.), px(700.))));
    }
}

#[cfg(all(test, windows))]
#[test]
fn window_failure_details_stay_out_of_shareable_diagnostics() {
    let stage = "Could not open the noCUE window. Try again from the tray icon.";
    let detail = "private-display-path-for-test";
    let message = error_message(stage, detail);
    assert!(message.contains(stage) && message.contains(detail));
    let diagnostics = crate::troubles::report();
    assert!(diagnostics.contains(stage) && !diagnostics.contains(detail));
}
