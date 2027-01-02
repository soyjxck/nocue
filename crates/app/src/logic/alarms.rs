// SPDX-License-Identifier: GPL-3.0-or-later
//! Decides when Windows has to speak up, because something critical happened and nobody is looking at the window.
//!
//! It compares how things are with what the user was last told. Only a difference that lasts is worth a notification. Reports and the
//! time come in, and orders come out: nothing here looks at a clock or calls Windows.

use std::time::Duration;

use nocue_core::state::{AlertLevel, CoolingStatus, SystemState};

use super::{
    advice::{self, Message, SERVICE},
    names::Names,
    session::Link,
};

/// What Windows is to do. A notification goes by the tag of its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    /// Pops up, and then stays in the list of notifications.
    Show(Message),
    /// Takes the place of the one with the same tag without popping up, unless the user has already put that one away.
    Replace(Message),
    Remove(String),
}

// The service reports once a second. Reports are counted instead of seconds, so that a PC that was asleep makes nothing look old.

/// An alert has to be in this many reports. The service raises some for a second or two while it starts, or while the PC wakes up.
const SURE: u32 = 5;
/// It is over once it was missing from this many in a row. Until then it is the same one, however often it comes and goes.
const OVER: u32 = 60;
/// The same thing never pops up twice within this time, even if the user has seen it end in between.
const A_MINUTE: Duration = Duration::from_secs(60);

/// A service that says nothing is noticed in steps. They are counted as well, and for the same reason.
const STEP: Duration = Duration::from_secs(5);
/// Half a minute, for a service that was there.
const MISSED: u32 = 6;
/// Five minutes, for one that hasn't been there yet. It may still be on its way, because Windows starts many things at once.
const MISSED_AT_FIRST: u32 = 60;

/// What the user believes, as far as noCUE has something to do with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Told {
    /// That there is no such problem.
    Nothing,
    ByWindow,
    ByNotification,
}

struct Alarm {
    message: Message,
    is_there: bool,
    /// How many reports it was in, not always in a row.
    reports: u32,
    /// How many reports in a row have shown that it is gone.
    missing: u32,
    told: Told,
    from: Duration,
    until: Duration,
    popped_up: Option<Duration>,
}

impl Alarm {
    fn new(message: Message, now: Duration) -> Self {
        Self { message, is_there: false, reports: 0, missing: 0, told: Told::Nothing, from: now, until: now, popped_up: None }
    }

    /// Brings what the user knows in line with how things are.
    fn tell(&mut self, now: Duration, is_watched: bool) -> Option<Order> {
        let tag = || self.message.tag();
        let has_notification = self.told == Told::ByNotification;
        if is_watched {
            // The window says it, so the notification has done its job.
            self.told = if self.is_there { Told::ByWindow } else { Told::Nothing };
            let order = has_notification.then(|| Order::Remove(tag()));
            if !self.is_there {
                self.reports = 0;
            }
            return order;
        }
        if self.is_there {
            let is_due = self.popped_up.is_none_or(|at| now.saturating_sub(at) >= A_MINUTE);
            if self.told != Told::Nothing || self.reports < SURE || !is_due {
                return None;
            }
            self.told = Told::ByNotification;
            self.popped_up = Some(now);
            return Some(Order::Show(self.message.clone()));
        }
        if self.missing < OVER {
            return None;
        }
        self.told = Told::Nothing;
        self.reports = 0;
        // A pump that had stopped for a while is worth knowing about later on. A service that had is not.
        has_notification.then(|| match self.message.code.as_str() {
            SERVICE => Order::Remove(tag()),
            _ => Order::Replace(advice::relief(&self.message, self.until.saturating_sub(self.from))),
        })
    }

    fn still_matters(&self, now: Duration) -> bool {
        self.is_there || self.missing < OVER || self.popped_up.is_some_and(|at| now.saturating_sub(at) < A_MINUTE)
    }
}

pub struct Alarms {
    alarms: Vec<Alarm>,
    heard_at: Option<Duration>,
    /// How many steps the service has been silent for.
    silence: u32,
    next_step: Option<Duration>,
}

impl Alarms {
    pub fn new(now: Duration) -> Self {
        Self { alarms: Vec::new(), heard_at: None, silence: 0, next_step: Some(now + STEP) }
    }

    /// Call this after everything that happens. `report` is the latest one and when it came, as long as it can be trusted. `is_watched`
    /// means that the window is in front of everything else.
    pub fn look(
        &mut self,
        now: Duration,
        link: Link,
        report: Option<(Duration, &SystemState)>,
        names: Names<'_>,
        is_watched: bool,
    ) -> Vec<Order> {
        match report {
            Some((at, state)) if self.heard_at != Some(at) => self.hear(at, state, names),
            _ => self.miss(now, link),
        }
        let mut orders = Vec::new();
        self.alarms.retain_mut(|alarm| {
            // Without a report nobody knows anything, except that there is none.
            if report.is_some() || alarm.message.code == SERVICE {
                orders.extend(alarm.tell(now, is_watched));
            }
            alarm.still_matters(now)
        });
        orders
    }

    /// Windows did not accept the warning. A later visit to the window may already have covered it.
    pub fn refused(&mut self, tag: &str) {
        for alarm in &mut self.alarms {
            if alarm.told == Told::ByNotification && alarm.message.tag() == tag {
                alarm.told = Told::Nothing;
            }
        }
    }

    /// When to look again, if nothing happens before.
    pub fn next_wake(&self) -> Option<Duration> {
        self.next_step.filter(|_| !self.has_said_that_nobody_is_there())
    }

    fn has_said_that_nobody_is_there(&self) -> bool {
        self.alarms.iter().any(|a| a.message.code == SERVICE && a.is_there && a.told != Told::Nothing)
    }

    fn hear(&mut self, now: Duration, state: &SystemState, names: Names<'_>) {
        self.heard_at = Some(now);
        self.silence = 0;
        self.next_step = Some(now + STEP);
        for alarm in &mut self.alarms {
            alarm.is_there = false;
        }
        for alert in state.alerts.iter().filter(|a| a.level == AlertLevel::Critical) {
            self.raise(advice::explain(alert, names), 1, now);
        }
        for alarm in self.alarms.iter_mut().filter(|a| !a.is_there && is_proof(state, &a.message)) {
            alarm.missing = alarm.missing.saturating_add(1);
        }
    }

    /// Nothing new from the service.
    fn miss(&mut self, now: Duration, link: Link) {
        if link == Link::WrongVersion {
            // It is there. It only speaks another language until the app is updated as well, and the tray icon says so.
            for alarm in self.alarms.iter_mut().filter(|a| a.message.code == SERVICE) {
                alarm.is_there = false;
                alarm.missing = OVER;
            }
            self.silence = 0;
            self.next_step = None;
            return;
        }
        if self.has_said_that_nobody_is_there() || now < *self.next_step.get_or_insert(now + STEP) {
            return;
        }
        self.next_step = Some(now + STEP);
        self.silence = self.silence.saturating_add(1);
        let patience = if self.heard_at.is_some() { MISSED } else { MISSED_AT_FIRST };
        if self.silence >= patience
            && let Some(message) = advice::connection(Link::Unreachable)
        {
            self.raise(message, SURE, now);
        }
    }

    fn raise(&mut self, message: Message, reports: u32, now: Duration) {
        if !self.alarms.iter().any(|a| a.message.is_same_as(&message)) {
            self.alarms.push(Alarm::new(message.clone(), now));
        }
        for alarm in self.alarms.iter_mut().filter(|a| a.message.is_same_as(&message)) {
            if alarm.reports == 0 {
                alarm.from = now;
            }
            alarm.message = message.clone();
            alarm.is_there = true;
            alarm.reports = alarm.reports.saturating_add(reports);
            alarm.missing = 0;
            alarm.until = now;
        }
    }
}

/// Whether a report that doesn't mention something means that it is over. When noCUE loses the cooler or leaves it to iCUE, the service
/// takes back most of what it said about it, and then nobody knows.
fn is_proof(state: &SystemState, about: &Message) -> bool {
    match about.code.as_str() {
        // About coolers that noCUE does not control. These stay until such a cooler has given an answer.
        "release-failed" | "other-cooler" => true,
        SERVICE => true,
        // Only when all is well there: nobody needs half an all-clear.
        _ => match about.device.as_ref().and_then(|id| state.devices.iter().find(|d| d.id == *id)) {
            Some(device) => device.cooling.unwrap_or(state.cooling) == CoolingStatus::Normal,
            // One that isn't there says nothing.
            None => about.device.is_none() && state.cooling == CoolingStatus::Normal,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use CoolingStatus::{Blocked, Critical, Disconnected, Normal};
    use nocue_core::{
        ipc::ServiceEvent,
        state::{Alert, DeviceState},
    };

    use super::{
        super::{advice::Situation, session::Session},
        *,
    };
    use crate::demo::service;

    const PUMP: &str = "pump-stopped";
    const HOT: &str = "coolant-critical";
    const RELEASE: &str = "release-failed";
    const HOUR: u32 = 3600;

    /// The service, the clock and the window. Every method returns what Windows was told meanwhile, in short.
    struct Story {
        alarms: Alarms,
        now: Duration,
        link: Link,
        latest: Option<(Duration, SystemState)>,
        is_watched: bool,
    }

    impl Story {
        fn new() -> Self {
            let now = Duration::from_secs(7);
            Self { alarms: Alarms::new(now), now, link: Link::Connecting, latest: None, is_watched: false }
        }

        fn look(&mut self) -> Vec<String> {
            // The session doesn't trust anything older either.
            self.latest.take_if(|(at, _)| self.now - *at >= Duration::from_secs(5));
            let report = self.latest.as_ref().map(|(at, state)| (*at, state));
            let orders = self.alarms.look(self.now, self.link, report, Names::default(), self.is_watched);
            orders
                .into_iter()
                .map(|order| match order {
                    Order::Show(message) => format!("show {}", message.tag()),
                    Order::Replace(message) => format!("replace {}: {}", message.tag(), message.title),
                    Order::Remove(tag) => format!("remove {tag}"),
                })
                .collect()
        }

        /// As many seconds, with a report in each of them.
        fn report(&mut self, seconds: u32, cooling: CoolingStatus, alerts: &[&str]) -> Vec<String> {
            let alerts = alerts.iter().map(|code| Alert::new(*code, AlertLevel::Critical, "Look now.")).collect();
            self.repeat(seconds, SystemState { cooling, alerts, ..Default::default() })
        }

        fn repeat(&mut self, seconds: u32, state: SystemState) -> Vec<String> {
            self.link = Link::Connected;
            let mut told = Vec::new();
            for _ in 0..seconds {
                self.now += Duration::from_secs(1);
                self.latest = Some((self.now, state.clone()));
                told.extend(self.look());
                // Other things happen in between, such as a mouse that moves over the window.
                self.now += Duration::from_millis(1);
                told.extend(self.look());
            }
            told
        }

        fn fine(&mut self, seconds: u32) -> Vec<String> {
            self.report(seconds, Normal, &[])
        }

        /// Nothing is heard. The app only wakes when it asked for it.
        fn silence(&mut self, seconds: u32) -> Vec<String> {
            let end = self.now + Duration::from_secs(seconds.into());
            // The loss itself is an event.
            let mut told = self.look();
            while let Some(at) = self.alarms.next_wake().filter(|at| *at <= end) {
                assert!(at > self.now, "it wakes for nothing");
                self.now = at;
                told.extend(self.look());
            }
            self.now = end;
            told.extend(self.look());
            told
        }

        fn watch(&mut self, is_watched: bool) -> Vec<String> {
            self.is_watched = is_watched;
            self.look()
        }
    }

    const NOTHING: &[&str] = &[];

    #[test]
    fn a_critical_alert_is_said_once_however_long_it_lasts() {
        let mut story = Story::new();
        assert_eq!(story.fine(10), NOTHING);
        assert_eq!(story.report(4, Critical, &[PUMP]), NOTHING);
        assert_eq!(story.report(1, Critical, &[PUMP]), ["show pump-stopped"]);
        assert_eq!(story.report(HOUR, Critical, &[PUMP]), NOTHING);
    }

    #[test]
    fn refusal_retries_only_the_affected_alarm_and_never_undoes_a_window_visit() {
        let mut story = Story::new();
        assert_eq!(story.report(SURE, Critical, &[PUMP, HOT]), ["show pump-stopped", "show coolant-critical"]);
        story.alarms.refused(PUMP);
        assert_eq!(story.report(59, Critical, &[PUMP, HOT]), NOTHING);
        assert_eq!(story.report(1, Critical, &[PUMP, HOT]), ["show pump-stopped"]);
        assert_eq!(story.watch(true), ["remove pump-stopped", "remove coolant-critical"]);
        story.alarms.refused(PUMP);
        assert_eq!(story.watch(false), NOTHING);
        assert_eq!(story.report(120, Critical, &[PUMP, HOT]), NOTHING);
    }

    #[test]
    fn the_words_are_those_of_the_window() {
        let alert = Alert::new(PUMP, AlertLevel::Critical, "The pump may have stopped. Shut down the PC and check the pump.");
        let state = SystemState { cooling: Critical, alerts: vec![alert], ..Default::default() };
        let (mut session, mut alarms) = (Session::new(Duration::ZERO), Alarms::new(Duration::ZERO));
        let mut orders = Vec::new();
        for second in (1..10).map(Duration::from_secs) {
            session.on_event(ServiceEvent::State(Arc::new(state.clone())), second);
            orders.extend(alarms.look(second, Link::Connected, session.report(), session.names(), false));
        }
        assert_eq!(orders, [Order::Show(advice::headline(Situation { link: Link::Connected, ..session.situation() }))]);
    }

    /// While the service starts, for example, there are no settings and no reading for a moment.
    #[test]
    fn something_that_is_over_at_once_is_not_worth_a_word() {
        let mut story = Story::new();
        assert_eq!(story.report(2, CoolingStatus::Failsafe, &["cooling-failsafe"]), NOTHING);
        assert_eq!(story.fine(HOUR), NOTHING);
        assert_eq!(story.report(4, CoolingStatus::Failsafe, &["cooling-failsafe"]), NOTHING);
        assert_eq!(story.fine(HOUR), NOTHING);
    }

    #[test]
    fn an_alert_that_was_there_before_the_app_is_said_as_well() {
        assert_eq!(Story::new().report(60, Critical, &[PUMP]), ["show pump-stopped"]);
    }

    #[test]
    fn flicker_is_said_once_and_ends_once() {
        let mut story = Story::new();
        let mut told = Vec::new();
        // A pump that is just about too slow, for an hour.
        for _ in 0..HOUR / 4 {
            told.extend(story.report(3, Critical, &[PUMP]));
            told.extend(story.fine(1));
        }
        assert_eq!(told, ["show pump-stopped"]);
        assert_eq!(story.fine(58), NOTHING);
        assert_eq!(story.fine(1), ["replace pump-stopped: The pump is running again"]);
        assert_eq!(story.fine(HOUR), NOTHING);
    }

    #[test]
    fn flicker_that_never_lasts_long_enough_is_said_too() {
        let mut story = Story::new();
        let mut told = Vec::new();
        for _ in 0..20 {
            told.extend(story.report(1, Critical, &[PUMP]));
            told.extend(story.fine(9));
        }
        assert_eq!(told, ["show pump-stopped"]);
    }

    #[test]
    fn what_comes_back_is_said_again() {
        let mut story = Story::new();
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
        assert_eq!(story.fine(59), NOTHING);
        assert_eq!(story.report(10, Critical, &[PUMP]), NOTHING, "still the same one");
        assert_eq!(story.fine(60), ["replace pump-stopped: The pump is running again"]);
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
    }

    #[test]
    fn the_calm_word_says_how_long_it_lasted() {
        let state = |alerts: &[&str]| SystemState {
            cooling: if alerts.is_empty() { Normal } else { Critical },
            alerts: alerts.iter().map(|code| Alert::new(*code, AlertLevel::Critical, "Look now.")).collect(),
            ..Default::default()
        };
        let mut alarms = Alarms::new(Duration::ZERO);
        let mut last = Vec::new();
        for second in 1..=300 {
            let now = Duration::from_secs(second);
            let orders =
                alarms.look(now, Link::Connected, Some((now, &state(if second <= 180 { &[PUMP] } else { &[] }))), Names::default(), false);
            if !orders.is_empty() {
                last = orders;
            }
        }
        let [Order::Replace(message)] = last.as_slice() else { panic!("{last:?}") };
        assert!(message.text.starts_with("“The pump may have stopped” was over after 3 minutes."), "{}", message.text);
    }

    #[test]
    fn whoever_looks_at_the_window_needs_no_notification() {
        let mut story = Story::new();
        story.watch(true);
        assert_eq!(story.report(10, Critical, &[PUMP]), NOTHING);
        // And knows about it afterwards.
        story.watch(false);
        assert_eq!(story.report(HOUR, Critical, &[PUMP]), NOTHING);
        assert_eq!(story.fine(HOUR), NOTHING, "there is nothing to replace");
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"], "this one is new");
    }

    #[test]
    fn a_glance_at_the_window_takes_the_notification_back() {
        let mut story = Story::new();
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
        assert_eq!(story.watch(true), ["remove pump-stopped"]);
        assert_eq!(story.watch(false), NOTHING);
        assert_eq!(story.report(HOUR, Critical, &[PUMP]), NOTHING);
    }

    /// Then the last thing they know is that all is well.
    #[test]
    fn whoever_saw_it_end_is_told_when_it_comes_back_but_not_twice_in_a_minute() {
        let mut story = Story::new();
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
        assert_eq!(story.fine(2), NOTHING);
        assert_eq!(story.watch(true), ["remove pump-stopped"]);
        assert_eq!(story.fine(3), NOTHING);
        assert_eq!(story.watch(false), NOTHING);
        // It popped up 10 seconds ago. The minute is over in 50.
        assert_eq!(story.report(49, Critical, &[PUMP]), NOTHING);
        assert_eq!(story.report(2, Critical, &[PUMP]), ["show pump-stopped"]);

        // Much later there is no need to wait, except to be sure.
        assert_eq!(story.report(HOUR, Critical, &[PUMP]), NOTHING);
        assert_eq!(story.fine(2), NOTHING);
        assert_eq!(story.watch(true), ["remove pump-stopped"]);
        assert_eq!(story.watch(false), NOTHING);
        assert_eq!(story.report(4, Critical, &[PUMP]), NOTHING);
        assert_eq!(story.report(1, Critical, &[PUMP]), ["show pump-stopped"]);
    }

    #[test]
    fn everything_has_a_notification_of_its_own() {
        let mut story = Story::new();
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
        assert_eq!(story.report(30, Critical, &[HOT, PUMP]), ["show coolant-critical"]);
        assert_eq!(story.report(HOUR, Critical, &[HOT]), NOTHING, "no all-clear for the pump while the coolant is too hot");
        let mut end = story.fine(60);
        end.sort();
        assert_eq!(end, ["replace coolant-critical: The coolant has cooled down", "replace pump-stopped: The pump is running again"]);
        let mut both = story.report(5, Critical, &[HOT, PUMP]);
        both.sort();
        assert_eq!(both, ["show coolant-critical", "show pump-stopped"]);
    }

    /// Two pumps are two problems, and the end of one says nothing about the other.
    #[test]
    fn every_cooler_counts_for_itself() {
        let state = |stopped: [bool; 2]| {
            let ids = ["hub:1", "hub:2"];
            let of = |id: &str, is_stopped| DeviceState {
                id: id.into(),
                cooling: Some(if is_stopped { Critical } else { Normal }),
                ..service::device()
            };
            let alert = |id: &str| Alert { device_id: Some(id.into()), ..Alert::new(PUMP, AlertLevel::Critical, "Look now.") };
            SystemState {
                cooling: if stopped.contains(&true) { Critical } else { Normal },
                devices: ids.iter().zip(stopped).map(|(id, stopped)| of(id, stopped)).collect(),
                alerts: ids.iter().zip(stopped).filter(|(_, stopped)| *stopped).map(|(id, _)| alert(id)).collect(),
                ..Default::default()
            }
        };
        let mut story = Story::new();
        let tag = |told: Vec<String>| {
            told.iter().map(|one| one.split(' ').nth(1).unwrap_or_default().trim_end_matches(':').to_string()).collect::<Vec<_>>()
        };
        let first = tag(story.repeat(10, state([true, false])));
        let second = tag(story.repeat(10, state([true, true])));
        assert!(first.len() == 1 && second.len() == 1 && first != second);
        // The first one runs again, while the other cooler is still in trouble.
        let end = story.repeat(60, state([false, true]));
        assert!(end.len() == 1 && end[0].starts_with("replace") && tag(end) == first);
        // One that is unplugged says nothing.
        let gone = SystemState { cooling: Normal, ..Default::default() };
        assert_eq!(story.repeat(HOUR, gone), NOTHING);
    }

    #[test]
    fn only_critical_alerts_count() {
        let state = |level| SystemState { cooling: Normal, alerts: vec![Alert::new("fan", level, "A fan is slow.")], ..Default::default() };
        let mut story = Story::new();
        assert_eq!(story.repeat(HOUR, state(AlertLevel::Info)), NOTHING);
        assert_eq!(story.repeat(HOUR, state(AlertLevel::Warning)), NOTHING);
        assert_eq!(story.repeat(5, state(AlertLevel::Critical)), ["show fan"], "it got worse");
        assert_eq!(story.repeat(60, state(AlertLevel::Warning)), ["replace fan: A problem is over"]);
    }

    #[test]
    fn other_words_for_the_same_thing_are_nothing_new() {
        let state = |text: &str| SystemState {
            cooling: CoolingStatus::Failsafe,
            alerts: vec![Alert::new("cooling-failsafe", AlertLevel::Critical, text)],
            ..Default::default()
        };
        let mut story = Story::new();
        assert_eq!(story.repeat(10, state("No coolant reading.")), ["show cooling-failsafe"]);
        assert_eq!(story.repeat(10, state("Invalid fan speeds.")), NOTHING);
    }

    /// The service takes its alerts back when it loses the cooler or leaves it to iCUE. The pump is no better for that.
    #[test]
    fn nobody_says_it_is_over_without_knowing() {
        for unknown in [Blocked, Disconnected] {
            let mut story = Story::new();
            assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
            assert_eq!(story.report(HOUR, unknown, &[]), NOTHING, "{unknown:?}");
            assert_eq!(story.report(10, Critical, &[PUMP]), NOTHING, "still the same one");
            assert_eq!(story.fine(60), ["replace pump-stopped: The pump is running again"]);
        }
    }

    /// This one is about a cooler that noCUE doesn't control, so its end is known then as well.
    #[test]
    fn a_cooler_that_was_given_back_after_all_is_fine_while_icue_runs() {
        let mut story = Story::new();
        assert_eq!(story.report(10, Blocked, &[RELEASE]), ["show release-failed"]);
        assert_eq!(story.report(60, Blocked, &[]), ["replace release-failed: The cooler is all right"]);
    }

    #[test]
    fn a_refused_service_alarm_retries_without_another_report() {
        let mut story = Story::new();
        story.fine(10);
        story.link = Link::Reconnecting;
        assert_eq!(story.silence(30), ["show service"]);
        story.alarms.refused("service");
        assert!(story.alarms.next_wake().is_some());
        assert_eq!(story.silence(59), NOTHING);
        assert_eq!(story.silence(2), ["show service"]);
        assert_eq!(story.alarms.next_wake(), None);
    }

    #[test]
    fn a_service_that_falls_silent_is_missed_once() {
        let mut story = Story::new();
        story.fine(10);
        story.link = Link::Reconnecting;
        assert_eq!(story.silence(29), NOTHING);
        assert_eq!(story.silence(1), ["show service"]);
        assert_eq!(story.alarms.next_wake(), None, "there is nothing left to wait for");
        assert_eq!(story.silence(10 * HOUR), NOTHING);
        assert_eq!(story.fine(59), NOTHING);
        assert_eq!(story.fine(1), ["remove service"]);
        story.link = Link::Reconnecting;
        assert_eq!(story.silence(40), ["show service"], "the next time counts again");
    }

    #[test]
    fn a_service_that_keeps_failing_is_said_once() {
        let mut story = Story::new();
        story.fine(100);
        let mut told = Vec::new();
        for _ in 0..50 {
            story.link = Link::Reconnecting;
            told.extend(story.silence(45));
            told.extend(story.fine(20));
        }
        assert_eq!(told, ["show service"]);
    }

    #[test]
    fn windows_may_take_its_time_to_start_the_service() {
        let mut story = Story::new();
        assert_eq!(story.silence(299), NOTHING);
        assert_eq!(story.silence(1), ["show service"]);
        let mut story = Story::new();
        assert_eq!(story.silence(290), NOTHING);
        assert_eq!(story.fine(HOUR), NOTHING);
    }

    #[test]
    fn whoever_sees_that_the_service_is_gone_needs_no_notification() {
        let mut story = Story::new();
        story.fine(10);
        story.watch(true);
        story.link = Link::Unreachable;
        assert_eq!(story.silence(HOUR), NOTHING);
        story.watch(false);
        assert_eq!(story.silence(HOUR), NOTHING);

        let mut story = Story::new();
        story.fine(10);
        assert_eq!(story.silence(HOUR), ["show service"]);
        assert_eq!(story.watch(true), ["remove service"]);
    }

    #[test]
    fn a_pc_that_was_asleep_has_missed_nobody() {
        let mut story = Story::new();
        story.fine(10);
        for _ in 0..20 {
            // The first thing after waking up is an alarm that is long overdue.
            story.now += Duration::from_secs(8 * 3600);
            assert_eq!(story.look(), NOTHING);
            story.now += Duration::from_secs(1);
            assert_eq!(story.look(), NOTHING);
            assert_eq!(story.fine(3), NOTHING);
        }
        // Sleep doesn't make a short alert a long one, and no pause a long one either.
        assert_eq!(story.report(2, CoolingStatus::Failsafe, &["cooling-failsafe"]), NOTHING);
        story.now += Duration::from_secs(8 * 3600);
        assert_eq!(story.report(2, CoolingStatus::Failsafe, &["cooling-failsafe"]), NOTHING);
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
        story.fine(5);
        story.now += Duration::from_secs(8 * 3600);
        assert_eq!(story.fine(15), NOTHING, "the pump gets a few seconds after waking up before it counts as stopped");
        assert_eq!(story.report(10, Critical, &[PUMP]), NOTHING);
    }

    #[test]
    fn silence_says_nothing_about_the_pump() {
        let mut story = Story::new();
        assert_eq!(story.report(10, Critical, &[PUMP]), ["show pump-stopped"]);
        story.link = Link::Reconnecting;
        assert_eq!(story.silence(HOUR), ["show service"]);
        assert_eq!(story.watch(true), ["remove service"], "the window doesn't mention the pump now");
        assert_eq!(story.watch(false), NOTHING);
        assert_eq!(story.report(HOUR, Critical, &[PUMP]), NOTHING);
        assert_eq!(story.fine(60), ["replace pump-stopped: The pump is running again"]);

        // Something that was about to be said waits until it is known again.
        let mut story = Story::new();
        assert_eq!(story.report(4, Critical, &[HOT]), NOTHING);
        assert_eq!(story.silence(20), NOTHING);
        assert_eq!(story.report(1, Critical, &[HOT]), ["show coolant-critical"]);
    }

    #[test]
    fn another_version_of_the_service_is_not_silence() {
        let mut story = Story::new();
        story.fine(10);
        story.link = Link::WrongVersion;
        story.latest = None;
        assert_eq!(story.silence(10 * HOUR), NOTHING);
        assert_eq!(story.alarms.next_wake(), None);

        let mut story = Story::new();
        story.fine(10);
        story.link = Link::Unreachable;
        assert_eq!(story.silence(HOUR), ["show service"]);
        story.link = Link::WrongVersion;
        assert_eq!(story.look(), ["remove service"], "it is there after all");
        // Gone again
        story.link = Link::Reconnecting;
        assert_eq!(story.silence(40), ["show service"]);
    }

    #[test]
    fn what_is_long_over_is_forgotten() {
        let mut story = Story::new();
        for number in 0..100 {
            let code = format!("problem-{number}");
            story.report(6, Critical, &[code.as_str()]);
        }
        story.fine(200);
        assert!(story.alarms.alarms.is_empty());
    }
}
