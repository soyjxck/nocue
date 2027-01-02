// SPDX-License-Identifier: GPL-3.0-or-later
//! What the running app consists of. All of it lives on the window's thread, and nothing in it ever waits.

use std::{cell::RefCell, collections::VecDeque, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use nocue_core::{
    ipc::{Request, Response, ServiceEvent},
    screen::WallClock,
};
use nocue_window::{MainWindow, Page, ScreenData, StageData, System};

use crate::{
    desktop::{Contrast, Looks},
    keys,
    logic::{
        advice::{self, Fix, Notifications},
        alarms::{Alarms, Order},
        session::{Pace, Session, Whose},
    },
    mail::Mail,
    pages::{
        colors::to_color,
        cooling::{Calibration, CoolingPage, Plan},
        devices::DevicesPage,
        home::HomePage,
        lighting::LightingPage,
        readings::ReadingsPage,
        scenes::ScenesPage,
        screen::ScreenPage,
        settings::SettingsPage,
        whose::WhoseBar,
    },
    parts::{AppParts, Desk},
    preview::{Preview, Stills},
    shell::{Body, Shell},
};

/// Where the time comes from. Tests and pictures have one that moves only when told to.
#[derive(Clone, Copy)]
pub struct Clock {
    /// Since the program started. Never jumps.
    pub now: fn() -> Duration,
    pub wall: fn() -> WallClock,
}

/// What stays for as long as the tray icon does.
pub struct Core {
    pub firmware: crate::firmware::Firmware,
    pub thermal: crate::thermal_actions::Thermal,
    pub updates: crate::updates::Updates,
    pub integrations: crate::integrations::Integrations,
    pub calibration: Calibration,
    pub backups: crate::pages::settings::backup::Transfers,
    pub keys: keys::Assignments,
    pub parts: AppParts,
    pub desk: Arc<dyn Desk>,
    pub session: Session,
    pub mail: Mail,
    pub clock: Clock,
    pub looks: Looks,
    pub appearance: crate::appearance::Appearance,
    alarms: Alarms,
    /// Keep notification calls in order unless the desktop has stopped answering.
    orders: VecDeque<Order>,
    telling: Option<(Arc<Order>, Duration)>,
    workers: usize,
    /// The next window can explain what happened to a command from the tray.
    pending_problem: Option<String>,
}

impl Core {
    pub fn now(&self) -> Duration {
        (self.clock.now)()
    }

    /// Goes out the way a real warning does, only that nobody weighs whether it is worth a word.
    pub fn test_warning(&mut self) {
        self.orders.push_back(Order::Show(advice::test()));
    }

    #[cfg(windows)]
    pub fn has_pending_problem(&self) -> bool {
        self.pending_problem.is_some()
    }

    pub fn thermal_notice(&mut self, message: Option<(&str, String)>) {
        // Don't start a queued countdown notification after the action has already ended.
        self.orders.retain(|order| match order {
            Order::Show(m) | Order::Replace(m) => m.code != "thermal",
            Order::Remove(tag) => tag != "thermal",
        });
        self.orders.push_back(match message {
            Some((title, text)) => Order::Show(advice::Message {
                mood: advice::Mood::Critical,
                code: "thermal".into(),
                title: title.into(),
                text,
                ..Default::default()
            }),
            None => Order::Remove("thermal".into()),
        });
    }

    #[cfg(windows)]
    pub fn announce_update(&mut self, version: &str, automatic: bool) {
        let text = if automatic {
            "Open Settings to install now. When the download is ready, choosing Quit will also open Setup."
        } else {
            "Open Settings to download and install it."
        };
        self.orders.push_back(Order::Show(advice::Message {
            mood: advice::Mood::Notice,
            code: "update".into(),
            title: format!("noCUE {version} is available"),
            text: text.into(),
            ..Default::default()
        }));
    }
}

/// The window and everything that goes with it when it is closed.
pub struct Open {
    pub window: MainWindow,
    pub shell: Shell,
    pub preview: Preview,
    /// The pump screen as a detail of a picture.
    pub stills: Stills,
    pub home: HomePage,
    pub cooling: CoolingPage,
    pub lighting: LightingPage,
    pub screen: ScreenPage,
    pub devices: DevicesPage,
    pub readings: ReadingsPage,
    pub settings: SettingsPage,
    pub scenes: ScenesPage,
    pub whose: WhoseBar,
}

/// What a page works with besides itself.
pub struct Cx<'a> {
    pub core: &'a mut Core,
    pub shell: &'a mut Shell,
    pub preview: &'a mut Preview,
}

/// How long the service flashes a light.
const FLASHING: Duration = Duration::from_secs(3);

impl Cx<'_> {
    pub fn now(&self) -> Duration {
        self.core.now()
    }

    /// Has a light flash, "deviceId/zoneId", so that the user can see which one it is. One after the other.
    pub fn flash(&mut self, zone: String) {
        if self.shell.flashing.is_some() || !self.core.session.can_change() {
            return;
        }
        self.shell.flashing = Some((zone.clone(), self.now() + FLASHING));
        let service = self.core.parts.service.clone();
        self.core.mail.run(
            move || service.call(Request::Identify { zone }, None),
            |app, answer| {
                if let (Err(reason), Some(open)) = (answer, &mut app.open) {
                    open.shell.flashing = None;
                    open.shell.complain(format!("That part couldn't be made to flash. {reason}"));
                }
            },
        );
    }
}

pub struct App {
    pub core: Core,
    pub open: Option<Open>,
    /// Whether the window is in front of all others with somebody there to see it.
    pub is_watched: bool,
    /// Explicit Quit can come from the tray even when no window exists.
    quit_by: Option<Duration>,
    quit_after_backup: bool,
}

const NOTIFICATION_TIMEOUT: Duration = Duration::from_secs(15);
/// A stuck OS call cannot be killed safely. Bound the number of abandoned threads.
const MAX_NOTIFICATION_WORKERS: usize = 3;

/// Setup and Windows sign-out allow only a short time to finish saving.
pub(crate) const LAST_WORDS: Duration = Duration::from_millis(1200);

/// Lets a step reach one page, if the window is still open.
macro_rules! page {
    ($name:ident, $type:ty) => {
        pub fn $name(&mut self, step: impl FnOnce(&mut $type, &mut Cx<'_>)) {
            if let Some(open) = &mut self.open {
                step(&mut open.$name, &mut Cx { core: &mut self.core, shell: &mut open.shell, preview: &mut open.preview });
            }
        }
    };
}

impl App {
    pub fn new(parts: AppParts, desk: Arc<dyn Desk>, mail: Mail, clock: Clock, looks: Looks) -> Self {
        let now = (clock.now)();
        let (session, alarms) = (Session::new(now), Alarms::new(now));
        Self {
            core: Core {
                firmware: Default::default(),
                thermal: Default::default(),
                updates: Default::default(),
                integrations: Default::default(),
                calibration: Calibration::default(),
                backups: Default::default(),
                parts,
                desk,
                session,
                mail,
                clock,
                looks,
                appearance: Default::default(),
                alarms,
                keys: keys::Assignments::default(),
                orders: VecDeque::new(),
                telling: None,
                workers: 0,
                pending_problem: None,
            },
            open: None,
            is_watched: false,
            quit_by: None,
            quit_after_backup: false,
        }
    }

    page!(home, HomePage);
    page!(cooling, CoolingPage);
    page!(lighting, LightingPage);
    page!(screen, ScreenPage);
    page!(devices, DevicesPage);
    page!(settings, SettingsPage);
    page!(scenes, ScenesPage);

    #[cfg(any(test, feature = "demo"))]
    pub fn on_event(&mut self, event: ServiceEvent) {
        self.on_event_at(event, self.core.now());
    }

    pub fn on_event_at(&mut self, event: ServiceEvent, received: Duration) {
        self.core.firmware.hear(&event);
        let now = self.core.now();
        // A picker or a busy window can delay delivery. The reading ages from when it
        // reached the pipe, including the time it spent waiting for the UI thread.
        self.core.integrations.update(&event, now.saturating_sub(received));
        self.core.calibration.hear(&event, received);
        if let Some(open) = &mut self.open {
            open.devices.pairing.hear(&event, received, now);
            if matches!(event, ServiceEvent::Disconnected | ServiceEvent::VersionMismatch) {
                open.devices.disconnected();
            }
        }
        let is_new_connection = matches!(event, ServiceEvent::Connected);
        self.core.session.on_event(event, received);
        if is_new_connection {
            // The library may have changed while nobody was listening.
            self.screen(|page, _| page.forget_library());
        }
    }

    /// `plan` is where the window looks for the places of the labels in the plot.
    pub fn opened(&mut self, window: MainWindow, plan: Rc<RefCell<Plan>>) {
        // A new window has not yet reported its visibility or foreground state.
        self.is_watched = false;
        // Home always controls the running profile, even after closing a scene editor.
        self.core.session.set_whose(Whose::Now);
        let mut shell = Shell::default();
        if let Some(problem) = self.core.pending_problem.take() {
            shell.complain(problem);
        }
        self.open = Some(Open {
            window,
            shell,
            preview: Preview::default(),
            stills: Stills::default(),
            home: HomePage::default(),
            cooling: CoolingPage::new(plan),
            lighting: LightingPage::default(),
            screen: ScreenPage::default(),
            devices: DevicesPage::default(),
            readings: ReadingsPage::default(),
            settings: SettingsPage::default(),
            scenes: ScenesPage::default(),
            whose: WhoseBar::default(),
        });
    }

    pub fn go_to(&mut self, page: Page) {
        self.devices(DevicesPage::let_go);
        let Some(open) = &mut self.open else { return };
        if open.shell.page != page {
            open.devices.pairing.leave_watch();
            open.shell.page = page;
            // A scene that is being changed stays the one in question for as long as somebody goes from one of these pages to the next.
            if !matches!(page, Page::Lighting | Page::Screen | Page::Cooling) {
                self.core.session.set_whose(Whose::Now);
            }
            // The other pages keep what was chosen on them, but nothing that takes a lot of memory.
            open.preview.rest();
            open.stills.rest();
            open.home.rest();
            open.lighting.rest();
            open.devices.scenery.rest();
            open.window.global::<ScreenData>().set_preview(Default::default());
            // Both pages with a stage share what is on it.
            let stage = open.window.global::<StageData>();
            stage.set_pictures(Default::default());
            stage.set_parts(Default::default());
            stage.set_groups(Default::default());
        }
    }

    /// The stage of the page on show has another size now.
    pub fn resize_stage(&mut self, width: f32, height: f32) {
        let Some(open) = &mut self.open else { return };
        match open.shell.page {
            Page::Home => open.home.scenery.resize(width, height),
            Page::Lighting => open.lighting.scenery.resize(width, height),
            Page::Devices => open.devices.scenery.resize(width, height),
            _ => {}
        }
    }

    /// The page of one device.
    pub fn open_device(&mut self, device: &str) {
        self.go_to(Page::Devices);
        self.devices(|page, cx| page.open(cx, device));
    }

    /// The button on a message.
    pub fn fix(&mut self, fix: Fix) {
        match fix {
            Fix::None => {}
            Fix::Allow(device) => self.permit(&device, true),
            Fix::Forbid(device) => self.permit(&device, false),
            Fix::OpenDevice(device) => self.open_device(&device),
            Fix::OpenCooling => self.go_to(Page::Cooling),
            Fix::OpenScreen => self.go_to(Page::Screen),
            Fix::SaveAgain => {
                let now = self.core.now();
                self.core.session.save_again(now);
                if let Some(open) = &mut self.open {
                    open.shell.tell("Settings saved.", now);
                }
            }
        }
    }

    /// From the page of a device to where the rest of it is set.
    pub fn open_from_device(&mut self, page: Page) {
        let Some(device) = self.open.as_ref().and_then(|open| open.devices.opened()).map(ToString::to_string) else { return };
        self.go_to(page);
        match page {
            Page::Cooling => self.cooling(|page, cx| page.choose_controller(cx.core, &device)),
            Page::Lighting => self.lighting(|page, _| page.choose_device(&device)),
            Page::Screen => self.screen(|page, _| page.choose_screen(&device)),
            _ => {}
        }
    }

    /// The answer to whether noCUE may control a cooler. It can be changed again on the page of the device.
    pub fn permit(&mut self, device: &str, may_control: bool) {
        let now = self.core.now();
        self.core.session.change_device(device, Pace::Click, now, |config| config.control = Some(may_control));
        if let Some(open) = self.open.as_mut().filter(|_| !may_control) {
            open.shell.tell("noCUE leaves it alone. You can change that under Devices.", now);
        }
    }

    /// A file is held over the window, or no longer.
    pub fn hold_file(&mut self, is_held: bool) {
        let is_welcome = is_held && self.core.session.can_change();
        self.screen(|page, cx| page.is_drop_target = is_welcome && cx.shell.page == Page::Screen);
    }

    pub fn drop_files(&mut self, files: Vec<PathBuf>) {
        self.screen(|page, cx| {
            page.is_drop_target = false;
            if cx.shell.page == Page::Screen {
                page.add_files(cx, files);
            }
        });
    }

    /// Asks the service for something that isn't a setting.
    pub fn call(&mut self, request: Request, then: impl FnOnce(&mut Self, Result<Response, String>) + Send + 'static) {
        let service = self.core.parts.service.clone();
        self.core.mail.run(move || service.call(request, None).map(|(response, _)| response), then);
    }

    pub fn complain(&mut self, text: impl Into<String>) {
        if let Some(open) = &mut self.open {
            open.shell.complain(text);
        } else {
            self.core.pending_problem = Some(text.into());
        }
    }

    pub fn accept_question(&mut self) {
        let Some(open) = &mut self.open else { return };
        if open.shell.can_accept(self.core.session.can_change())
            && let Some(question) = open.shell.answered()
        {
            (question.then)(self, question.body);
        }
    }

    pub fn refuse_question(&mut self) {
        if let Some(question) = self.open.as_mut().and_then(|open| open.shell.answered()) {
            match question.body {
                Body::Import(_) => self.settings(|page, _| page.import_is_over()),
                Body::Countdown => crate::thermal_actions::cancel(self),
                _ => {}
            }
        }
    }

    pub fn undo(&mut self) {
        let Some(open) = &self.open else { return };
        let now = self.core.now();
        match open.shell.page {
            Page::Cooling => self.core.session.undo_cooling(now),
            Page::Lighting => self.core.session.undo_lighting(now),
            Page::Screen => self.core.session.undo_screen(now),
            Page::Devices if open.devices.grouping => self.core.session.undo_groups(now),
            Page::Devices
                if open.devices.pairing.open || open.devices.opened().is_some_and(|id| !self.core.session.can_undo_device(id)) => {}
            Page::Devices => self.core.session.undo_devices(now),
            Page::Scenes => self.core.session.undo_scenes(now),
            Page::Home | Page::Sensors | Page::Settings => {}
        }
    }

    /// Sends what is due. The answers come back by mail.
    pub fn send(&mut self) {
        if self.quit_after_backup && !self.core.backups.busy() {
            self.request_quit();
        }
        crate::updates::Updates::poll(&mut self.core);
        self.devices(DevicesPage::send_held);
        self.devices(|page, cx| page.pairing.poll(cx.core));
        let now = self.core.now();
        for (ticket, request) in self.core.session.poll(now) {
            let service = self.core.parts.service.clone();
            self.core.mail.run(
                move || service.call(request, None).map(|(response, _)| response),
                move |app, answer| {
                    let now = app.core.now();
                    app.core.session.on_answer(ticket, answer, now);
                },
            );
        }
        let refusals = self.core.session.take_refusals();
        if let Some(refusal) = refusals.into_iter().next_back() {
            if self.open.is_none() {
                self.notify_from_tray("noCUE couldn't apply the change", "Open noCUE for details.");
            }
            self.complain(refusal);
        }
        self.screen(ScreenPage::keep_library);
        self.settings(SettingsPage::follow_import);
        self.cleanup_scene_keys();
        crate::thermal_actions::poll(self);
    }

    fn notify_from_tray(&mut self, title: &str, text: &str) {
        self.core.orders.push_back(Order::Show(advice::Message {
            mood: advice::Mood::Warning,
            code: "tray".into(),
            title: title.into(),
            text: text.into(),
            ..Default::default()
        }));
    }

    /// Both Quit commands flush the same pending edits as Windows sign-out. Keep the
    /// event loop running until the service replies or the deadline expires.
    pub fn request_quit(&mut self) {
        if self.core.backups.busy() {
            if self.open.is_none() && self.core.backups.writing() {
                if !self.quit_after_backup {
                    self.notify_from_tray("Backup in progress", "noCUE will quit when the backup finishes.");
                    self.quit_after_backup = true;
                }
            } else {
                let text = if self.core.backups.writing() {
                    "Wait for the backup to finish before quitting."
                } else {
                    "Finish choosing the backup file before quitting."
                };
                if self.open.is_none() {
                    self.notify_from_tray("Backup in progress", text);
                }
                self.complain(text);
            }
        } else if self.quit_by.is_none() {
            self.quit_after_backup = false;
            self.quit_by = Some(self.core.now().saturating_add(LAST_WORDS));
            self.core.updates.explicit_quit();
            self.finish();
        }
    }

    pub fn backup_failed(&mut self, message: String) {
        self.quit_after_backup = false;
        if self.open.is_none() {
            self.notify_from_tray("Check your backup", "Open noCUE for details.");
        }
        self.complain(message);
    }

    pub fn ready_to_quit(&self) -> bool {
        !self.core.backups.busy() && self.quit_by.is_some_and(|end| self.core.now() >= end || !self.is_saving())
    }

    pub fn quitting(&self) -> bool {
        self.quit_by.is_some()
    }

    /// The program is about to end, so nothing is held back any longer.
    pub fn finish(&mut self) {
        crate::thermal_actions::cancel(self);
        self.devices(DevicesPage::let_go);
        self.core.session.expire_scene_undo();
        self.core.session.hurry();
    }

    /// Whether a local or service change is still being saved.
    pub fn is_saving(&self) -> bool {
        self.core.appearance.saving()
            || self.core.backups.writing()
            || self.core.keys.is_saving()
            || !self.core.session.is_settled()
            || self.open.as_ref().is_some_and(|open| open.screen.is_adding())
    }

    /// Only a Show order counts as having told someone. Failed alarms keep their one-minute cooldown.
    fn notification_result(&mut self, order: &Order, result: Notifications) {
        let Order::Show(message) = order else { return };
        if message.code == advice::TEST {
            self.settings(|page, _| page.test_is_out(result));
        } else if result == Notifications::Refused {
            self.core.alarms.refused(&message.tag());
        }
    }

    /// Has Windows say what the user must know while nobody is looking at the window.
    pub fn speak_up(&mut self) {
        let now = self.core.now();
        if let Some((order, _)) = self.core.telling.take_if(|(_, end)| now >= *end) {
            #[cfg(windows)]
            crate::troubles::note("Windows did not answer a notification within 15 seconds.".into());
            self.notification_result(&order, Notifications::Refused);
        }
        // A modal question replaces the page, including its alarm banner.
        let is_watched = self.is_watched
            && self
                .open
                .as_mut()
                .is_some_and(|open| open.window.is_visible() && !open.window.is_minimized() && open.shell.question().is_none());
        let core = &mut self.core;
        core.orders.extend(core.alarms.look(now, core.session.link(), core.session.report(), core.session.names(), is_watched));
        if core.telling.is_some() {
            return;
        }
        if core.workers >= MAX_NOTIFICATION_WORKERS {
            // Never build up a backlog of obsolete messages if every worker is stuck.
            for order in std::mem::take(&mut core.orders) {
                self.notification_result(&order, Notifications::Refused);
            }
            return;
        }
        let Some(order) = core.orders.pop_front().map(Arc::new) else { return };
        let (work, desk) = (order.clone(), core.desk.clone());
        core.workers += 1;
        core.telling = Some((order.clone(), now.saturating_add(NOTIFICATION_TIMEOUT)));
        core.mail.run(
            move || {
                let is_taken = desk.notify(&work);
                if matches!(&*work, Order::Show(message) if message.code == advice::TEST) {
                    // It also refuses when it is turned off, and that says more.
                    return Ok(match desk.notifications() {
                        Notifications::On if !is_taken => Notifications::Refused,
                        state => state,
                    });
                }
                Ok(if is_taken { Notifications::On } else { Notifications::Refused })
            },
            move |app, result| {
                app.core.workers = app.core.workers.saturating_sub(1);
                // An overdue answer must never acknowledge a newer alert or release its worker.
                if app.core.telling.take_if(|(current, _)| Arc::ptr_eq(current, &order)).is_some() {
                    app.notification_result(&order, result.unwrap_or(Notifications::Refused));
                }
            },
        );
    }

    /// Goes where a clicked notification leads.
    pub fn follow(&mut self, target: &str) {
        if target == advice::TEST {
            self.go_to(Page::Settings);
            self.settings(|page, _| page.test_came_back());
        } else {
            // A click on the name of the app comes without any.
            self.go_to(page_named(target).unwrap_or(Page::Home));
        }
    }

    /// When something has to happen by itself, if nothing else happens before.
    pub fn next_wake(&mut self) -> Option<Duration> {
        let now = self.core.now();
        let shell = self.open.as_mut().and_then(|open| open.shell.next_wake(now));
        let held = self.open.as_ref().and_then(|open| open.devices.next_wake());
        let watch = self.open.as_ref().and_then(|open| open.devices.pairing.next_wake(now));
        [
            self.core.session.next_wake(),
            self.core.alarms.next_wake(),
            self.core.telling.as_ref().map(|(_, end)| *end),
            shell,
            held,
            watch,
            self.core.updates.due,
            self.core.thermal.wake(),
            self.quit_by,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Update the visible page before GPUI draws its next frame.
    pub fn show(&mut self) {
        let Some(open) = &mut self.open else { return };
        let Open { window, shell, preview, stills, home, cooling, lighting, screen, devices, readings, settings, scenes, whose } = open;
        window.global::<nocue_window::SettingsData>().set_has_update(self.core.updates.available());
        let cx = &mut Cx { core: &mut self.core, shell, preview };
        match cx.shell.page {
            Page::Home => home.show(cx.core, stills, window),
            Page::Scenes => scenes.show(cx.core, window),
            Page::Cooling => cooling.show(cx.core, stills, window),
            Page::Lighting => lighting.show(cx, window),
            Page::Screen => screen.show(cx, window),
            Page::Devices => devices.show(cx, stills, window),
            Page::Sensors => readings.show(&cx.core.session, window),
            Page::Settings => settings.show(cx.core, window),
        }
        whose.show(&cx.core.session, cx.shell.page, window);
        cx.shell.show(cx.core, window);
    }

    /// Draws what moves by itself, and says how soon it wants to again. Only for a window that can be seen.
    pub fn draw(&mut self) -> Option<Duration> {
        let open = self.open.as_mut()?;
        let Open { window, shell, preview, home, lighting, screen, .. } = open;
        let cx = &mut Cx { core: &mut self.core, shell, preview };
        match cx.shell.page {
            Page::Lighting => lighting.draw(cx, window),
            Page::Screen => screen.draw(cx, window),
            Page::Home => home.radiator.flash(cx.core, window),
            Page::Scenes | Page::Cooling | Page::Devices | Page::Sensors | Page::Settings => None,
        }
    }

    pub fn show_looks(&self) {
        if let Some(open) = &self.open {
            dress(&open.window, &self.core.looks, &self.core.appearance);
            crate::runtime::paint_title_bar(&open.window);
        }
    }
}

/// The pages by the names that other programs know them by.
pub fn page_named(name: &str) -> Option<Page> {
    Some(match name {
        "home" => Page::Home,
        "scenes" => Page::Scenes,
        "cooling" => Page::Cooling,
        "lighting" => Page::Lighting,
        "screen" => Page::Screen,
        "devices" => Page::Devices,
        "sensors" => Page::Sensors,
        "settings" => Page::Settings,
        _ => return None,
    })
}

fn dress(window: &MainWindow, looks: &Looks, appearance: &crate::appearance::Appearance) {
    let system = window.global::<System>();
    system.set_glass(appearance.glass() && looks.contrast.is_none());
    system.set_dark(if looks.contrast.is_some() { looks.dark } else { appearance.dark(looks.dark) });
    system.set_contrast(looks.contrast.is_some());
    if let Some(Contrast { window, window_text, button, button_text, highlight, highlight_text, gray_text }) = looks.contrast {
        system.set_window(to_color(window));
        system.set_window_text(to_color(window_text));
        system.set_button(to_color(button));
        system.set_button_text(to_color(button_text));
        system.set_highlight(to_color(highlight));
        system.set_highlight_text(to_color(highlight_text));
        system.set_gray_text(to_color(gray_text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        demo::{data, service::Case},
        tests::scene,
    };
    use nocue_window::HomeData;

    #[test]
    fn a_reopened_home_follows_the_active_scene_after_editing_usual_settings() {
        let s = scene(Case::Normal);
        s.service.set_config(|config| config.scenes = data::scenes());
        s.catch_up();
        s.act(|app| app.core.session.choose_scene(Some("game")));
        s.pass(1);
        s.act(|app| {
            app.go_to(Page::Cooling);
            app.core.session.set_whose(Whose::Usual);
        });
        s.ui.close_window();
        let window = s.ui.make_window().expect("reopen from tray");
        let home = window.global::<HomeData>();
        assert_eq!(home.get_profile_of(), "Game");
        home.invoke_choose_profile("max".into());
        s.pass(1);
        let config = s.service.config();
        assert_eq!(config.cooling.active_profile_id, "balanced");
        let game = config.scenes.iter().find(|s| s.id == "game").unwrap();
        assert_eq!(game.profile_id.as_deref(), Some("max"));
    }

    #[test]
    fn a_reopened_home_controls_the_running_profile_after_editing_an_inactive_scene() {
        let s = scene(Case::Normal);
        s.service.set_config(|config| config.scenes = data::scenes());
        s.act(|app| {
            app.go_to(Page::Lighting);
            app.core.session.set_whose(Whose::Scene("night".into()));
        });
        s.ui.close_window();
        let window = s.ui.make_window().expect("reopen from tray");
        let home = window.global::<HomeData>();
        assert_eq!(home.get_profile_of(), "");
        home.invoke_choose_profile("max".into());
        s.pass(1);
        let config = s.service.config();
        assert_eq!(config.cooling.active_profile_id, "max");
        let night = config.scenes.iter().find(|s| s.id == "night").unwrap();
        assert_eq!(night.profile_id.as_deref(), Some("quiet"));
    }
}
