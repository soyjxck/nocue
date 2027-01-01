// SPDX-License-Identifier: GPL-3.0-or-later
//! Which of the cues are met at this moment. Knows nothing about Windows except what `Eyes` see, and nothing about time except what it is told,
//! so tests can play through everything that programs do on their way to the front.
//!
//! Windows says when another window comes to the front, but not always at the right moment, and now and then not at all. So there are a few more
//! looks after each such word, and none at all while nothing happens.
use std::{collections::BTreeSet, time::Duration};

use nocue_core::scene::{Cue, is_meant};

/// Who is in front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Front {
    /// No window at all. That is also so for a moment on the way from one to the next.
    Nobody,
    /// noCUE itself, which counts as no program: whoever sets up a scene doesn't want to see it go off.
    Own,
    /// The frame around a store app whose own window isn't in it yet.
    Frame,
    /// What Windows shows in place of a window that doesn't answer. Some games are like that for a while whenever they load something.
    Hung,
    /// By the number of its process and its path, or only its name if Windows keeps the rest to itself.
    Program { id: u32, path: String },
}

/// What can be seen of the desktop.
pub(crate) trait Eyes {
    fn front(&mut self) -> Front;

    /// The paths of all running programs whose file has one of these names, which are in lower case. `None` if nobody can say right now.
    fn running(&mut self, names: &BTreeSet<String>) -> Option<Vec<String>>;
}

const fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

/// After every word from Windows. A game that takes the whole screen for itself is in front only some time after that, and a window that has just
/// opened may yet pass to another program.
const SECOND_LOOKS: [Duration; 3] = [ms(80), ms(400), ms(1500)];
/// How long somebody else has to be in front before the scene of a program ends. Alt+Tab shows a window of its own on the way.
const LEAVING: Duration = ms(250);
/// Until a store app has moved into its frame, or a window answers again. Longer after the first seconds, because some never do.
const UNCLEAR: Duration = ms(250);
const UNCLEAR_FOR_LONG: Duration = ms(3000);
const SLOWLY: Duration = ms(2000);
/// How often to go through the list of programs.
const LIST: Duration = ms(2500);

pub(crate) struct Look {
    cues: Vec<Cue>,
    /// The files that `Cue::Running` is about.
    names: BTreeSet<String>,
    has_front: bool,
    /// Who counts as being in front: the number of the process and its path.
    front: Option<(u32, String)>,
    /// Somebody without a cue has been in front since then, and the one before still counts.
    leaving: Option<Duration>,
    /// When to look again, the next one first.
    again: Vec<Duration>,
    looked_at: Duration,
    unclear_since: Option<Duration>,
    /// The program in front has a cue, and nobody can wait for its end.
    is_blind: bool,
    /// It has ended, although its window may still be there for a moment.
    gone: Option<u32>,
    running: Vec<String>,
    list_at: Option<Duration>,
    is_locked: bool,
    is_dark: bool,
}

/// The file of a program, by its cue or its path.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

impl Look {
    /// The first look at everything. `cues` hold each one once.
    pub fn new(cues: Vec<Cue>, is_locked: bool, now: Duration, eyes: &mut dyn Eyes) -> Self {
        let names: BTreeSet<_> =
            cues.iter().filter_map(|cue| if let Cue::Running(name) = cue { Some(file_name(name).to_lowercase()) } else { None }).collect();
        let mut look = Self {
            has_front: cues.iter().any(|cue| matches!(cue, Cue::Front(_))),
            cues,
            names,
            front: None,
            leaving: None,
            again: Vec::new(),
            looked_at: now,
            unclear_since: None,
            is_blind: false,
            gone: None,
            running: Vec::new(),
            list_at: None,
            is_locked,
            is_dark: false,
        };
        look.stirred(now, eyes);
        look.go_through_list(now, eyes);
        look
    }

    /// Something has come to the front, or left it, or may have.
    pub fn stirred(&mut self, now: Duration, eyes: &mut dyn Eyes) {
        if self.has_front {
            self.again = SECOND_LOOKS.map(|later| now + later).into();
            self.look(now, eyes);
        }
    }

    /// The process that `waits_for` has named is over. Windows doesn't always say who is in front after that, because it may be nobody.
    pub fn ended(&mut self, now: Duration, eyes: &mut dyn Eyes) {
        self.gone = self.front.take().map(|(id, _)| id);
        self.leaving = None;
        self.stirred(now, eyes);
    }

    /// Nobody can wait for the process that `waits_for` has named.
    pub fn cannot_wait(&mut self) {
        self.is_blind = true;
    }

    pub fn set_locked(&mut self, is_locked: bool, now: Duration, eyes: &mut dyn Eyes) {
        self.is_locked = is_locked;
        self.stirred(now, eyes);
    }

    pub fn set_dark(&mut self, is_dark: bool) {
        self.is_dark = is_dark;
    }

    /// Time has passed. Nothing happens before the moment that `next` has given.
    pub fn tick(&mut self, now: Duration, eyes: &mut dyn Eyes) {
        if self.next_look().is_some_and(|at| at <= now) {
            self.again.retain(|at| *at > now);
            self.look(now, eyes);
        }
        if self.list_at.is_some_and(|at| at <= now) {
            self.go_through_list(now, eyes);
        }
    }

    /// When to call `tick`. `None` while there is nothing to wait for but Windows.
    pub fn next(&self) -> Option<Duration> {
        [self.next_look(), self.list_at].into_iter().flatten().min()
    }

    fn next_look(&self) -> Option<Duration> {
        let leaving = self.leaving.map(|since| since + LEAVING);
        let unclear = self.unclear_since.map(|since| {
            let is_slow = self.looked_at.saturating_sub(since) >= UNCLEAR_FOR_LONG;
            self.looked_at + if is_slow { SLOWLY } else { UNCLEAR }
        });
        let blind = (self.is_blind && self.waits_for().is_some()).then(|| self.looked_at + SLOWLY);
        [self.again.first().copied(), leaving, unclear, blind].into_iter().flatten().min()
    }

    /// The process in front, if its end would end a scene.
    pub fn waits_for(&self) -> Option<u32> {
        self.front.as_ref().filter(|(_, path)| self.is_cued(path)).map(|(id, _)| *id)
    }

    /// The cues that are met, in the order in which they were given.
    pub fn met(&self) -> Vec<Cue> {
        let is_met = |cue: &&Cue| match cue {
            Cue::Front(name) => self.front.as_ref().is_some_and(|(_, path)| is_meant(name, path)),
            Cue::Running(name) => self.running.iter().any(|path| is_meant(name, path)),
            Cue::Locked => self.is_locked,
            Cue::Dark => self.is_dark,
            Cue::Daily { .. } | Cue::Weekly { .. } | Cue::Sensor { .. } | Cue::Alert { .. } => false,
        };
        self.cues.iter().filter(is_met).cloned().collect()
    }

    fn is_cued(&self, path: &str) -> bool {
        self.cues.iter().any(|cue| matches!(cue, Cue::Front(name) if is_meant(name, path)))
    }

    fn look(&mut self, now: Duration, eyes: &mut dyn Eyes) {
        self.looked_at = now;
        let seen = eyes.front();
        self.unclear_since = if matches!(seen, Front::Frame | Front::Hung) { self.unclear_since.or(Some(now)) } else { None };
        if seen == Front::Hung {
            // Nobody can say who it is, but most likely it is still the same.
            self.leaving = None;
            return;
        }
        let seen = match seen {
            Front::Program { id, path } if self.gone != Some(id) => {
                // The number may be given to somebody else from now on.
                self.gone = None;
                Some((id, path))
            }
            _ => None,
        };
        if seen == self.front {
            self.leaving = None;
            return;
        }
        let has_cue = |front: &Option<(u32, String)>| front.as_ref().is_some_and(|(_, path)| self.is_cued(path));
        // Whoever brings up a scene does so at once, and so does whoever takes nothing down.
        if !has_cue(&seen) && has_cue(&self.front) {
            let since = *self.leaving.get_or_insert(now);
            if now.saturating_sub(since) < LEAVING {
                return;
            }
        }
        self.front = seen;
        self.leaving = None;
        self.is_blind = false;
    }

    fn go_through_list(&mut self, now: Duration, eyes: &mut dyn Eyes) {
        if self.names.is_empty() {
            return;
        }
        if let Some(running) = eyes.running(&self.names) {
            self.running = running;
        }
        self.list_at = Some(now + LIST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = r"C:\Games\Some Game\game.exe";
    const OTHER: &str = r"C:\Games\Other\other.exe";
    const BROWSER: &str = r"C:\Program Files\Browser\browser.exe";
    const SWITCHER: &str = r"C:\Windows\explorer.exe";

    /// A desktop that does what it is told.
    #[derive(Default)]
    struct Desk {
        front: Option<Front>,
        running: Option<Vec<String>>,
        looks: usize,
        lists: usize,
    }

    impl Eyes for Desk {
        fn front(&mut self) -> Front {
            self.looks += 1;
            self.front.clone().unwrap_or(Front::Nobody)
        }

        fn running(&mut self, names: &BTreeSet<String>) -> Option<Vec<String>> {
            self.lists += 1;
            let is_named = |path: &String| names.contains(&file_name(path).to_lowercase());
            self.running.as_ref().map(|all| all.iter().filter(|path| is_named(path)).cloned().collect())
        }
    }

    fn program(id: u32, path: &str) -> Front {
        Front::Program { id, path: path.into() }
    }

    /// Plays a story: what is in front, and whether Windows says anything about it.
    struct Story {
        look: Look,
        desk: Desk,
        now: Duration,
        /// When the met cues changed, and to what.
        log: Vec<(u64, Vec<Cue>)>,
    }

    impl Story {
        fn new(cues: &[Cue]) -> Self {
            let mut desk = Desk::default();
            let look = Look::new(cues.to_vec(), false, Duration::ZERO, &mut desk);
            Self { look, desk, now: Duration::ZERO, log: vec![] }
        }

        fn note(&mut self) {
            let met = self.look.met();
            if self.log.last().map_or(&[][..], |(_, before)| before) != met {
                self.log.push((self.now.as_millis() as u64, met));
            }
        }

        fn front(&mut self, front: Front) -> &mut Self {
            self.desk.front = Some(front);
            self
        }

        /// Windows says that something has changed.
        fn word(&mut self) -> &mut Self {
            self.look.stirred(self.now, &mut self.desk);
            self.note();
            self
        }

        fn pass(&mut self, milliseconds: u64) -> &mut Self {
            let end = self.now + ms(milliseconds);
            while let Some(next) = self.look.next().filter(|next| *next <= end) {
                self.now = next.max(self.now);
                self.look.tick(self.now, &mut self.desk);
                self.note();
            }
            self.now = end;
            self
        }

        fn is_up(&self) -> bool {
            !self.look.met().is_empty()
        }
    }

    fn front(name: &str) -> Cue {
        Cue::Front(name.into())
    }

    #[test]
    fn a_program_in_front_counts_at_once_and_its_end_a_moment_later() {
        let mut story = Story::new(&[front("game.exe")]);
        story.pass(5000).front(program(1, GAME)).word();
        assert_eq!(story.log, [(5000, vec![front("game.exe")])]);
        story.pass(5000).front(program(2, BROWSER)).word().pass(5000);
        assert_eq!(story.log[1], (10_250, vec![]));
    }

    #[test]
    fn nothing_is_looked_at_while_nothing_happens() {
        let mut story = Story::new(&[front("game.exe"), Cue::Locked, Cue::Dark]);
        story.front(program(1, GAME)).word().pass(10_000);
        let looks = story.desk.looks;
        assert!(looks <= 8, "{looks}");
        assert_eq!(story.look.next(), None, "nobody has to wake up for it");
        story.pass(3_600_000);
        assert_eq!((story.desk.looks, story.desk.lists), (looks, 0));
        // Without a cue about it, nobody even asks who is in front.
        let mut story = Story::new(&[Cue::Locked]);
        story.word().pass(10_000);
        assert_eq!((story.desk.looks, story.look.next()), (0, None));
    }

    #[test]
    fn alt_tab_and_back_does_not_end_a_scene() {
        let mut story = Story::new(&[front("game.exe")]);
        story.front(program(1, GAME)).word().pass(5000);
        story.front(program(9, SWITCHER)).word().pass(120).front(Front::Nobody).word().pass(60).front(program(1, GAME)).word().pass(5000);
        assert_eq!(story.log.len(), 1, "{:?}", story.log);
        // To somewhere else, and back much later.
        story.front(program(9, SWITCHER)).word().pass(100).front(program(2, BROWSER)).word().pass(60_000);
        assert!(!story.is_up());
        story.front(program(9, SWITCHER)).word().pass(100).front(program(1, GAME)).word();
        assert!(story.is_up(), "it comes back at once");
    }

    /// Reported about iCUE: after Alt+Tab the profile doesn't come back. The word from Windows comes while the game isn't in front yet, or never.
    #[test]
    fn a_game_that_comes_back_late_is_noticed_all_the_same() {
        for late in [30, 200, 1200] {
            let mut story = Story::new(&[front("game.exe")]);
            story.front(program(1, GAME)).word().pass(3000).front(program(2, BROWSER)).word().pass(3000);
            assert!(!story.is_up());
            story.word().pass(late).front(program(1, GAME)).pass(1500);
            assert!(story.is_up(), "{late} ms after the word");
        }
    }

    #[test]
    fn from_one_game_to_the_next_there_is_no_gap() {
        let mut story = Story::new(&[front("game.exe"), front("other.exe")]);
        story.front(program(1, GAME)).word().pass(3000).front(program(2, OTHER)).word();
        assert_eq!(story.log, [(0, vec![front("game.exe")]), (3000, vec![front("other.exe")])]);
    }

    #[test]
    fn a_program_that_ends_in_front_ends_its_scene_at_once() {
        let mut story = Story::new(&[front("game.exe")]);
        story.front(program(7, GAME)).word().pass(60_000);
        assert_eq!(story.look.waits_for(), Some(7));
        // Its window is still there for a moment, and Windows says nothing.
        story.look.ended(story.now, &mut story.desk);
        story.note();
        assert_eq!((story.is_up(), story.look.waits_for()), (false, None));
        story.pass(200).front(Front::Nobody).pass(5000);
        assert!(!story.is_up());
        // It starts again, perhaps with the same number.
        story.front(program(2, BROWSER)).word().pass(3000).front(program(7, GAME)).word();
        assert!(story.is_up());
        // Nobody waits for a program that has nothing to do with any scene.
        story.front(program(2, BROWSER)).word().pass(3000);
        assert_eq!(story.look.waits_for(), None);
    }

    #[test]
    fn a_program_nobody_can_wait_for_is_looked_at_now_and_then() {
        let mut story = Story::new(&[front("game.exe")]);
        story.front(program(7, GAME)).word().pass(60_000);
        story.look.cannot_wait();
        story.front(Front::Nobody).pass(2500);
        assert!(!story.is_up());
        let looks = story.desk.looks;
        story.pass(60_000);
        assert!(story.desk.looks <= looks + 1, "and only while it is in front");
    }

    #[test]
    fn a_store_app_counts_once_it_is_in_its_frame() {
        let mut story = Story::new(&[front("app.exe")]);
        story.front(Front::Frame).word().pass(2100).front(program(3, r"C:\Program Files\WindowsApps\App\app.exe")).pass(300);
        assert!(story.is_up());
        // One that takes very long, or never gets there, costs next to nothing.
        let mut story = Story::new(&[front("app.exe")]);
        story.front(Front::Frame).word().pass(60_000);
        assert!(story.desk.looks < 50, "{}", story.desk.looks);
        story.front(program(3, r"C:\x\app.exe")).pass(2000);
        assert!(story.is_up());
    }

    #[test]
    fn a_game_that_does_not_answer_for_a_while_is_still_in_front() {
        let mut story = Story::new(&[front("game.exe")]);
        story.front(program(1, GAME)).word().pass(5000).front(Front::Hung).word().pass(20_000).front(program(1, GAME)).word().pass(5000);
        assert_eq!(story.log.len(), 1, "{:?}", story.log);
        assert!(story.desk.looks < 50, "{}", story.desk.looks);
        // On its way to somebody else, and Windows doesn't say when it is over.
        story.front(program(2, BROWSER)).word().pass(100).front(Front::Hung).word().pass(5000);
        assert!(story.is_up());
        story.front(program(2, BROWSER)).pass(3000);
        assert!(!story.is_up());
    }

    #[test]
    fn nocue_itself_is_no_program() {
        let mut story = Story::new(&[front("game.exe")]);
        story.front(program(1, GAME)).word().pass(3000).front(Front::Own).word().pass(1000);
        assert!(!story.is_up());
        story.front(program(1, GAME)).word();
        assert!(story.is_up());
    }

    #[test]
    fn running_programs_are_looked_for_every_few_seconds_and_only_if_somebody_asks() {
        let running = |name: &str| Cue::Running(name.into());
        let mut story = Story::new(&[running("game.exe"), running(r"other\OTHER.exe"), running(r"elsewhere\other.exe")]);
        assert_eq!((story.desk.looks, story.desk.lists), (0, 1));
        story.desk.running = Some(vec![OTHER.into(), BROWSER.into()]);
        story.pass(2500);
        assert_eq!(story.look.met(), [running(r"other\OTHER.exe")]);
        story.desk.running = Some(vec![OTHER.into(), GAME.into()]);
        story.pass(2500);
        assert_eq!(story.look.met(), [running("game.exe"), running(r"other\OTHER.exe")]);
        // When nobody can say, everything stays as it was.
        story.desk.running = None;
        story.pass(5000);
        assert_eq!(story.look.met().len(), 2);
        story.desk.running = Some(vec![]);
        story.pass(2500);
        assert!(!story.is_up());
        let lists = story.desk.lists;
        story.pass(60_000);
        assert_eq!(story.desk.lists - lists, 24);
    }

    #[test]
    fn the_lock_screen_and_the_monitors_count_as_long_as_they_last() {
        let mut story = Story::new(&[Cue::Dark, front("game.exe"), Cue::Locked]);
        story.front(program(1, GAME)).word().pass(3000);
        story.front(program(4, r"C:\Windows\SystemApps\LockApp\LockApp.exe"));
        story.look.set_locked(true, story.now, &mut story.desk);
        assert_eq!(story.look.met(), [front("game.exe"), Cue::Locked]);
        story.pass(300);
        story.look.set_dark(true);
        assert_eq!(story.look.met(), [Cue::Dark, Cue::Locked]);
        // Back at the game, and Windows doesn't say that it is in front again.
        story.pass(600_000);
        story.look.set_dark(false);
        story.look.set_locked(false, story.now, &mut story.desk);
        story.pass(100).front(program(1, GAME)).pass(1500);
        assert_eq!(story.look.met(), [front("game.exe")]);
        let look = Look::new(vec![Cue::Locked], true, Duration::ZERO, &mut Desk::default());
        assert_eq!(look.met(), [Cue::Locked], "it may be so from the beginning");
    }
}
