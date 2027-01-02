// SPDX-License-Identifier: GPL-3.0-or-later
//! Notifications the way Windows shows them. Its code for that is only loaded once there is something to say.

use std::{
    collections::BTreeSet,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
    core::{GUID, HSTRING, Result},
};

use crate::{
    desktop,
    logic::{
        advice::{Fix, Message, Mood, Notifications, TEST},
        alarms::Order,
    },
    troubles,
};

/// The app's entry in the start menu has this id. The installer puts it there, and without it Windows shows nothing.
pub const APP_ID: &str = "noCUE.App";

/// What Windows calls when a notification is clicked. The entry in the start menu names it as well (AppUserModelToastActivatorCLSID).
/// Without that, notifications are gone for good as soon as they have left the screen, and clicks go nowhere.
const ACTIVATOR: GUID = GUID::from_u128(0x09d7778d_4f9c_4c80_9c5e_f13e59ec9c25);

const GROUP: &str = "alerts";

/// The first build in which an app may ask to be heard while "Do not disturb" is on, as it is during a game. The user decides.
const HAS_URGENT: u32 = 22_546;

/// Called on a thread of Windows' own, with what the click leads to.
type OnClick = fn(&str);

pub struct Toasts {
    app: HSTRING,
    activator: GUID,
    on_click: OnClick,
    listening: AtomicBool,
    /// The tags of the alarms that may still be there.
    shown: Mutex<BTreeSet<String>>,
}

impl Toasts {
    pub fn new(on_click: OnClick) -> Self {
        Self::of(APP_ID, ACTIVATOR, on_click)
    }

    fn of(app: &str, activator: GUID, on_click: OnClick) -> Self {
        Self { app: app.into(), activator, on_click, listening: AtomicBool::new(false), shown: Mutex::default() }
    }

    fn shown(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// False when Windows refuses. That is also noted for a bug report.
    pub fn carry_out(&self, order: &Order) -> bool {
        let result = match order {
            Order::Show(message) => {
                self.listen();
                self.shown().insert(message.tag());
                self.hand_over(message, false)
            }
            // What the user has put away stays away.
            Order::Replace(message) if self.shown().remove(&message.tag()) => {
                self.is_there(&message.tag()).and_then(|is_there| if is_there { self.hand_over(message, true) } else { Ok(()) })
            }
            Order::Remove(tag) if self.shown().remove(tag) => remove(&self.app, tag),
            Order::Replace(_) | Order::Remove(_) => Ok(()),
        };
        result.inspect_err(|problem| note("Notification", problem)).is_ok()
    }

    /// Not before there is something to click.
    fn listen(&self) {
        // Never make a replacement worker wait on a stuck COM registration.
        if !self.listening.swap(true, Ordering::Relaxed)
            && let Err(problem) = desktop::listen_for_clicks(&self.activator, self.on_click)
        {
            self.listening.store(false, Ordering::Relaxed);
            note("Clicks on notifications", &problem);
        }
    }

    fn hand_over(&self, message: &Message, is_quiet: bool) -> Result<()> {
        let toast = prepare(message, is_quiet)?;
        ToastNotificationManager::CreateToastNotifierWithId(&self.app)?.Show(&toast)
    }

    fn is_there(&self, tag: &str) -> Result<bool> {
        let all = ToastNotificationManager::History()?.GetHistoryWithId(&self.app)?;
        Ok(all.into_iter().any(|toast| toast.Tag().is_ok_and(|own| own == tag)))
    }

    /// What becomes of them. Windows itself takes them without a word either way.
    pub fn state(&self) -> Notifications {
        if desktop::is_in_start_menu(&self.app) { self.setting() } else { Notifications::NotInStartMenu }
    }

    fn setting(&self) -> Notifications {
        match ToastNotificationManager::CreateToastNotifierWithId(&self.app).and_then(|notifier| notifier.Setting()) {
            Ok(NotificationSetting::DisabledForApplication) => Notifications::OffForApp,
            Ok(NotificationSetting::DisabledForUser) => Notifications::OffInWindows,
            Ok(NotificationSetting::DisabledByGroupPolicy) => Notifications::OffByAdministrator,
            // Windows gives an error here until the app has shown its first one.
            _ => Notifications::On,
        }
    }
}

/// Takes back every alarm when the app ends. Nobody could do that once it is over, and a click would lead nowhere.
impl Drop for Toasts {
    fn drop(&mut self) {
        let shown = std::mem::take(&mut *self.shown());
        if shown.is_empty() {
            return;
        }
        let app = self.app.clone();
        let (done, is_done) = mpsc::channel();
        // If Windows takes too long, the app ends without it. While it hangs, it couldn't be started again.
        let started = thread::Builder::new().spawn(move || {
            for tag in shown {
                let _ = remove(&app, &tag);
            }
            let _ = done.send(());
        });
        if started.is_ok() {
            let _ = is_done.recv_timeout(Duration::from_secs(2));
        }
    }
}

fn prepare(message: &Message, is_quiet: bool) -> Result<ToastNotification> {
    let content = XmlDocument::new()?;
    content.LoadXml(&HSTRING::from(to_xml(message, is_quiet, desktop::windows_build() >= HAS_URGENT)))?;
    let toast = ToastNotification::CreateToastNotification(&content)?;
    toast.SetSuppressPopup(is_quiet)?;
    // The words matter most. If one of these is refused, they are shown all the same.
    let _ = toast.SetTag(&HSTRING::from(message.tag()));
    let _ = toast.SetGroup(&HSTRING::from(GROUP));
    // After a restart of the PC nobody knows whether it is still true.
    let _ = toast.SetExpiresOnReboot(!is_quiet);
    Ok(toast)
}

fn remove(app: &HSTRING, tag: &str) -> Result<()> {
    ToastNotificationManager::History()?.RemoveGroupedTagWithId(&HSTRING::from(tag), &HSTRING::from(GROUP), app)
}

fn note(what: &str, problem: &windows::core::Error) {
    troubles::note(format!("{what}: {} ({:#010X})", problem.message().trim(), problem.code().0));
}

/// Comes back with the click: the page where the user can do something about it.
fn target(message: &Message) -> &'static str {
    match message.fix {
        _ if message.code == TEST => TEST,
        _ if matches!(message.code.as_str(), "update" | "thermal") => "settings",
        Fix::OpenCooling => "cooling",
        Fix::OpenScreen => "screen",
        Fix::None | Fix::SaveAgain | Fix::Allow(_) | Fix::Forbid(_) => "home",
        Fix::OpenDevice(_) => "devices",
    }
}

fn to_xml(message: &Message, is_quiet: bool, has_urgent: bool) -> String {
    let manner = match message.mood {
        _ if is_quiet => "",
        // Stays on the screen for 25 seconds instead of 5.
        Mood::Critical if has_urgent => r#" duration="long" scenario="urgent""#,
        Mood::Critical => r#" duration="long""#,
        _ => "",
    };
    format!(
        r#"<toast launch="{}"{manner}><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        target(message),
        escape(&message.title),
        escape(&message.text),
    )
}

/// A single character that XML can't hold would make Windows refuse the whole notification.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\u{FFFE}' | '\u{FFFF}' => escaped.push(' '),
            c if c.is_control() => escaped.push(' '),
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use std::{process::Command, sync::Mutex};

    use windows::Foundation::TypedEventHandler;

    use super::*;

    fn message(mood: Mood, title: &str, text: &str, fix: Fix) -> Message {
        Message { mood, title: title.into(), text: text.into(), fix, code: "test".into(), ..Default::default() }
    }

    /// What Windows makes of it.
    fn read(xml: &str) -> (Vec<String>, String) {
        let content = XmlDocument::new().expect("Windows has a parser");
        content.LoadXml(&HSTRING::from(xml)).unwrap_or_else(|e| panic!("{e}: {xml}"));
        let texts = content.GetElementsByTagName(&HSTRING::from("text")).expect("a list");
        let texts = texts.into_iter().map(|text| text.InnerText().expect("a text").to_string_lossy()).collect();
        let toast = content.DocumentElement().expect("a toast");
        let read = |name: &str| toast.GetAttribute(&HSTRING::from(name)).expect("a text").to_string_lossy();
        (texts, format!("{} {} {}", read("launch"), read("duration"), read("scenario")).trim_end().to_string())
    }

    #[test]
    fn windows_reads_exactly_what_was_said() {
        let nasty = r#"<b>"32 °C" & 'more'</b> ]]> <!-- 日本 🌡 &amp; %s {0} \n"#;
        let (texts, manner) = read(&to_xml(&message(Mood::Critical, nasty, "Two\nlines", Fix::None), false, true));
        assert_eq!(texts, [nasty, "Two lines"]);
        assert_eq!(manner, "home long urgent");
        // Nothing in the text can stop it from being shown.
        let odd: String =
            (0..0x20u32).chain(0x7F..0xA0).chain([0xFFFE, 0xFFFF, 0x2028, 0xE000, 0x10FFFF]).filter_map(char::from_u32).collect();
        assert_eq!(read(&to_xml(&message(Mood::Critical, &odd, &odd, Fix::None), false, true)).0.len(), 2);
    }

    #[test]
    fn only_what_is_critical_makes_a_fuss() {
        let manner = |mood, fix, is_quiet, has_urgent| read(&to_xml(&message(mood, "A", "B", fix), is_quiet, has_urgent)).1;
        assert_eq!(manner(Mood::Critical, Fix::OpenCooling, false, true), "cooling long urgent");
        assert_eq!(manner(Mood::Critical, Fix::OpenCooling, false, false), "cooling long", "Windows 10 doesn't know the other one");
        assert_eq!(manner(Mood::Warning, Fix::None, false, true), "home");
        assert_eq!(manner(Mood::Critical, Fix::None, true, true), "home");
    }

    #[test]
    fn every_click_leads_to_a_page() {
        let device = String::from("hub:1");
        let of_device = [Fix::Allow(device.clone()), Fix::Forbid(device.clone()), Fix::OpenDevice(device)];
        for fix in [Fix::None, Fix::OpenCooling, Fix::OpenScreen, Fix::SaveAgain].into_iter().chain(of_device) {
            assert!(crate::app::page_named(target(&message(Mood::Critical, "A", "B", fix.clone()))).is_some(), "{fix:?}");
        }
    }

    #[test]
    fn thermal_warnings_lead_to_the_action_settings() {
        let mut warning = message(Mood::Critical, "High temperature", "Open noCUE to cancel.", Fix::None);
        warning.code = "thermal".into();
        assert_eq!(target(&warning), "settings");
    }

    #[test]
    fn a_test_looks_like_the_real_thing() {
        assert_eq!(read(&to_xml(&crate::logic::advice::test(), false, true)).1, "test-warning long urgent");
    }

    // The next two make Windows show something, so they only run on request (`--ignored`). Windows has to know the app for that, so they
    // register one for as long as they run.

    struct Registered(String);

    impl Registered {
        const APPS: &str = r"HKCU\Software\Classes\AppUserModelId";
        const SETTINGS: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
        const ACTIVATOR: GUID = GUID::from_u128(0x4d2b1c0e_90f5_4d0c_8f0b_6a1f0a7c5e21);

        fn new(name: &str) -> Self {
            let app = Self(format!("noCUE.Tests.{name}.{}", std::process::id()));
            for (value, data) in [("DisplayName", "noCUE test"), ("CustomActivator", "{4D2B1C0E-90F5-4D0C-8F0B-6A1F0A7C5E21}")] {
                assert!(app.reg(&["add", &format!(r"{}\{}", Self::APPS, app.0), "/v", value, "/d", data, "/f"]));
            }
            // Windows takes a moment to notice.
            thread::sleep(Duration::from_secs(1));
            app
        }

        fn reg(&self, arguments: &[&str]) -> bool {
            Command::new("reg").args(arguments).output().is_ok_and(|output| output.status.success())
        }
    }

    impl Drop for Registered {
        fn drop(&mut self) {
            for place in [Self::APPS, Self::SETTINGS] {
                self.reg(&["delete", &format!(r"{place}\{}", self.0), "/f"]);
            }
        }
    }

    #[test]
    #[ignore = "uses the user's list of notifications, but nothing pops up"]
    fn notifications_are_replaced_and_taken_back() {
        let app = Registered::new("List");
        let toasts = Toasts::of(&app.0, Registered::ACTIVATOR, |_| {});
        let title = || {
            let all = ToastNotificationManager::History().and_then(|h| h.GetHistoryWithId(&toasts.app)).expect("a list");
            let titles = all
                .into_iter()
                .map(|toast| read(&toast.Content().and_then(|c| c.GetXml()).expect("its XML").to_string_lossy()).0[0].clone());
            titles.collect::<Vec<_>>()
        };
        let say = |title: &str| message(Mood::Critical, title, "Please ignore this.", Fix::None);
        let wait = || thread::sleep(Duration::from_millis(400));

        toasts.hand_over(&say("One"), true).expect("Windows takes it");
        wait();
        assert_eq!(title(), ["One"]);
        // As if it had popped up.
        toasts.shown().insert("test".into());
        toasts.carry_out(&Order::Replace(say("Two")));
        wait();
        assert_eq!(title(), ["Two"]);
        toasts.shown().insert("test".into());
        toasts.carry_out(&Order::Remove("test".into()));
        wait();
        assert_eq!(title(), [""; 0]);
        // The user has put it away.
        toasts.shown().insert("test".into());
        toasts.carry_out(&Order::Replace(say("Three")));
        wait();
        assert_eq!(title(), [""; 0]);
        // And at the end nothing is left.
        toasts.hand_over(&say("Four"), true).expect("Windows takes it");
        toasts.shown().insert("test".into());
        wait();
        assert_eq!(title(), ["Four"]);
        let list = toasts.app.clone();
        drop(toasts);
        wait();
        let left = ToastNotificationManager::History().and_then(|h| h.GetHistoryWithId(&list)).expect("a list");
        assert_eq!(left.into_iter().count(), 0);
        assert_eq!(troubles::report(), "");
    }

    #[test]
    #[ignore = "turns off the notifications of an app that is made up for this"]
    fn windows_tells_when_they_are_turned_off() {
        let app = Registered::new("Off");
        // The switch in Windows' settings.
        assert!(app.reg(&["add", &format!(r"{}\{}", Registered::SETTINGS, app.0), "/v", "Enabled", "/t", "REG_DWORD", "/d", "0", "/f"]));
        let toasts = Toasts::of(&app.0, Registered::ACTIVATOR, |_| {});
        let is_taken = toasts.hand_over(&message(Mood::Critical, "noCUE test", "Nobody sees this.", Fix::None), true);
        assert_eq!(toasts.setting(), Notifications::OffForApp, "right after the first one, which was answered with {is_taken:?}");
    }

    #[test]
    #[ignore = "shows a notification and waits half a minute for a click on it"]
    fn a_click_on_a_notification_comes_back() {
        static CLICKED: Mutex<Option<String>> = Mutex::new(None);
        let app = Registered::new("Click");
        let toasts = Toasts::of(&app.0, Registered::ACTIVATOR, |page| *CLICKED.lock().expect("nobody panics here") = Some(page.into()));
        toasts.listen();
        // Not a critical one: with the first of those, Windows asks whether this app may send important notifications.
        let toast = prepare(&message(Mood::Warning, "noCUE test", "Please click this, or ignore it.", Fix::OpenCooling), false);
        let toast = toast.expect("Windows takes the words");
        // If the click doesn't come back, this tells whether there was one.
        let (events, event) = mpsc::channel();
        let say = |what: &'static str| {
            let events = events.clone();
            move || {
                let _ = events.send(what);
                Ok(())
            }
        };
        let (activated, dismissed, failed) = (say("activated"), say("dismissed"), say("failed"));
        toast.Activated(&TypedEventHandler::new(move |_, _| activated())).expect("an event");
        toast.Dismissed(&TypedEventHandler::new(move |_, _| dismissed())).expect("an event");
        toast.Failed(&TypedEventHandler::new(move |_, _| failed())).expect("an event");
        toasts.shown().insert("test".into());
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&toasts.app).expect("Windows shows notifications");
        notifier.Show(&toast).expect("Windows takes it");
        for _ in 0..300 {
            thread::sleep(Duration::from_millis(100));
            if CLICKED.lock().expect("nobody panics here").is_some() {
                break;
            }
        }
        let events: Vec<_> = event.try_iter().collect();
        assert_eq!(CLICKED.lock().expect("nobody panics here").as_deref(), Some("cooling"), "Windows says: {events:?}");
        assert_eq!(troubles::report(), "");
    }
}
