// SPDX-License-Identifier: GPL-3.0-or-later
//! What lies around the pages: which one is open, the question being asked, and the message at the bottom.

use std::time::Duration;

use nocue_core::{config::CoolingConfig, import::IcueImport, state::AlertLevel};
use nocue_window::{MainWindow, MessageCard, Mood as MoodLook, Page, QuestionData, ShellData, TickRow};
use slint::{ComponentHandle, SharedString};

use crate::{
    app::{App, Core},
    logic::{
        advice::{self, Message, Mood},
        units,
    },
    rows::Rows,
};

/// How long a confirmation stays.
const LONG_ENOUGH: Duration = Duration::from_secs(6);

struct Notice {
    text: String,
    is_problem: bool,
    /// Problems stay until they are dismissed or something newer is said.
    until: Option<Duration>,
}

/// Says what is wrong with a text, if anything.
pub type Check = Box<dyn Fn(&str) -> Option<&'static str>>;

/// What happens after a yes, with what was filled in.
pub type Then = Box<dyn FnOnce(&mut App, Body)>;

/// What a question shows besides its text.
pub enum Body {
    Nothing,
    /// Escape, Enter and the sole button all cancel the pending action.
    Countdown,
    /// A line of text to fill in, and what may be wrong with it.
    Name {
        label: &'static str,
        value: String,
        problem: Check,
    },
    /// What was found in iCUE, with a tick for each thing to bring over.
    Import(Box<ImportPlan>),
    /// An absent key section cannot be selected. An empty one can clear existing assignments.
    Review {
        notes: Vec<String>,
        keys: Option<bool>,
    },
}

/// Only ever asked because the user pressed something.
pub struct Question {
    pub title: String,
    pub text: String,
    /// What the button does, in its own words: "Delete", never "OK".
    pub accept: &'static str,
    pub body: Body,
    pub then: Then,
}

pub struct ImportPlan {
    pub found: IcueImport,
    pub profiles: Vec<Tick>,
    pub pictures: Vec<Tick>,
}

pub struct Tick {
    pub name: String,
    pub detail: String,
    pub on: bool,
}

impl Question {
    pub fn new(title: impl Into<String>, text: impl Into<String>, accept: &'static str, then: impl FnOnce(&mut App) + 'static) -> Self {
        Self { title: title.into(), text: text.into(), accept, body: Body::Nothing, then: Box::new(move |app, _| then(app)) }
    }

    pub fn can_accept(&self) -> bool {
        match &self.body {
            Body::Nothing | Body::Countdown | Body::Review { .. } => true,
            Body::Name { value, problem, .. } => problem(value).is_none(),
            Body::Import(plan) => plan.profiles.iter().chain(&plan.pictures).any(|t| t.on),
        }
    }
}

pub struct Shell {
    pub page: Page,
    question: Option<Question>,
    /// Counts questions, so that the window can tell a new one from the one before.
    asked: u32,
    notice: Option<Notice>,
    /// The light that flashes so that the user can see which one it is, and until when.
    pub flashing: Option<(String, Duration)>,
    /// The user wants the whole app to end, tray icon included.
    pub wants_to_quit: bool,
    profiles: Rows<TickRow>,
    pictures: Rows<TickRow>,
    notes: Rows<SharedString>,
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            page: Page::Home,
            question: None,
            asked: 0,
            notice: None,
            flashing: None,
            wants_to_quit: false,
            profiles: Rows::default(),
            pictures: Rows::default(),
            notes: Rows::default(),
        }
    }
}

impl Shell {
    /// One question at a time: a second one means the first is no longer wanted.
    pub fn ask(&mut self, question: Question) {
        self.question = Some(question);
        self.asked = self.asked.wrapping_add(1);
    }

    pub fn question(&mut self) -> Option<&mut Question> {
        self.question.as_mut()
    }

    pub fn answered(&mut self) -> Option<Question> {
        self.question.take()
    }

    /// A short confirmation, for things with no visible result.
    pub fn tell(&mut self, text: impl Into<String>, now: Duration) {
        self.notice = Some(Notice { text: text.into(), is_problem: false, until: Some(now + LONG_ENOUGH) });
    }

    pub fn complain(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { text: text.into(), is_problem: true, until: None });
    }

    pub fn dismiss_notice(&mut self) {
        self.notice = None;
    }

    /// Takes away what is over by now, and says when the next thing will be.
    pub fn next_wake(&mut self, now: Duration) -> Option<Duration> {
        self.notice = self.notice.take().filter(|notice| notice.until.is_none_or(|until| until > now));
        self.flashing = self.flashing.take().filter(|(_, until)| *until > now);
        let notice = self.notice.as_ref().and_then(|notice| notice.until);
        [notice, self.flashing.as_ref().map(|(_, until)| *until)].into_iter().flatten().min()
    }

    pub fn show(&self, core: &Core, window: &MainWindow) {
        let data = window.global::<ShellData>();
        let session = &core.session;
        data.set_page(self.page);
        data.set_can_change(session.can_change());
        data.set_attention(session.state().is_some_and(advice::needs_attention));
        let coolant = session.coolant();
        let limit = session.cooling().map_or(CoolingConfig::default().critical_coolant, |c| c.critical_coolant);
        let fahrenheit = session.fahrenheit();
        data.set_coolant(coolant.map(|c| format!("{}°", units::number(units::from_celsius(c, fahrenheit), 1))).unwrap_or_default().into());
        data.set_coolant_mood(mood(coolant.map_or(Mood::Good, |c| advice::closeness(c, limit))));
        let spoken = coolant.map(|c| format!("Coolant {}", units::temperature(c, fahrenheit, 1))).unwrap_or_default();
        data.set_coolant_spoken(spoken.into());
        // The home page says so itself.
        let banner = advice::banner(session.situation());
        data.set_has_banner(banner.is_some());
        let has_warning = session.state().is_some_and(|s| s.alerts.iter().any(|a| a.level != AlertLevel::Info));
        data.set_attention_mood(mood(match &banner {
            Some(banner) if banner.mood == Mood::Critical => Mood::Critical,
            _ if has_warning => Mood::Warning,
            _ => Mood::Notice,
        }));
        data.set_banner(card(&banner.unwrap_or_default()));
        data.set_notice(self.notice.as_ref().map(|n| n.text.as_str().into()).unwrap_or_default());
        data.set_notice_is_problem(self.notice.as_ref().is_some_and(|n| n.is_problem));

        let data = window.global::<QuestionData>();
        let Some(question) = &self.question else {
            data.set_open(false);
            return;
        };
        data.set_title(question.title.as_str().into());
        data.set_text(question.text.as_str().into());
        data.set_accept(question.accept.into());
        data.set_cancel(if matches!(question.body, Body::Countdown) { "" } else { "Cancel" }.into());
        data.set_can_accept(question.can_accept());
        let (mut entry, mut plan, mut notes, mut keys) = (None, None, &[][..], None);
        match &question.body {
            Body::Nothing | Body::Countdown => {}
            Body::Name { label, value, problem } => entry = Some((*label, value, problem(value))),
            Body::Import(import) => {
                plan = Some(import);
                notes = &import.found.notes;
            }
            Body::Review { notes: review, keys: include } => {
                notes = review;
                keys = *include;
            }
        }
        data.set_can_restore_keys(keys.is_some());
        data.set_restore_keys(keys.unwrap_or(false));
        data.set_has_entry(entry.is_some());
        if let Some((label, value, problem)) = entry {
            data.set_entry_label(label.into());
            data.set_entry(value.as_str().into());
            data.set_entry_problem(problem.unwrap_or_default().into());
        }
        let row = |t: &Tick| TickRow { name: t.name.as_str().into(), detail: t.detail.as_str().into(), ticked: t.on };
        data.set_profiles(self.profiles.show(plan.iter().flat_map(|p| &p.profiles).map(row)));
        data.set_pictures(self.pictures.show(plan.iter().flat_map(|p| &p.pictures).map(row)));
        data.set_notes(self.notes.show(notes.iter().map(|n| n.as_str().into())));
        data.set_open(true);
    }
}

pub fn mood(mood: Mood) -> MoodLook {
    match mood {
        Mood::Busy => MoodLook::Busy,
        Mood::Good => MoodLook::Good,
        Mood::Notice => MoodLook::Notice,
        Mood::Warning => MoodLook::Warning,
        Mood::Critical => MoodLook::Critical,
    }
}

/// A message the way the window shows it.
pub fn card(message: &Message) -> MessageCard {
    MessageCard {
        mood: mood(message.mood),
        word: message.mood.word().into(),
        title: message.title.as_str().into(),
        text: message.text.as_str().into(),
        fix: message.fix.label().into(),
        or: message.or.label().into(),
    }
}
