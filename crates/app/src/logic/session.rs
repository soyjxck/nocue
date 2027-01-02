// SPDX-License-Identifier: GPL-3.0-or-later
//! The app's side of the conversation with the service: whether it is there, what it reported last, and edits on their way.
//!
//! Nothing here waits, calls or looks at a clock. Events and the time come in, and requests to send come out of `poll`.
//! That keeps the window's thread free, and lets tests play through a whole afternoon in a moment.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use nocue_core::{
    config::{CoolingConfig, DeviceConfig, FanGroup, GeneralConfig, LightingConfig, NoCueConfig, ScreenConfig},
    ipc::{Request, Response, ServiceEvent, ServiceInfo},
    scene::Scene,
    sensor::{SensorSnapshot, ids},
    state::{CoolingStatus, SystemState},
};

use super::{advice::Situation, hardware, history::History, names::Names};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Just started. The service normally answers within a moment.
    Connecting,
    Connected,
    /// It was there a moment ago, so it is probably restarting.
    Reconnecting,
    Unreachable,
    WrongVersion,
}

/// How long a silent service gets before the app says it isn't answering.
const PATIENCE: Duration = Duration::from_secs(8);
/// Measurements arrive every second. Older than this they are not shown any more.
const FRESH_FOR: Duration = Duration::from_secs(5);
/// A service that is still waking up is asked again after this long.
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// A drag moves many times a second. Send when it pauses this long, or at least this often.
const PAUSE: Duration = Duration::from_millis(120);
const AT_LEAST_EVERY: Duration = Duration::from_millis(500);
/// Edits closer together than this are one step to undo: a whole drag, or a key held down.
pub(crate) const ONE_STEP: Duration = Duration::from_secs(1);
const MOST_STEPS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// One click: sent at once, and always a step of its own to undo.
    Click,
    /// One of many changes in a row, such as a drag.
    Drag,
}

/// Which question an answer belongs to. The number tells an answer to an old question from one to the newest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ticket {
    Info(u64),
    Config(u64),
    Save(u64),
}

/// Which draft an individual save acknowledges. One edit can affect several devices.
enum Edit {
    Cooling(u64),
    Lighting(u64),
    Screen(u64),
    Devices(u64, String),
    General(u64),
    Groups(u64),
    Scenes(u64),
    /// Which scene the user has chosen.
    Chosen,
}

/// Whose settings the pages for the lights, the screen and the speeds show and change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Whose {
    /// Of the scene that decides right now, and what is usual while none does. So whoever changes something also sees it change.
    #[default]
    Now,
    Usual,
    /// By its id, also while it isn't on.
    Scene(String),
}

/// What all pump screens show, and those that go their own way.
#[derive(Clone, PartialEq)]
struct Screens {
    common: ScreenConfig,
    own: BTreeMap<String, ScreenConfig>,
}

impl Screens {
    fn of(config: &NoCueConfig) -> Self {
        Self { common: config.screen.clone(), own: config.screens.clone() }
    }

    /// One request for each screen that differs from what is stored, and none if nothing does.
    fn requests(self, stored: &NoCueConfig) -> Vec<Request> {
        let own = changed(&self.own, &stored.screens).map(|(device_id, config)| Request::SetScreenOf { device_id, config });
        let mut requests: Vec<_> = own.collect();
        if self.common != stored.screen {
            requests.push(Request::SetScreen(self.common));
        }
        requests
    }
}

impl Section<Screens> {
    fn queue(&mut self, config: &NoCueConfig, requests: &mut VecDeque<(Edit, Request)>, now: Duration) {
        if let Some((edit, screens)) = self.take(now) {
            let wanted = screens.requests(config);
            self.expect(edit, wanted.len(), now);
            requests.extend(wanted.into_iter().map(|request| (Edit::Screen(edit), request)));
        }
    }
}

/// The entries that differ from what is stored. `None` for one that is to go.
fn changed<T: Clone + PartialEq>(new: &BTreeMap<String, T>, stored: &BTreeMap<String, T>) -> impl Iterator<Item = (String, Option<T>)> {
    let gone = stored.keys().filter(|id| !new.contains_key(*id)).map(|id| (id.clone(), None));
    gone.chain(new.iter().filter(|(id, value)| stored.get(*id) != Some(*value)).map(|(id, value)| (id.clone(), Some(value.clone()))))
}

/// What a scene has for this screen: something of its own, or what all of them show then. `None` if it leaves the screen alone.
fn shown_in<'a>(scene: &'a Scene, device: Option<&str>) -> Option<&'a ScreenConfig> {
    device.and_then(|id| scene.screens.get(id)).or(scene.screen.as_ref())
}

fn swap_picture(screen: &mut ScreenConfig, id: &str, next: &Option<String>) {
    for media in [&mut screen.media_id, &mut screen.design.background.media_id] {
        if media.as_deref() == Some(id) {
            media.clone_from(next);
        }
    }
    for slide in &mut screen.slides {
        swap_picture(&mut slide.screen, id, next);
    }
}

fn swap_in_scenes(scenes: &mut [Scene], id: &str, next: &Option<String>) {
    for scene in scenes {
        for screen in scene.screens.values_mut().chain(&mut scene.screen) {
            swap_picture(screen, id, next);
        }
    }
}

/// A scene edit may also appear on one of the pages that changes just one part of it.
#[derive(Clone, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Section,
    Device(String),
    Lights(String),
    Screen(String),
    Profile(String),
    /// Adding or removing a profile and changing scene references is one user action.
    Linked,
}

#[derive(Clone)]
struct Step<T> {
    before: T,
    scope: Scope,
    /// Ordering across sections, even if several clicks share one clock reading.
    order: u64,
}

#[derive(PartialEq, Eq)]
enum SliderPage {
    Lighting,
    Screen(Option<String>),
}

struct Slider {
    page: SliderPage,
    scene: Option<String>,
    last: Duration,
}

/// One part of the settings. A change shows at once as a draft, is sent when the dragging pauses, and is then replaced by what the
/// service stored.
struct Section<T> {
    draft: Option<T>,
    /// Counts edits. While an older one is being answered, a newer one stays on show.
    edits: u64,
    on_its_way: Option<u64>,
    /// How many answers are still missing, and whether one of them was no. One edit can take several requests.
    answers: usize,
    is_refused: bool,
    waiting_since: Duration,
    last_edit: Duration,
    hurry: bool,
    is_drag: bool,
    // A save and a later click can overlap. Share the snapshots between the three lists.
    undo: Vec<Arc<Step<T>>>,
    sent: Vec<Arc<Step<T>>>,
    accepted: Vec<Arc<Step<T>>>,
}

impl<T> Default for Section<T> {
    fn default() -> Self {
        Self {
            draft: None,
            edits: 0,
            on_its_way: None,
            answers: 0,
            is_refused: false,
            waiting_since: Duration::ZERO,
            last_edit: Duration::ZERO,
            hurry: false,
            is_drag: false,
            undo: Vec::new(),
            sent: Vec::new(),
            accepted: Vec::new(),
        }
    }
}

impl<T: Clone + PartialEq> Section<T> {
    fn change(&mut self, stored: &T, pace: Pace, now: Duration, change: impl FnOnce(&mut T)) {
        let mut after = self.draft.as_ref().unwrap_or(stored).clone();
        change(&mut after);
        self.record(stored, after, pace, now, Scope::Section, 0);
    }

    fn record(&mut self, stored: &T, after: T, pace: Pace, now: Duration, scope: Scope, order: u64) {
        let before = self.draft.as_ref().unwrap_or(stored);
        if &after == before {
            return;
        }
        if pace == Pace::Click
            || !self.is_drag
            || now.saturating_sub(self.last_edit) > ONE_STEP
            || self.undo.last().is_none_or(|step| step.scope != scope)
        {
            if self.undo.len() == MOST_STEPS {
                self.undo.remove(0);
            }
            self.undo.push(Arc::new(Step { before: before.clone(), scope, order }));
        }
        self.is_drag = pace == Pace::Drag;
        self.show(after, pace, now);
    }

    fn step_back(&mut self, now: Duration) {
        if let Some(step) = self.undo.pop() {
            self.is_drag = false;
            self.show(Arc::unwrap_or_clone(step).before, Pace::Click, now);
        }
    }

    fn clear_history(&mut self) {
        self.is_drag = false;
        self.undo.clear();
        self.sent.clear();
        self.accepted.clear();
    }

    /// If only one half was saved, allow undo of the change that actually reached the service.
    fn unlink_missing<U>(&mut self, other: &Section<U>) {
        for step in self.undo.iter_mut().chain(&mut self.accepted) {
            if step.scope == Scope::Linked && !other.undo.iter().any(|s| s.order == step.order) {
                Arc::make_mut(step).scope = Scope::Section;
            }
        }
    }

    /// Apply a change from outside the editor to the pending draft and every undo checkpoint.
    fn update_all(&mut self, mut update: impl FnMut(&mut T)) {
        if let Some(draft) = &mut self.draft {
            update(draft);
        }
        for step in self.undo.iter_mut().chain(&mut self.sent).chain(&mut self.accepted) {
            update(&mut Arc::make_mut(step).before);
        }
    }

    fn show(&mut self, draft: T, pace: Pace, now: Duration) {
        if self.draft.is_none() || self.on_its_way == Some(self.edits) {
            self.waiting_since = now;
        }
        self.draft = Some(draft);
        self.edits += 1;
        self.last_edit = now;
        self.hurry |= pace == Pace::Click;
    }

    fn hurry(&mut self) {
        self.hurry |= self.draft.is_some();
    }

    fn due(&self) -> Option<Duration> {
        if self.draft.is_none() || self.on_its_way.is_some() {
            return None;
        }
        Some(if self.hurry { Duration::ZERO } else { (self.last_edit + PAUSE).min(self.waiting_since + AT_LEAST_EVERY) })
    }

    fn take(&mut self, now: Duration) -> Option<(u64, T)> {
        if self.due()? > now {
            return None;
        }
        self.hurry = false;
        self.on_its_way = Some(self.edits);
        self.sent.clone_from(&self.undo);
        self.answers = 1;
        self.is_refused = false;
        Some((self.edits, self.draft.clone()?))
    }

    /// How many answers this edit will get. Without any, it is already done.
    fn expect(&mut self, edit: u64, answers: usize, now: Duration) {
        self.answers = answers;
        if answers == 0 {
            self.answered(edit, false, now);
        }
    }

    fn answered(&mut self, edit: u64, refused: bool, now: Duration) {
        if self.on_its_way != Some(edit) {
            return;
        }
        self.is_refused |= refused;
        self.answers = self.answers.saturating_sub(1);
        if self.answers > 0 {
            return;
        }
        let refused = self.is_refused;
        self.on_its_way = None;
        if refused {
            self.sent.clear();
        } else {
            self.accepted = std::mem::take(&mut self.sent);
        }
        if self.edits != edit {
            self.waiting_since = now;
            return;
        }
        self.draft = None;
        // Also restore an undo step that was popped for a refused save.
        if refused {
            self.undo.clone_from(&self.accepted);
            self.is_drag = false;
        }
    }
}

pub struct Session {
    link: Link,
    transferring: bool,
    /// All writes return full settings snapshots. Only one can be in flight, otherwise a
    /// late answer can undo a newer one on screen or select a scene before it exists.
    saving: Option<Edit>,
    save_id: u64,
    queued: VecDeque<(Edit, Request)>,
    info: Option<ServiceInfo>,
    config: Option<Arc<NoCueConfig>>,
    state: Option<Arc<SystemState>>,
    /// The last report that said what is plugged in.
    hardware: Option<Arc<SystemState>>,
    /// The values of `state` once more, in the form the engine and the screen want them.
    readings: SensorSnapshot,
    pub history: History,
    cooling: Section<CoolingConfig>,
    lighting: Section<LightingConfig>,
    screens: Section<Screens>,
    devices: Section<BTreeMap<String, DeviceConfig>>,
    general: Section<GeneralConfig>,
    groups: Section<Vec<FanGroup>>,
    scenes: Section<Vec<Scene>>,
    scenes_wait_for_cooling: bool,
    /// Only explicit deletions made with healthy settings can retire a key layer.
    deleted_scenes: BTreeSet<String>,
    cleaning_keys: bool,
    order: u64,
    /// A slider stays with the scene (or usual settings) at the start of the drag.
    slider: Option<Slider>,
    whose: Whose,
    /// Choices of a scene that haven't been sent yet.
    choices: Vec<Option<String>>,
    /// The connection the greeting belongs to. An answer that comes after a reconnect is about the past.
    greeting: u64,
    ask_info_at: Option<Duration>,
    ask_config_at: Option<Duration>,
    give_up_at: Option<Duration>,
    refusals: Vec<String>,
}

macro_rules! section {
    ($get:ident, $change:ident, $field:ident, $type:ty) => {
        /// What to show: an edit still on its way, otherwise what the service last stored. `None` until it has answered once.
        pub fn $get(&self) -> Option<&$type> {
            self.$field.draft.as_ref().or(self.config.as_ref().map(|c| &c.$field))
        }
        pub fn $change(&mut self, pace: Pace, now: Duration, change: impl FnOnce(&mut $type)) {
            if let Some(config) = self.config.as_ref().filter(|_| self.can_change()) {
                self.$field.change(&config.$field, pace, now, change);
            }
        }
    };
}

macro_rules! undo {
    ($can_undo:ident, $undo:ident, $field:ident) => {
        pub fn $can_undo(&self) -> bool {
            self.can_change() && !self.$field.undo.is_empty()
        }
        pub fn $undo(&mut self, now: Duration) {
            if self.can_change() {
                self.$field.step_back(now);
            }
        }
    };
}

impl Session {
    pub fn new(now: Duration) -> Self {
        Self {
            link: Link::Connecting,
            transferring: false,
            saving: None,
            save_id: 0,
            queued: VecDeque::new(),
            info: None,
            config: None,
            state: None,
            hardware: None,
            readings: SensorSnapshot::default(),
            history: History::default(),
            cooling: Section::default(),
            lighting: Section::default(),
            screens: Section::default(),
            devices: Section::default(),
            general: Section::default(),
            groups: Section::default(),
            scenes: Section::default(),
            scenes_wait_for_cooling: false,
            deleted_scenes: BTreeSet::new(),
            cleaning_keys: false,
            order: 0,
            slider: None,
            whose: Whose::Now,
            choices: Vec::new(),
            greeting: 0,
            ask_info_at: None,
            ask_config_at: None,
            give_up_at: Some(now + PATIENCE),
            refusals: Vec::new(),
        }
    }

    section!(usual_lighting, change_usual_lighting, lighting, LightingConfig);
    section!(general, change_general, general, GeneralConfig);
    undo!(can_undo_usual_lighting, undo_usual_lighting, lighting);
    undo!(can_undo_usual_screen, undo_usual_screen, screens);
    undo!(can_undo_groups, undo_groups, groups);

    pub fn cooling(&self) -> Option<&CoolingConfig> {
        self.cooling.draft.as_ref().or_else(|| self.stored().map(|c| &c.cooling))
    }

    pub fn change_cooling(&mut self, pace: Pace, now: Duration, change: impl FnOnce(&mut CoolingConfig)) {
        let Some(config) = self.config.as_ref().filter(|_| self.can_change()) else { return };
        let mut cooling = self.cooling.draft.as_ref().unwrap_or(&config.cooling).clone();
        change(&mut cooling);
        self.order += 1;
        self.cooling.record(&config.cooling, cooling, pace, now, Scope::Section, self.order);
    }

    /// Edits that create or remove a profile can also reassign several scenes. Keep both
    /// halves together, with cooling saved first so restored references resolve.
    pub fn change_profiles(&mut self, now: Duration, change: impl FnOnce(&mut CoolingConfig, &mut [Scene])) {
        let Some(config) = self.config.as_ref().filter(|_| self.can_change()) else { return };
        let before = self.cooling.draft.as_ref().unwrap_or(&config.cooling);
        let (mut cooling, mut scenes) = (before.clone(), self.scenes().to_vec());
        change(&mut cooling, &mut scenes);
        if &cooling == before {
            return;
        }
        self.order += 1;
        let linked = scenes != self.scenes();
        let scope = if linked { Scope::Linked } else { Scope::Section };
        self.cooling.record(&config.cooling, cooling, Pace::Click, now, scope, self.order);
        if linked {
            self.scenes_wait_for_cooling = true;
            self.scenes.record(&config.scenes, scenes, Pace::Click, now, Scope::Linked, self.order);
        }
    }

    fn linked_step(&self) -> bool {
        self.cooling
            .undo
            .last()
            .zip(self.scenes.undo.last())
            .is_some_and(|(c, s)| c.scope == Scope::Linked && s.scope == Scope::Linked && c.order == s.order)
    }

    fn profile_step(&self) -> bool {
        let Some(scene) = self.profile_scene() else { return false };
        self.scenes.undo.last().is_some_and(|s| {
            matches!(&s.scope, Scope::Profile(id) if *id == scene.id) && self.cooling.undo.last().is_none_or(|c| c.order < s.order)
        })
    }

    pub fn can_undo_cooling(&self) -> bool {
        self.can_change()
            && (self.profile_step() || self.cooling.undo.last().is_some_and(|c| c.scope != Scope::Linked || self.linked_step()))
    }

    pub fn undo_cooling(&mut self, now: Duration) {
        if !self.can_undo_cooling() {
            return;
        }
        if self.profile_step() {
            self.scenes.step_back(now);
            return;
        }
        if self.linked_step() {
            self.scenes_wait_for_cooling = true;
            self.scenes.step_back(now);
        }
        self.cooling.step_back(now);
    }

    pub fn can_undo_scenes(&self) -> bool {
        self.can_change() && self.scenes.undo.last().is_some_and(|s| s.scope != Scope::Linked || self.linked_step())
    }

    pub fn undo_scenes(&mut self, now: Duration) {
        if self.can_undo_scenes() {
            self.slider = None;
            if self.linked_step() {
                self.scenes_wait_for_cooling = true;
                self.cooling.step_back(now);
            }
            self.scenes.step_back(now);
        }
    }

    // Where the fans are

    /// In the order in which the user wants to see them.
    pub fn groups(&self) -> &[FanGroup] {
        self.groups.draft.as_deref().or(self.config.as_ref().map(|c| &c.groups[..])).unwrap_or_default()
    }

    pub fn change_groups(&mut self, pace: Pace, now: Duration, change: impl FnOnce(&mut Vec<FanGroup>)) {
        if let Some(config) = self.config.as_ref().filter(|_| self.can_change()) {
            self.groups.change(&config.groups, pace, now, change);
        }
    }

    // Scenes

    /// In their order: the further down, the more it has to say.
    pub fn scenes(&self) -> &[Scene] {
        self.scenes.draft.as_deref().or(self.config.as_ref().map(|c| &c.scenes[..])).unwrap_or_default()
    }

    pub fn scene(&self, id: &str) -> Option<&Scene> {
        self.scenes().iter().find(|scene| scene.id == id)
    }

    fn settings_healthy(&self) -> bool {
        self.can_change() && self.state().is_some_and(|s| !s.alerts.iter().any(|alert| alert.code.starts_with("config-")))
    }

    pub fn delete_scene(&mut self, id: &str, now: Duration) {
        if self.settings_healthy() && self.stored().is_some_and(|c| c.scenes.iter().any(|s| s.id == id)) {
            self.deleted_scenes.insert(id.into());
        }
        self.change_scenes(Pace::Click, now, |all| all.retain(|s| s.id != id));
    }

    pub fn expire_scene_undo(&mut self) {
        self.scenes.clear_history();
        // A linked profile change must never be undone without the scene references.
        if self.cooling.undo.iter().any(|step| step.scope == Scope::Linked) {
            self.cooling.clear_history();
        }
    }

    pub fn scene_id_reserved(&self, id: &str) -> bool {
        self.scenes.undo.iter().any(|step| step.before.iter().any(|s| s.id == id)) || self.deleted_scenes.contains(id)
    }

    /// The last write has been acknowledged and no remaining undo step could restore these scenes.
    pub fn take_retired_scenes(&mut self) -> Vec<String> {
        if self.deleted_scenes.is_empty() || !self.is_settled() || !self.settings_healthy() {
            return Vec::new();
        }
        let Some(config) = &self.config else { return Vec::new() };
        let mut retired = Vec::new();
        self.deleted_scenes.retain(|id| {
            if config.scenes.iter().any(|s| s.id == *id) {
                return false;
            }
            if self.scenes.undo.iter().any(|step| step.before.iter().any(|s| s.id == *id)) {
                return true;
            }
            retired.push(id.clone());
            false
        });
        self.cleaning_keys = !retired.is_empty();
        retired
    }

    pub fn scene_keys_finished(&mut self) {
        self.cleaning_keys = false;
    }

    /// Those that are on now, the one on top first.
    pub fn scenes_on(&self) -> impl Iterator<Item = &Scene> {
        self.state.iter().flat_map(|state| state.scenes.iter().rev()).filter_map(|id| self.scene(id))
    }

    /// The one that the user has chosen by hand.
    pub fn chosen_scene(&self) -> Option<&Scene> {
        self.scene(self.config.as_ref()?.scene.id.as_ref()?)
    }

    /// `None`: everything as usual.
    pub fn choose_scene(&mut self, id: Option<&str>) {
        if self.can_change() {
            self.choices.push(id.map(Into::into));
        }
    }

    pub fn change_scenes(&mut self, pace: Pace, now: Duration, change: impl FnOnce(&mut Vec<Scene>)) {
        if let Some(config) = self.config.as_ref().filter(|_| self.can_change()) {
            self.scenes.change(&config.scenes, pace, now, change);
        }
    }

    pub fn change_scene(&mut self, id: &str, pace: Pace, now: Duration, change: impl FnOnce(&mut Scene)) {
        let Some(config) = self.config.as_ref().filter(|_| self.can_change()) else { return };
        let Some(before) = self.scene(id) else { return };
        let mut scenes = self.scenes().to_vec();
        let Some(scene) = scenes.iter_mut().find(|s| s.id == id) else { return };
        change(scene);
        let scope = if before.profile_id != scene.profile_id {
            Scope::Profile(id.into())
        } else if before.lighting != scene.lighting {
            Scope::Lights(id.into())
        } else if before.screen != scene.screen || before.screens != scene.screens {
            Scope::Screen(id.into())
        } else {
            Scope::Section
        };
        self.order += 1;
        self.scenes.record(&config.scenes, scenes, pace, now, scope, self.order);
    }

    #[cfg(windows)]
    pub fn whose(&self) -> &Whose {
        &self.whose
    }

    pub fn set_whose(&mut self, whose: Whose) {
        self.slider = None;
        self.whose = whose;
    }

    fn slider_scene(&mut self, page: SliderPage, pace: Pace, now: Duration) -> Option<String> {
        if pace == Pace::Drag
            && let Some(slider) = &mut self.slider
            && slider.page == page
            && now.saturating_sub(slider.last) <= ONE_STEP
        {
            slider.last = now;
            return slider.scene.clone();
        }
        let scene = match page {
            SliderPage::Lighting => self.lighting_scene(),
            SliderPage::Screen(_) => self.screen_scene(),
        }
        .map(|scene| scene.id.clone());
        self.slider = (pace == Pace::Drag).then(|| Slider { page, scene: scene.clone(), last: now });
        scene
    }

    /// The scene whose settings are shown and changed, if it isn't what is usual. `has`: whether a scene that is on says anything about it.
    fn scene_that(&self, has: impl Fn(&Scene) -> bool) -> Option<&Scene> {
        match &self.whose {
            Whose::Now => self.scenes_on().find(|scene| has(scene)),
            Whose::Usual => None,
            Whose::Scene(id) => self.scene(id),
        }
    }

    pub fn lighting_scene(&self) -> Option<&Scene> {
        self.scene_that(|scene| scene.lighting.is_some())
    }

    pub fn screen_scene(&self) -> Option<&Scene> {
        self.scene_that(|scene| scene.screen.is_some() || !scene.screens.is_empty())
    }

    pub fn profile_scene(&self) -> Option<&Scene> {
        self.scene_that(|scene| scene.profile_id.is_some())
    }

    // Lights

    /// Those of the scene in question, or the usual ones.
    pub fn lighting(&self) -> Option<&LightingConfig> {
        self.lighting_scene().and_then(|scene| scene.lighting.as_ref()).or_else(|| self.usual_lighting())
    }

    /// The lights as they really are now.
    pub fn lighting_now(&self) -> Option<&LightingConfig> {
        self.scenes_on().find_map(|scene| scene.lighting.as_ref()).or_else(|| self.usual_lighting())
    }

    /// A scene that had none of its own starts out with the usual ones.
    pub fn change_lighting(&mut self, pace: Pace, now: Duration, change: impl FnOnce(&mut LightingConfig)) {
        let Some(id) = self.slider_scene(SliderPage::Lighting, pace, now) else {
            return self.change_usual_lighting(pace, now, change);
        };
        let Some(usual) = self.usual_lighting().cloned() else { return };
        self.change_scene(&id, pace, now, |scene| change(scene.lighting.get_or_insert(usual)));
    }

    pub fn can_undo_lighting(&self) -> bool {
        let Some(scene) = self.lighting_scene() else { return self.can_undo_usual_lighting() };
        self.can_change() && self.scenes.undo.last().is_some_and(|step| matches!(&step.scope, Scope::Lights(id) if *id == scene.id))
    }

    pub fn undo_lighting(&mut self, now: Duration) {
        if !self.can_undo_lighting() {
            return;
        }
        self.slider = None;
        if self.lighting_scene().is_some() { self.undo_scenes(now) } else { self.undo_usual_lighting(now) }
    }

    // Screens

    /// What a screen shows in the scene in question, or usually. `None` for the settings that all others share.
    pub fn screen_of(&self, device: Option<&str>) -> Option<&ScreenConfig> {
        let of_scene = self.screen_scene().and_then(|scene| shown_in(scene, device));
        of_scene.or_else(|| self.usual_screen_of(device))
    }

    /// What it really shows now.
    pub fn screen_now(&self, device: &str) -> Option<&ScreenConfig> {
        self.scenes_on().find_map(|scene| shown_in(scene, Some(device))).or_else(|| self.usual_screen_of(Some(device)))
    }

    pub fn can_undo_screen(&self) -> bool {
        let Some(scene) = self.screen_scene() else { return self.can_undo_usual_screen() };
        self.can_change() && self.scenes.undo.last().is_some_and(|step| matches!(&step.scope, Scope::Screen(id) if *id == scene.id))
    }

    pub fn undo_screen(&mut self, now: Duration) {
        if !self.can_undo_screen() {
            return;
        }
        self.slider = None;
        if self.screen_scene().is_some() { self.undo_scenes(now) } else { self.undo_usual_screen(now) }
    }

    /// Something of its own, or what all others do.
    fn usual_screen_of(&self, device: Option<&str>) -> Option<&ScreenConfig> {
        let (common, own) = match (&self.screens.draft, &self.config) {
            (Some(draft), _) => (&draft.common, &draft.own),
            (None, Some(config)) => (&config.screen, &config.screens),
            (None, None) => return None,
        };
        Some(device.and_then(|id| own.get(id)).unwrap_or(common))
    }

    /// The devices of the screens that go their own way.
    pub fn own_screens(&self) -> impl Iterator<Item = &String> {
        self.screen_scene().map(|scene| &scene.screens).or_else(|| self.usual_screen_map()).into_iter().flat_map(BTreeMap::keys)
    }

    fn usual_screen_map(&self) -> Option<&BTreeMap<String, ScreenConfig>> {
        self.screens.draft.as_ref().map(|draft| &draft.own).or_else(|| self.stored().map(|config| &config.screens))
    }

    pub fn usual_screens(&self) -> impl Iterator<Item = &String> {
        self.usual_screen_map().into_iter().flat_map(BTreeMap::keys)
    }

    /// A screen that is changed for itself starts out with what all others show, and a scene with what is usual.
    pub fn change_screen(&mut self, device: Option<&str>, pace: Pace, now: Duration, change: impl FnOnce(&mut ScreenConfig)) {
        let scene = self.slider_scene(SliderPage::Screen(device.map(Into::into)), pace, now);
        self.change_screen_for(scene.as_deref(), device, pace, now, change);
    }

    pub fn change_screen_for(
        &mut self,
        scene: Option<&str>,
        device: Option<&str>,
        pace: Pace,
        now: Duration,
        change: impl FnOnce(&mut ScreenConfig),
    ) {
        if let Some(id) = scene {
            let Some(scene) = self.scene(id) else { return };
            let Some(before) = shown_in(scene, device).or_else(|| self.usual_screen_of(device)).cloned() else { return };
            return self.change_scene(id, pace, now, |scene| match device {
                None => change(scene.screen.get_or_insert(before)),
                Some(device) => change(scene.screens.entry(device.into()).or_insert(before)),
            });
        }
        if let Some(config) = self.config.as_ref().filter(|_| self.can_change()) {
            self.screens.change(&Screens::of(config), pace, now, |screens| match device {
                None => change(&mut screens.common),
                Some(id) => change(screens.own.entry(id.into()).or_insert_with(|| screens.common.clone())),
            });
        }
    }

    /// Back to what all others show.
    pub fn forget_screen(&mut self, device: &str, now: Duration) {
        if let Some(id) = self.screen_scene().map(|scene| scene.id.clone()) {
            return self.change_scene(&id, Pace::Click, now, |scene| {
                scene.screens.remove(device);
            });
        }
        self.forget_usual_screen(device, now);
    }

    pub fn forget_usual_screen(&mut self, device: &str, now: Duration) {
        if let Some(config) = self.config.as_ref().filter(|_| self.can_change()) {
            self.screens.change(&Screens::of(config), Pace::Click, now, |screens| {
                screens.own.remove(device);
            });
        }
    }

    /// DeleteMedia is irreversible. Replace real references, including old undo
    /// snapshots, without turning an inherited screen into a scene override.
    pub fn replace_picture(&mut self, id: &str, next: Option<String>, now: Duration) {
        let Some(config) = &self.config else { return };
        let mut screens = self.screens.draft.clone().unwrap_or_else(|| Screens::of(config));
        let mut scenes = self.scenes().to_vec();
        let replace = |screens: &mut Screens| {
            for screen in screens.own.values_mut().chain([&mut screens.common]) {
                swap_picture(screen, id, &next);
            }
        };
        replace(&mut screens);
        swap_in_scenes(&mut scenes, id, &next);
        if self.can_change() {
            if self.screens.draft.as_ref().map_or_else(|| screens != Screens::of(config), |draft| *draft != screens) {
                self.screens.show(screens, Pace::Click, now);
                // Compute the affected devices while the old references are still known.
                self.screens.queue(config, &mut self.queued, now);
            }
            if scenes != self.scenes() {
                self.scenes.show(scenes, Pace::Click, now);
            }
        }
        self.screens.update_all(replace);
        self.scenes.update_all(|scenes| swap_in_scenes(scenes, id, &next));
        // DeleteMedia already cleared the references at the service. If applying a
        // replacement fails, falling back to the stored state must also be safe.
        if let Some(config) = self.config.as_mut().map(Arc::make_mut) {
            for screen in config.screens.values_mut().chain([&mut config.screen]) {
                swap_picture(screen, id, &None);
            }
            swap_in_scenes(&mut config.scenes, id, &None);
        }
        for (_, request) in &mut self.queued {
            match request {
                Request::SetScreen(s) | Request::SetScreenOf { config: Some(s), .. } => swap_picture(s, id, &next),
                Request::SetScenes(scenes) => swap_in_scenes(scenes, id, &next),
                _ => {}
            }
        }
    }

    /// What the user has set for single devices.
    pub fn devices(&self) -> Option<&BTreeMap<String, DeviceConfig>> {
        self.devices.draft.as_ref().or(self.config.as_ref().map(|config| &config.devices))
    }

    pub fn change_device(&mut self, device: &str, pace: Pace, now: Duration, change: impl FnOnce(&mut DeviceConfig)) {
        if let Some(config) = self.config.as_ref().filter(|_| self.can_change()) {
            let mut devices = self.devices.draft.as_ref().unwrap_or(&config.devices).clone();
            let entry = devices.entry(device.into()).or_default();
            change(entry);
            if *entry == DeviceConfig::default() {
                devices.remove(device);
            }
            self.devices.record(&config.devices, devices, pace, now, Scope::Device(device.into()), 0);
        }
    }

    pub fn can_undo_device(&self, id: &str) -> bool {
        self.can_change() && self.devices.undo.last().is_some_and(|step| matches!(&step.scope, Scope::Device(device) if device == id))
    }

    pub fn can_undo_devices(&self) -> bool {
        self.can_change() && !self.devices.undo.is_empty()
    }

    pub fn undo_devices(&mut self, now: Duration) {
        if !self.can_undo_devices() {
            return;
        }
        let Some(step) = self.devices.undo.pop() else { return };
        let Scope::Device(id) = &step.scope else { return };
        let Some(mut devices) = self.devices().cloned() else { return };
        match step.before.get(id) {
            Some(old) => devices.insert(id.clone(), old.clone()),
            None => devices.remove(id),
        };
        self.devices.is_drag = false;
        self.devices.show(devices, Pace::Click, now);
    }

    pub fn names(&self) -> Names<'_> {
        Names { own: self.devices(), hardware: self.hardware() }
    }

    pub fn situation(&self) -> Situation<'_> {
        Situation { link: self.link, state: self.state(), cooling: self.cooling(), names: self.names(), fahrenheit: self.fahrenheit() }
    }

    pub fn link(&self) -> Link {
        self.link
    }

    /// Identifies the service connection a background request belongs to.
    pub fn connection(&self) -> u64 {
        self.greeting
    }

    pub fn info(&self) -> Option<&ServiceInfo> {
        self.info.as_ref()
    }

    /// Exactly what the service last stored.
    pub fn stored(&self) -> Option<&NoCueConfig> {
        self.config.as_deref()
    }

    pub fn snapshot(&self) -> Option<Arc<NoCueConfig>> {
        self.config.clone()
    }

    /// `None` when there is nothing recent enough to trust.
    pub fn state(&self) -> Option<&SystemState> {
        self.state.as_deref()
    }

    /// What was plugged in when somebody last knew. It stays while the service restarts, and while everything is left to iCUE.
    pub fn hardware(&self) -> Option<&SystemState> {
        self.hardware.as_deref()
    }

    /// The same with the time it came.
    pub fn report(&self) -> Option<(Duration, &SystemState)> {
        self.state().map(|state| (self.readings.at, state))
    }

    /// The warmest coolant, which is the one closest to its limit.
    pub fn coolant(&self) -> Option<f64> {
        let state = self.state()?;
        let sensor = hardware::warmest(state, None).map_or(ids::COOLANT.into(), hardware::coolant_id);
        state.values.get(&sensor).copied()
    }

    /// Empty when there is nothing recent enough to trust.
    pub fn readings(&self) -> &SensorSnapshot {
        &self.readings
    }

    /// Editing makes no sense while nobody is there to store it.
    pub fn can_change(&self) -> bool {
        self.link == Link::Connected && !self.transferring
    }

    pub fn begin_transfer(&mut self) {
        self.transferring = true;
    }

    fn reset_edits(&mut self) {
        self.cooling = Section::default();
        self.lighting = Section::default();
        self.screens = Section::default();
        self.devices = Section::default();
        self.general = Section::default();
        self.groups = Section::default();
        self.scenes = Section::default();
        self.scenes_wait_for_cooling = false;
        self.deleted_scenes.clear();
        self.slider = None;
        self.choices.clear();
        self.queued.clear();
        self.saving = None;
    }

    /// Old undo entries and pending replies must not reintroduce settings from before a restore.
    pub fn end_transfer(&mut self, restored: bool, now: Duration) {
        self.transferring = false;
        if restored {
            self.reset_edits();
            self.whose = Whose::Now;
            if self.link == Link::Connected {
                self.greeting += 1;
                self.link = Link::Reconnecting;
                self.ask_config_at = Some(now);
                self.give_up_at = Some(now + PATIENCE);
            }
        }
    }

    pub fn fahrenheit(&self) -> bool {
        self.general().is_some_and(|g| g.fahrenheit)
    }

    /// Changes the service refused since the last call. Written for the user.
    pub fn take_refusals(&mut self) -> Vec<String> {
        std::mem::take(&mut self.refusals)
    }

    pub fn on_event(&mut self, event: ServiceEvent, now: Duration) {
        if matches!(event, ServiceEvent::Connected | ServiceEvent::Disconnected | ServiceEvent::VersionMismatch) {
            self.greeting += 1;
            self.ask_info_at = None;
            self.ask_config_at = None;
            if !self.is_settled() {
                // Never replay a draft against a replacement service or a different configuration.
                self.reset_edits();
                self.refusals.push("The service connection changed before saving finished. Check your settings after reconnecting.".into());
            }
        }
        match event {
            ServiceEvent::Connected => {
                self.ask_info_at = Some(now);
                self.ask_config_at = Some(now);
                self.give_up_at = Some(now + PATIENCE);
                if matches!(self.link, Link::Connected | Link::WrongVersion) {
                    self.link = Link::Reconnecting;
                }
            }
            ServiceEvent::Disconnected => {
                if matches!(self.link, Link::Connected | Link::WrongVersion) {
                    self.link = Link::Reconnecting;
                }
                if self.link != Link::Unreachable {
                    self.give_up_at.get_or_insert(now + PATIENCE);
                }
            }
            ServiceEvent::VersionMismatch => {
                self.link = Link::WrongVersion;
                self.forget_state();
                self.give_up_at = None;
            }
            ServiceEvent::State(state) if self.link != Link::WrongVersion => {
                let state = hardware::complete(state);
                self.history.add(now, &state.values);
                self.readings = SensorSnapshot { at: now, values: state.values.clone() };
                if state.cooling != CoolingStatus::Blocked {
                    self.hardware = Some(state.clone());
                }
                self.state = Some(state);
            }
            ServiceEvent::Config(config) if self.link != Link::WrongVersion => self.receive(config),
            // Keys have nothing to do with the settings. `App::on_event` takes them.
            ServiceEvent::State(_) | ServiceEvent::Config(_) | ServiceEvent::Key(_) => {}
        }
    }

    /// A reconnect, another client's push, and even the full reply to an unrelated
    /// save may contain changes made outside this window. Don't undo those changes.
    fn receive(&mut self, config: Arc<NoCueConfig>) {
        let Some(old) = self.config.replace(config.clone()) else { return };
        let saving = self.saving.as_ref();
        if old.cooling != config.cooling && !matches!(saving, Some(Edit::Cooling(_))) {
            if old.cooling.profiles != config.cooling.profiles {
                self.cooling.clear_history();
            }
            let rebase = |c: &mut CoolingConfig| {
                if old.cooling.active_profile_id != config.cooling.active_profile_id {
                    c.active_profile_id.clone_from(&config.cooling.active_profile_id);
                }
                if old.cooling.critical_coolant != config.cooling.critical_coolant {
                    c.critical_coolant = config.cooling.critical_coolant;
                }
                if old.cooling.profiles != config.cooling.profiles {
                    c.profiles.clone_from(&config.cooling.profiles);
                }
            };
            self.cooling.update_all(rebase);
            self.cooling.is_drag = false;
            for (_, request) in &mut self.queued {
                if let Request::SetCooling(c) = request {
                    rebase(c);
                }
            }
        }
        if old.lighting != config.lighting && !matches!(saving, Some(Edit::Lighting(_))) {
            self.lighting.clear_history();
            // While an edit is pending, leave its own field alone.
            let rebase = |l: &mut LightingConfig| {
                if l.enabled == old.lighting.enabled {
                    l.enabled = config.lighting.enabled;
                }
                if l.brightness == old.lighting.brightness {
                    l.brightness = config.lighting.brightness;
                }
                if l.effect == old.lighting.effect {
                    l.effect.clone_from(&config.lighting.effect);
                }
                if l.zone_overrides == old.lighting.zone_overrides {
                    l.zone_overrides.clone_from(&config.lighting.zone_overrides);
                }
            };
            self.lighting.update_all(rebase);
            for (_, request) in &mut self.queued {
                if let Request::SetLighting(l) = request {
                    rebase(l);
                }
            }
        }
        if (old.screens != config.screens || old.screen != config.screen) && !matches!(saving, Some(Edit::Screen(_))) {
            self.screens.clear_history();
        }
        // Removing a profile also clears its links in the service's cooling reply.
        let saving_scenes =
            matches!(saving, Some(Edit::Scenes(_))) || (matches!(saving, Some(Edit::Cooling(_))) && self.scenes_wait_for_cooling);
        if old.scenes != config.scenes && !saving_scenes {
            self.scenes.clear_history();
        }
        if old.groups != config.groups && !matches!(saving, Some(Edit::Groups(_))) {
            self.groups.clear_history();
        }
        if old.general != config.general && !matches!(saving, Some(Edit::General(_))) {
            self.general.clear_history();
        }
        for (id, entry) in changed(&config.devices, &old.devices) {
            if matches!(saving, Some(Edit::Devices(_, device)) if device == &id) {
                continue;
            }
            let devices = &mut self.devices;
            for history in [&mut devices.undo, &mut devices.sent, &mut devices.accepted] {
                history.retain(|step| !matches!(&step.scope, Scope::Device(device) if *device == id));
            }
            if let Some(draft) = &mut devices.draft {
                match &entry {
                    Some(value) => draft.insert(id.clone(), value.clone()),
                    None => draft.remove(&id),
                };
            }
            for (_, request) in &mut self.queued {
                if let Request::SetDevice { device_id, config } = request
                    && *device_id == id
                {
                    config.clone_from(&entry);
                }
            }
        }
    }

    fn forget_state(&mut self) {
        self.state = None;
        self.readings.values.clear();
    }

    /// Sends the cooling settings once more as they are, so that the service writes its file anew.
    pub fn save_again(&mut self, now: Duration) {
        if let Some(cooling) = self.cooling().filter(|_| self.can_change()).cloned() {
            self.cooling.show(cooling, Pace::Click, now);
        }
    }

    /// Everything that is still held back goes out with the next `poll`.
    pub fn hurry(&mut self) {
        self.cooling.hurry();
        self.lighting.hurry();
        self.screens.hurry();
        self.devices.hurry();
        self.general.hurry();
        self.groups.hurry();
        self.scenes.hurry();
    }

    /// True when every change has been answered.
    pub fn is_settled(&self) -> bool {
        !self.cleaning_keys
            && self.cooling.draft.is_none()
            && self.lighting.draft.is_none()
            && self.screens.draft.is_none()
            && self.devices.draft.is_none()
            && self.general.draft.is_none()
            && self.groups.draft.is_none()
            && self.scenes.draft.is_none()
            && self.choices.is_empty()
            && self.queued.is_empty()
            && self.saving.is_none()
    }

    /// True when every change to the cooling settings has been answered.
    pub fn is_cooling_settled(&self) -> bool {
        self.cooling.draft.is_none()
    }

    /// Everything that has to be asked or sent by now.
    pub fn poll(&mut self, now: Duration) -> Vec<(Ticket, Request)> {
        if self.give_up_at.is_some_and(|at| at <= now) {
            self.give_up_at = None;
            self.link = Link::Unreachable;
        }
        if self.state.is_some() && now.saturating_sub(self.readings.at) >= FRESH_FOR {
            self.forget_state();
        }
        let mut requests = Vec::new();
        if self.ask_info_at.is_some_and(|at| at <= now) {
            self.ask_info_at = None;
            requests.push((Ticket::Info(self.greeting), Request::Info));
        }
        if self.ask_config_at.is_some_and(|at| at <= now) {
            self.ask_config_at = None;
            requests.push((Ticket::Config(self.greeting), Request::Config));
        }
        if self.can_change() && self.saving.is_none() {
            if self.queued.is_empty() {
                self.queue_edits(now);
            }
            if let Some((edit, request)) = self.queued.pop_front() {
                self.save_id += 1;
                self.saving = Some(edit);
                requests.push((Ticket::Save(self.save_id), request));
            }
        }
        requests
    }

    /// Build a batch from all due sections before accepting another batch of slider edits.
    /// Removed groups would invalidate their rules, so acknowledge membership first.
    fn queue_edits(&mut self, now: Duration) {
        let requests = &mut self.queued;
        requests.extend(self.groups.take(now).map(|(edit, v)| (Edit::Groups(edit), Request::SetGroups(v))));
        if self.groups.draft.is_none() {
            requests.extend(self.cooling.take(now).map(|(edit, v)| (Edit::Cooling(edit), Request::SetCooling(v))));
        }
        requests.extend(self.lighting.take(now).map(|(edit, v)| (Edit::Lighting(edit), Request::SetLighting(v))));
        if let Some(config) = &self.config {
            self.screens.queue(config, requests, now);
        }
        if let (Some((edit, devices)), Some(config)) = (self.devices.take(now), &self.config) {
            let wanted: Vec<_> = changed(&devices, &config.devices).collect();
            self.devices.expect(edit, wanted.len(), now);
            requests.extend(
                wanted
                    .into_iter()
                    .map(|(device_id, config)| (Edit::Devices(edit, device_id.clone()), Request::SetDevice { device_id, config })),
            );
        }
        requests.extend(self.general.take(now).map(|(edit, v)| (Edit::General(edit), Request::SetGeneral(v))));
        if !self.scenes_wait_for_cooling {
            requests.extend(self.scenes.take(now).map(|(edit, v)| (Edit::Scenes(edit), Request::SetScenes(v))));
        }
        if self.scenes.draft.is_none() {
            requests.extend(self.choices.drain(..).map(|id| (Edit::Chosen, Request::ChooseScene(id))));
        }
    }

    /// An outstanding answer wakes the app itself. Polling an overdue edit while we wait would spin.
    fn next_save(&self) -> Option<Duration> {
        if self.saving.is_some() || !self.can_change() {
            return None;
        }
        if !self.queued.is_empty() || (!self.choices.is_empty() && self.scenes.draft.is_none()) {
            return Some(Duration::ZERO);
        }
        [
            self.cooling.due().filter(|_| self.groups.draft.is_none()),
            self.lighting.due(),
            self.screens.due(),
            self.devices.due(),
            self.general.due(),
            self.groups.due(),
            self.scenes.due().filter(|_| !self.scenes_wait_for_cooling),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// When `poll` has something to do next, if nothing else happens before.
    pub fn next_wake(&self) -> Option<Duration> {
        [self.give_up_at, self.state.as_ref().map(|_| self.readings.at + FRESH_FOR), self.ask_info_at, self.ask_config_at, self.next_save()]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn on_answer(&mut self, ticket: Ticket, answer: Result<Response, String>, now: Duration) {
        match ticket {
            Ticket::Info(greeting) if greeting == self.greeting => match answer {
                Ok(Response::Info(info)) => self.info = Some(info),
                _ => self.ask_info_at = Some(now + ASK_AGAIN),
            },
            Ticket::Config(greeting) if greeting == self.greeting => match answer {
                Ok(Response::Config(config)) => {
                    self.receive(Arc::new(config));
                    self.link = Link::Connected;
                    self.give_up_at = None;
                }
                _ => self.ask_config_at = Some(now + ASK_AGAIN),
            },
            Ticket::Save(id) if id == self.save_id => {
                if self.saving.is_none() {
                    return;
                }
                let refusal = self.store(answer);
                let Some(edit) = self.saving.take() else { return };
                let refused = refusal.is_some();
                self.refusals.extend(refusal);
                match edit {
                    Edit::Cooling(i) => {
                        self.cooling.answered(i, refused, now);
                        if self.scenes_wait_for_cooling && self.cooling.draft.is_none() {
                            self.scenes_wait_for_cooling = false;
                            if refused {
                                // The dependent scenes may refer to a profile that was never created.
                                self.scenes.draft = None;
                                self.scenes.undo.clone_from(&self.scenes.accepted);
                                self.scenes.is_drag = false;
                                self.scenes.hurry = false;
                            } else if self.config.as_ref().is_some_and(|c| self.scenes.draft.as_ref() == Some(&c.scenes))
                                && let Some((edit, _)) = self.scenes.take(now)
                            {
                                // Removing a profile can already clear its references in this reply.
                                self.scenes.answered(edit, false, now);
                            }
                        }
                    }
                    Edit::Lighting(i) => self.lighting.answered(i, refused, now),
                    Edit::Screen(i) => self.screens.answered(i, refused, now),
                    Edit::Devices(i, _) => self.devices.answered(i, refused, now),
                    Edit::General(i) => self.general.answered(i, refused, now),
                    Edit::Groups(i) => self.groups.answered(i, refused, now),
                    Edit::Scenes(i) => {
                        self.scenes.answered(i, refused, now);
                        if refused && self.scenes.draft.is_none() {
                            self.cooling.unlink_missing(&self.scenes);
                            self.scenes.unlink_missing(&self.cooling);
                        }
                    }
                    Edit::Chosen => {}
                }
            }
            Ticket::Info(_) | Ticket::Config(_) | Ticket::Save(_) => {}
        }
    }

    /// Takes over the settings from an answer, or says why there are none.
    fn store(&mut self, answer: Result<Response, String>) -> Option<String> {
        let reason = match answer {
            Ok(Response::Config(config)) => {
                self.receive(Arc::new(config));
                return None;
            }
            Err(reason) => reason,
            Ok(_) => "The noCUE service gave an answer that makes no sense.".into(),
        };
        Some(format!("That change wasn't saved. {reason}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// A service that answers at once and stores what it is told, with a few habits of the real one.
    struct Bench {
        session: Session,
        now: Duration,
        stored: NoCueConfig,
        sent: Vec<Request>,
        refusal: Option<String>,
        /// Questions that are not answered yet, while `hold` is on.
        held: Vec<(Ticket, Request)>,
        hold: bool,
    }

    impl Bench {
        fn new() -> Self {
            let mut bench = Self::silent();
            bench.session.on_event(ServiceEvent::Connected, ms(0));
            bench.report();
            bench.pass(0);
            bench.sent.clear();
            bench
        }

        fn silent() -> Self {
            Self {
                session: Session::new(ms(0)),
                now: ms(0),
                stored: NoCueConfig::default(),
                sent: vec![],
                refusal: None,
                held: vec![],
                hold: false,
            }
        }

        fn report(&mut self) {
            let state = SystemState { values: [(ids::COOLANT.to_string(), 32.0)].into(), ..Default::default() };
            self.session.on_event(ServiceEvent::State(Arc::new(state)), self.now);
        }

        fn answer(&mut self, ticket: Ticket, request: Request) {
            if let Some(refusal) = self.refusal.clone().filter(|_| !matches!(request, Request::Info | Request::Config)) {
                return self.session.on_answer(ticket, Err(refusal), self.now);
            }
            let answer = match request {
                Request::Info => Response::Info(ServiceInfo { version: "0.1.0".into(), read_only: false, memory_driver_installed: true }),
                Request::SetCooling(mut c) => {
                    c.critical_coolant = c.critical_coolant.clamp(45.0, 60.0);
                    self.stored.cooling = c;
                    Response::Config(self.stored.clone())
                }
                Request::SetLighting(l) => {
                    self.stored.lighting = l;
                    Response::Config(self.stored.clone())
                }
                Request::SetGeneral(g) => {
                    self.stored.general = g;
                    Response::Config(self.stored.clone())
                }
                Request::SetScreen(s) => {
                    self.stored.screen = s;
                    Response::Config(self.stored.clone())
                }
                Request::SetScreenOf { device_id, config } => {
                    match config {
                        Some(config) => self.stored.screens.insert(device_id, config),
                        None => self.stored.screens.remove(&device_id),
                    };
                    Response::Config(self.stored.clone())
                }
                Request::SetDevice { device_id, config } => {
                    match config {
                        Some(config) => self.stored.devices.insert(device_id, config),
                        None => self.stored.devices.remove(&device_id),
                    };
                    Response::Config(self.stored.clone())
                }
                Request::SetScenes(scenes) => {
                    self.stored.scenes = scenes;
                    Response::Config(self.stored.clone())
                }
                Request::SetGroups(groups) => {
                    self.stored.groups = groups;
                    Response::Config(self.stored.clone())
                }
                Request::ChooseScene(id) => {
                    self.stored.scene.id = id;
                    Response::Config(self.stored.clone())
                }
                _ => Response::Config(self.stored.clone()),
            };
            self.session.on_answer(ticket, Ok(answer), self.now);
        }

        /// Lets time pass in small steps, and answers whatever is asked.
        fn pass(&mut self, millis: u64) {
            let end = self.now + ms(millis);
            loop {
                let requests = self.session.poll(self.now);
                let answered = !requests.is_empty() && !self.hold;
                for (ticket, request) in requests {
                    self.sent.push(request.clone());
                    if self.hold { self.held.push((ticket, request)) } else { self.answer(ticket, request) }
                }
                // Each immediate reply wakes the real UI to send the next queued request.
                if answered {
                    continue;
                }
                if self.now >= end {
                    break;
                }
                self.now = (self.now + ms(10)).min(end);
            }
        }

        fn release(&mut self) {
            self.hold = false;
            for (ticket, request) in std::mem::take(&mut self.held) {
                self.answer(ticket, request);
            }
        }

        fn drag_brightness(&mut self, to: u8) {
            self.session.change_lighting(Pace::Drag, self.now, |l| l.brightness = to);
        }

        fn brightness(&self) -> u8 {
            self.session.lighting().map_or(0, |l| l.brightness)
        }

        fn sent_brightness(&self) -> Vec<u8> {
            self.sent.iter().filter_map(|r| if let Request::SetLighting(l) = r { Some(l.brightness) } else { None }).collect()
        }
    }

    #[test]
    fn transfers_wait_for_scene_choices_block_writes_and_reset_undo_only_after_restore() {
        let mut b = Bench::new();
        b.drag_brightness(29);
        b.pass(500);
        assert!(b.session.can_undo_lighting());
        b.hold = true;
        b.session.choose_scene(None);
        b.pass(0);
        assert!(!b.session.is_settled());
        b.release();
        assert!(b.session.is_settled());
        b.sent.clear();
        b.session.begin_transfer();
        b.session.undo_lighting(b.now);
        b.drag_brightness(83);
        b.session.choose_scene(None);
        b.pass(500);
        assert!(b.sent.is_empty());
        b.session.end_transfer(false, b.now);
        assert!(b.session.can_undo_lighting());
        b.session.begin_transfer();
        b.stored.lighting.brightness = 72;
        b.session.end_transfer(true, b.now);
        assert!(!b.session.can_change());
        b.pass(0);
        assert!(b.session.can_change());
        assert!(!b.session.can_undo_lighting());
        assert_eq!(b.brightness(), 72);
    }

    #[test]
    fn a_group_reaches_the_service_before_its_curve_even_when_an_earlier_edit_is_slow() {
        let mut b = Bench::new();
        b.hold = true;
        b.session.change_cooling(Pace::Click, b.now, |c| c.active_profile_id = "quiet".into());
        b.pass(0);
        b.session.change_groups(Pace::Click, b.now, |groups| {
            groups.push(FanGroup { id: "case".into(), name: "Case fans".into(), fans: vec!["a/2".into()], ..Default::default() });
        });
        b.session.change_cooling(Pace::Click, b.now, |c| {
            c.profiles.push(nocue_core::config::CoolingProfile {
                id: "night".into(),
                groups: [("case".into(), Default::default())].into(),
                ..Default::default()
            });
        });
        b.pass(300);
        assert_eq!(b.sent.len(), 1);
        assert!(b.session.next_wake().is_none_or(|at| at > b.now));
        b.release();
        b.hold = true;
        b.pass(300);
        assert!(matches!(b.sent.as_slice(), [Request::SetCooling(_), Request::SetGroups(_)]));
        assert!(b.session.next_wake().is_none_or(|at| at > b.now));
        b.release();
        b.pass(0);
        assert!(matches!(b.sent.last(), Some(Request::SetCooling(_))));
        assert!(b.stored.cooling.profiles[0].groups.contains_key(&b.stored.groups[0].id));
        assert!(b.session.is_settled());
    }

    #[test]
    fn a_burst_of_dragging_becomes_one_call_with_the_last_value() {
        let mut b = Bench::new();
        for i in 1..=20 {
            b.drag_brightness(i);
            b.pass(20);
        }
        assert_eq!((b.brightness(), b.sent.len()), (20, 0));
        b.pass(300);
        assert_eq!(b.sent_brightness(), [20]);
    }

    #[test]
    fn a_long_drag_is_still_felt_about_twice_a_second() {
        let mut b = Bench::new();
        for i in 0..100 {
            b.drag_brightness(i);
            b.pass(20);
        }
        assert!((2..=5).contains(&b.sent.len()), "{}", b.sent.len());
    }

    #[test]
    fn a_click_is_sent_at_once() {
        let mut b = Bench::new();
        b.session.change_cooling(Pace::Click, b.now, |c| c.active_profile_id = "quiet".into());
        assert!(b.session.next_wake().is_some_and(|at| at <= b.now));
        b.pass(0);
        assert_eq!((b.sent.len(), b.session.stored().map(|c| c.cooling.active_profile_id.as_str())), (1, Some("quiet")));
    }

    #[test]
    fn shows_what_the_service_stored_and_not_what_was_asked() {
        let mut b = Bench::new();
        b.session.change_cooling(Pace::Drag, b.now, |c| c.critical_coolant = 90.0);
        assert_eq!(b.session.cooling().map(|c| c.critical_coolant), Some(90.0));
        b.pass(300);
        assert_eq!(b.session.cooling().map(|c| c.critical_coolant), Some(60.0));
    }

    #[test]
    fn a_refused_change_goes_back_says_why_and_leaves_nothing_to_undo() {
        let mut b = Bench::new();
        b.refusal = Some("No room.".into());
        b.drag_brightness(5);
        b.pass(300);
        assert_eq!(b.brightness(), 100);
        assert_eq!(b.session.take_refusals(), ["That change wasn't saved. No room."]);
        assert!(b.session.take_refusals().is_empty() && !b.session.can_undo_lighting());
        b.refusal = None;
        b.drag_brightness(15);
        b.pass(300);
        b.session.undo_lighting(b.now);
        assert_eq!(b.brightness(), 100, "a refused drag cannot swallow the next undo step");
    }

    #[test]
    fn two_refused_clicks_leave_no_undo_and_a_refused_undo_keeps_its_step() {
        let mut b = Bench::new();
        b.hold = true;
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 10);
        b.pass(0);
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 20);
        b.refusal = Some("No.".into());
        b.release();
        b.pass(0);
        assert_eq!(b.session.take_refusals().len(), 2);
        assert_eq!(b.brightness(), 100);
        assert!(!b.session.can_undo_lighting());

        b.refusal = None;
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 30);
        b.pass(0);
        b.refusal = Some("No.".into());
        b.session.undo_lighting(b.now);
        b.pass(0);
        assert!(b.session.can_undo_lighting());
        assert_eq!(b.brightness(), 30);
        b.refusal = None;
        b.session.undo_lighting(b.now);
        b.pass(0);
        assert_eq!(b.brightness(), 100);
    }

    #[test]
    fn a_later_refusal_keeps_only_the_steps_in_the_first_accepted_save() {
        let mut b = Bench::new();
        b.hold = true;
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 10);
        b.pass(0);
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 20);
        b.release();
        b.refusal = Some("No.".into());
        b.pass(0);
        assert_eq!(b.brightness(), 10);
        b.refusal = None;
        b.session.undo_lighting(b.now);
        b.pass(0);
        assert_eq!(b.brightness(), 100);
        assert!(!b.session.can_undo_lighting());
    }

    #[test]
    fn undo_respects_an_external_profile_choice_and_a_reconnect() {
        let mut b = Bench::new();
        b.session.change_cooling(Pace::Click, b.now, |c| c.critical_coolant = 48.0);
        b.drag_brightness(60);
        b.pass(300);
        b.stored.cooling.active_profile_id = "max".into();
        b.session.on_event(ServiceEvent::Config(Arc::new(b.stored.clone())), b.now);
        b.session.undo_cooling(b.now);
        b.pass(0);
        assert_eq!(b.stored.cooling.active_profile_id, "max");
        assert_eq!(b.stored.cooling.critical_coolant, CoolingConfig::default().critical_coolant);
        assert!(b.session.can_undo_lighting());
        b.session.on_event(ServiceEvent::Disconnected, b.now);
        b.stored.lighting.enabled = false;
        b.session.on_event(ServiceEvent::Connected, b.now);
        b.pass(0);
        b.session.undo_lighting(b.now);
        b.pass(0);
        assert!(!b.stored.lighting.enabled && !b.session.can_undo_lighting());
    }

    #[test]
    fn device_drafts_and_undo_preserve_other_devices_live_changes() {
        let mut b = Bench::new();
        b.session.change_device("cooler", Pace::Click, b.now, |d| d.control = Some(false));
        b.pass(0);
        b.session.change_device("keyboard", Pace::Drag, b.now, |d| d.name = Some("Desk".into()));
        b.stored.devices.entry("mouse".into()).or_default().name = Some("Gaming".into());
        b.session.on_event(ServiceEvent::Config(Arc::new(b.stored.clone())), b.now);
        b.pass(300);
        assert_eq!(b.stored.devices["mouse"].name.as_deref(), Some("Gaming"));
        assert!(b.session.can_undo_device("keyboard") && !b.session.can_undo_device("cooler"));
        b.stored.devices.entry("headset".into()).or_default().name = Some("Wireless".into());
        b.session.on_event(ServiceEvent::Config(Arc::new(b.stored.clone())), b.now);
        b.sent.clear();
        b.session.undo_devices(b.now);
        b.pass(0);
        assert!(matches!(b.sent.as_slice(), [Request::SetDevice { device_id, config: None }] if device_id == "keyboard"));
        assert_eq!(b.stored.devices["cooler"].control, Some(false));
        assert!(!b.session.can_undo_device("keyboard"));
        assert!(b.session.can_undo_device("cooler"));
    }

    #[test]
    fn an_edit_made_while_a_call_is_on_its_way_is_kept_and_sent_next() {
        let mut b = Bench::new();
        b.hold = true;
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 10);
        b.pass(50);
        b.drag_brightness(20);
        b.pass(400);
        assert_eq!(b.sent_brightness(), [10]);
        b.release();
        assert_eq!(b.brightness(), 20);
        b.pass(300);
        assert_eq!((b.sent_brightness(), b.session.stored().map(|c| c.lighting.brightness)), (vec![10, 20], Some(20)));
    }

    #[test]
    fn a_push_from_the_service_does_not_disturb_an_edit() {
        let mut b = Bench::new();
        b.drag_brightness(20);
        let mut other = NoCueConfig::default();
        other.lighting.brightness = 70;
        other.general.fahrenheit = true;
        b.session.on_event(ServiceEvent::Config(Arc::new(other)), b.now);
        assert_eq!((b.brightness(), b.session.fahrenheit()), (20, true));
    }

    #[test]
    fn undo_takes_back_a_whole_drag_but_only_one_click() {
        let mut b = Bench::new();
        b.session.change_lighting(Pace::Click, b.now, |l| l.enabled = false);
        for i in 1..=10 {
            b.drag_brightness(i);
            b.pass(20);
        }
        b.pass(300);
        b.session.undo_lighting(b.now);
        assert_eq!(b.session.lighting().map(|l| (l.enabled, l.brightness)), Some((false, 100)));
        b.session.undo_lighting(b.now);
        b.pass(0);
        assert!(b.stored.lighting.enabled && !b.session.can_undo_lighting());
    }

    #[test]
    fn a_screen_goes_its_own_way_and_comes_back() {
        let mut b = Bench::new();
        let shown = |b: &Bench, device| b.session.screen_of(device).map(|s| s.brightness);
        b.session.change_screen(None, Pace::Click, b.now, |s| s.brightness = 40);
        b.pass(0);
        b.session.change_screen(Some("a"), Pace::Click, b.now, |s| s.rotation = 90);
        b.pass(0);
        assert!(matches!(&b.sent[..], [Request::SetScreen(_), Request::SetScreenOf { device_id, config: Some(own) }]
            if device_id == "a" && own.brightness == 40 && own.rotation == 90));
        b.session.change_screen(None, Pace::Click, b.now, |s| s.brightness = 70);
        b.pass(0);
        assert_eq!([None, Some("a"), Some("b")].map(|device| shown(&b, device)), [Some(70), Some(40), Some(70)]);
        assert_eq!(b.session.own_screens().collect::<Vec<_>>(), ["a"]);

        b.session.forget_screen("a", b.now);
        assert_eq!(shown(&b, Some("a")), Some(70), "at once");
        b.pass(0);
        assert!(matches!(b.sent.last(), Some(Request::SetScreenOf { config: None, .. })) && b.stored.screens.is_empty());
        b.session.undo_screen(b.now);
        b.pass(0);
        assert_eq!(b.stored.screens.get("a").map(|s| s.brightness), Some(40), "with everything it had");
    }

    #[test]
    fn a_device_is_only_remembered_while_something_is_set() {
        let mut b = Bench::new();
        b.session.change_device("a", Pace::Click, b.now, |d| d.name = Some("Desk".into()));
        b.session.change_device("b", Pace::Click, b.now, |d| d.name = Some("Shelf".into()));
        b.pass(0);
        assert_eq!((b.sent.len(), b.stored.devices.len()), (2, 2), "both in one edit, and one request for each");
        assert_eq!(b.session.names().device("a"), "Desk");
        b.session.change_device("a", Pace::Click, b.now, |d| d.name = None);
        b.pass(0);
        assert!(matches!(b.sent.last(), Some(Request::SetDevice { device_id, config: None }) if device_id == "a"));
        assert_eq!((b.stored.devices.len(), b.session.can_undo_devices()), (1, true));
    }

    #[test]
    fn nothing_new_is_nothing_to_send_or_undo() {
        let mut b = Bench::new();
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 100);
        b.session.change_screen(None, Pace::Click, b.now, |_| {});
        b.session.forget_screen("nobody", b.now);
        // There and back before it was sent.
        b.session.change_screen(None, Pace::Drag, b.now, |s| s.brightness = 10);
        b.session.change_screen(None, Pace::Drag, b.now, |s| s.brightness = 80);
        b.pass(300);
        assert!(b.sent.is_empty() && !b.session.can_undo_lighting());
        assert_eq!((b.session.screen_of(None).map(|s| s.brightness), b.session.next_wake()), (Some(80), Some(FRESH_FOR)));
    }

    #[test]
    fn a_refusal_counts_for_all_requests_of_an_edit() {
        let mut b = Bench::new();
        b.refusal = Some("No room.".into());
        b.session.change_device("a", Pace::Click, b.now, |d| d.name = Some("Desk".into()));
        b.session.change_device("b", Pace::Click, b.now, |d| d.name = Some("Shelf".into()));
        b.pass(0);
        assert_eq!((b.session.take_refusals().len(), b.session.devices().map(BTreeMap::len)), (2, Some(0)));
    }

    #[test]
    fn what_is_plugged_in_stays_known_while_nobody_can_say() {
        let mut b = Bench::new();
        let mut blocked = SystemState { cooling: CoolingStatus::Blocked, ..Default::default() };
        b.session.on_event(ServiceEvent::State(Arc::new(blocked.clone())), b.now);
        assert!(b.session.hardware().is_some_and(|h| h.cooling != CoolingStatus::Blocked));
        b.pass(6000);
        assert!(b.session.state().is_none() && b.session.hardware().is_some());
        blocked.cooling = CoolingStatus::Normal;
        b.session.on_event(ServiceEvent::State(Arc::new(blocked)), b.now);
        assert!(b.session.hardware().is_some_and(|h| h.values.is_empty()), "and is replaced as soon as somebody can");
    }

    #[test]
    fn two_drags_with_a_pause_between_are_two_steps() {
        let mut b = Bench::new();
        b.drag_brightness(40);
        b.pass(1500);
        b.drag_brightness(20);
        b.pass(300);
        b.session.undo_lighting(b.now);
        assert_eq!(b.brightness(), 40);
    }

    #[test]
    fn losing_the_service_goes_from_reconnecting_to_unreachable_and_back() {
        let mut b = Bench::new();
        assert_eq!(b.session.link(), Link::Connected);
        b.session.on_event(ServiceEvent::Disconnected, b.now);
        assert_eq!(b.session.link(), Link::Reconnecting);
        b.session.change_cooling(Pace::Click, b.now, |c| c.active_profile_id = "max".into());
        b.pass(3000);
        assert!(b.sent.is_empty(), "nothing can be changed while nobody is there");
        // The client reports every failed attempt. That must not keep the patience going for ever.
        b.session.on_event(ServiceEvent::Disconnected, b.now);
        b.pass(6000);
        assert_eq!((b.session.link(), b.session.state().is_none()), (Link::Unreachable, true));
        b.session.on_event(ServiceEvent::Connected, b.now);
        b.pass(0);
        assert_eq!(b.session.link(), Link::Connected);
    }

    #[test]
    fn without_a_service_it_says_so_after_a_few_seconds() {
        let mut b = Bench::silent();
        b.session.on_event(ServiceEvent::Disconnected, ms(0));
        b.pass(5000);
        assert_eq!(b.session.link(), Link::Connecting);
        b.pass(4000);
        assert_eq!((b.session.link(), b.session.next_wake()), (Link::Unreachable, None));
    }

    #[test]
    fn another_version_is_noticed_and_an_update_is_too() {
        let mut b = Bench::new();
        b.session.on_event(ServiceEvent::VersionMismatch, b.now);
        assert_eq!((b.session.link(), b.session.state().is_none()), (Link::WrongVersion, true));
        b.report();
        b.session.change_general(Pace::Click, b.now, |g| g.fahrenheit = true);
        b.pass(20_000);
        assert_eq!((b.session.link(), b.session.state().is_none(), b.sent.len()), (Link::WrongVersion, true, 0));
        b.session.on_event(ServiceEvent::Connected, b.now);
        b.pass(0);
        assert_eq!(b.session.link(), Link::Connected);
    }

    #[test]
    fn old_readings_are_not_shown() {
        let mut b = Bench::new();
        assert!(b.session.state().is_some());
        b.pass(4900);
        assert!(b.session.state().is_some());
        b.pass(200);
        assert!(b.session.state().is_none());
    }

    #[test]
    fn a_service_that_is_still_waking_up_is_asked_again() {
        let mut b = Bench::silent();
        b.session.on_event(ServiceEvent::Connected, ms(0));
        let asked = b.session.poll(ms(0));
        assert_eq!(asked.len(), 2);
        for (ticket, _) in asked {
            b.session.on_answer(ticket, Err("Busy.".into()), ms(5));
        }
        assert_eq!(b.session.link(), Link::Connecting);
        b.pass(1200);
        assert_eq!((b.session.link(), b.session.info().is_some()), (Link::Connected, true));
    }

    #[test]
    fn an_answer_from_before_a_reconnect_counts_for_nothing() {
        let mut b = Bench::silent();
        b.session.on_event(ServiceEvent::Connected, ms(0));
        let old = b.session.poll(ms(0));
        b.session.on_event(ServiceEvent::Disconnected, ms(1));
        for (ticket, request) in old {
            b.answer(ticket, request);
        }
        assert_eq!((b.session.link(), b.session.info().is_none()), (Link::Connecting, true));
    }

    #[test]
    fn an_unanswered_write_keeps_its_place_ahead_of_other_sections() {
        let mut b = Bench::new();
        b.hold = true;
        b.session.change_lighting(Pace::Click, b.now, |l| l.enabled = false);
        b.session.change_general(Pace::Click, b.now, |g| g.fahrenheit = true);
        b.pass(100);
        assert!(matches!(b.sent.as_slice(), [Request::SetLighting(_)]));
        assert!(b.session.next_wake().is_none_or(|at| at > b.now));
        b.release();
        assert!(!b.session.is_settled() && b.session.fahrenheit());
        b.pass(0);
        assert!(b.session.is_settled() && b.stored.general.fahrenheit && !b.stored.lighting.enabled);
    }

    #[test]
    fn an_old_save_cannot_replace_the_new_connection_or_acknowledge_another_edit() {
        let mut b = Bench::new();
        b.hold = true;
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 12);
        b.session.change_general(Pace::Click, b.now, |g| g.fahrenheit = true);
        b.pass(0);
        let (old, _) = b.held.pop().unwrap();
        b.session.on_event(ServiceEvent::Disconnected, b.now);
        b.pass(300);
        assert!(b.session.is_settled() && b.sent.len() == 1);
        assert_eq!(b.session.take_refusals().len(), 1);
        b.release();
        b.stored.lighting.brightness = 75;
        b.session.on_event(ServiceEvent::Connected, b.now);
        b.pass(0);
        assert_eq!(b.brightness(), 75);
        assert!(!b.session.fahrenheit());
        b.hold = true;
        b.session.change_lighting(Pace::Click, b.now, |l| l.brightness = 40);
        b.pass(0);
        b.session.on_answer(old, Ok(Response::Config(NoCueConfig::default())), b.now);
        assert_eq!(b.session.stored().unwrap().lighting.brightness, 75);
        assert!(!b.session.is_settled());
        b.release();
        assert!(b.session.is_settled() && b.brightness() == 40);
    }

    #[test]
    fn an_old_greeting_or_retry_cannot_clear_a_version_mismatch() {
        let mut b = Bench::silent();
        b.session.on_event(ServiceEvent::Connected, b.now);
        let greeting = b.session.poll(b.now);
        b.session.on_event(ServiceEvent::VersionMismatch, b.now);
        for (ticket, request) in greeting {
            b.answer(ticket, request);
        }
        assert_eq!(b.session.link(), Link::WrongVersion);
        assert!(b.session.info().is_none() && !b.session.can_change());
        b.session.on_event(ServiceEvent::Connected, b.now);
        b.session.on_event(ServiceEvent::VersionMismatch, b.now);
        b.pass(10_000);
        assert!(b.sent.is_empty() && b.session.next_wake().is_none());
    }

    #[test]
    fn an_idle_session_wakes_only_to_drop_old_readings() {
        let b = Bench::new();
        assert_eq!(b.session.next_wake(), Some(FRESH_FOR));
    }

    /// With two scenes, of which "night" has dim lights and "game" leaves everything open. `on`: the one on top last.
    fn with_scenes(on: &[&str]) -> Bench {
        let mut bench = Bench::silent();
        let dim = LightingConfig { brightness: 10, ..Default::default() };
        bench.stored.scenes = vec![
            Scene { id: "night".into(), lighting: Some(dim), ..Default::default() },
            Scene { id: "game".into(), ..Default::default() },
        ];
        bench.session.on_event(ServiceEvent::Connected, ms(0));
        let scenes = on.iter().map(|id| id.to_string()).collect();
        bench.session.on_event(ServiceEvent::State(Arc::new(SystemState { scenes, ..Default::default() })), ms(0));
        bench.pass(0);
        bench.sent.clear();
        bench
    }

    #[test]
    fn profile_selection_and_return_to_usual_undo_before_an_older_cooling_edit() {
        let mut b = with_scenes(&[]);
        b.session.set_whose(Whose::Scene("game".into()));
        b.session.change_cooling(Pace::Click, b.now, |c| c.critical_coolant = 48.0);
        b.session.change_scene("game", Pace::Click, b.now, |s| s.profile_id = Some("max".into()));
        b.pass(0);
        b.session.change_scene("game", Pace::Click, b.now, |s| s.profile_id = None);
        b.pass(0);
        b.session.undo_cooling(b.now);
        b.pass(0);
        assert_eq!(b.stored.scenes[1].profile_id.as_deref(), Some("max"));
        b.session.undo_cooling(b.now);
        b.pass(0);
        assert_eq!(b.stored.scenes[1].profile_id, None);
        assert_eq!(b.stored.cooling.critical_coolant, 48.0);
    }

    #[test]
    fn a_copied_profile_and_all_scene_links_are_one_step_from_either_page() {
        use nocue_core::config::CoolingProfile;
        let mut b = with_scenes(&[]);
        b.stored.scenes[1].profile_id = Some("performance".into());
        b.session.on_event(ServiceEvent::Config(Arc::new(b.stored.clone())), b.now);
        let original = b.stored.clone();
        b.session.change_profiles(b.now, |cooling, scenes| {
            cooling.profiles.push(CoolingProfile { id: "user-1".into(), ..Default::default() });
            for scene in scenes {
                scene.profile_id = Some("user-1".into());
            }
        });
        b.pass(0);
        let with_copy = b.stored.clone();
        b.session.change_profiles(b.now, |cooling, scenes| {
            cooling.profiles.clear();
            for scene in scenes {
                scene.profile_id = None;
            }
        });
        b.pass(0);
        b.sent.clear();
        b.session.undo_scenes(b.now);
        b.pass(0);
        assert!(matches!(b.sent.as_slice(), [Request::SetCooling(_), Request::SetScenes(_)]));
        assert_eq!(b.stored, with_copy);
        b.session.undo_cooling(b.now);
        b.pass(0);
        assert_eq!(b.stored, original);
        assert!(!b.session.can_undo_scenes() && !b.session.can_undo_cooling());
    }

    #[test]
    fn a_refused_profile_change_never_sends_dangling_references() {
        let mut b = with_scenes(&[]);
        let before = b.stored.clone();
        b.session.change_profiles(b.now, |cooling, scenes| {
            cooling.profiles.push(nocue_core::config::CoolingProfile { id: "user-1".into(), ..Default::default() });
            scenes[0].profile_id = Some("user-1".into());
        });
        b.refusal = Some("Cannot save".into());
        b.pass(0);
        assert!(matches!(b.sent.as_slice(), [Request::SetCooling(_)]));
        assert_eq!(b.stored, before);
        assert!(b.session.is_settled());
        assert!(!b.session.can_undo_scenes() && !b.session.can_undo_cooling());
    }

    #[test]
    fn a_saved_copy_can_still_be_undone_if_its_scene_assignment_is_refused() {
        let mut b = with_scenes(&[]);
        let before = b.stored.clone();
        b.session.change_profiles(b.now, |cooling, scenes| {
            cooling.profiles.push(nocue_core::config::CoolingProfile { id: "user-1".into(), ..Default::default() });
            scenes[0].profile_id = Some("user-1".into());
        });
        b.hold = true;
        b.pass(0);
        b.release();
        b.refusal = Some("Cannot save".into());
        b.pass(0);
        assert!(!b.session.can_undo_scenes() && b.session.can_undo_cooling());
        b.refusal = None;
        b.session.undo_cooling(b.now);
        b.pass(0);
        assert_eq!(b.stored, before);
    }

    #[test]
    fn undo_on_lighting_or_screen_never_changes_a_different_scene_or_its_conditions() {
        let mut b = with_scenes(&[]);
        b.session.set_whose(Whose::Scene("game".into()));
        b.session.change_scene("game", Pace::Click, b.now, |s| s.require_all = true);
        b.session.change_lighting(Pace::Drag, b.now, |l| l.brightness = 24);
        b.session.change_screen(None, Pace::Drag, b.now, |s| s.rotation = 90);
        b.pass(300);
        assert!(b.session.can_undo_screen() && !b.session.can_undo_lighting());
        b.session.undo_lighting(b.now);
        b.session.set_whose(Whose::Scene("night".into()));
        assert!(!b.session.can_undo_screen());
        b.session.undo_screen(b.now);
        b.session.set_whose(Whose::Scene("game".into()));
        assert_eq!(b.session.screen_of(None).unwrap().rotation, 90);
        b.session.undo_screen(b.now);
        assert!(b.session.can_undo_lighting() && !b.session.can_undo_screen());
        b.session.undo_lighting(b.now);
        b.session.undo_lighting(b.now);
        b.pass(0);
        assert!(b.stored.scenes[1].require_all && b.session.can_undo_scenes());
    }

    #[test]
    fn slider_edits_follow_the_original_target_until_a_pause() {
        let mut b = with_scenes(&["night"]);
        b.drag_brightness(15);
        b.report();
        b.drag_brightness(20);
        b.pass(1100);
        assert_eq!(b.stored.lighting.brightness, 100);
        assert_eq!(b.stored.scenes[0].lighting.as_ref().unwrap().brightness, 20);
        b.drag_brightness(30);
        b.pass(300);
        assert_eq!(b.stored.lighting.brightness, 30);
    }

    #[test]
    fn a_deleted_picture_cannot_return_with_undo_or_give_a_scene_its_own_screen() {
        let mut b = with_scenes(&[]);
        let mut picture = ScreenConfig { media_id: Some("old".into()), ..Default::default() };
        picture.design.background.media_id = Some("old".into());
        b.stored.screen = picture.clone();
        b.stored.screens.insert("block".into(), picture.clone());
        b.stored.scenes[0].screen = Some(picture.clone());
        b.stored.scenes[0].screens.insert("lcd".into(), picture);
        b.session.on_event(ServiceEvent::Config(Arc::new(b.stored.clone())), b.now);
        b.session.change_screen(None, Pace::Click, b.now, |s| s.brightness = 50);
        b.session.change_scene("night", Pace::Click, b.now, |s| s.require_all = true);
        b.pass(0);
        b.session.set_whose(Whose::Scene("game".into()));
        // The service removes all references but only returns Done.
        for screen in b.stored.screens.values_mut().chain([&mut b.stored.screen]) {
            swap_picture(screen, "old", &None);
        }
        swap_in_scenes(&mut b.stored.scenes, "old", &None);
        b.session.replace_picture("old", Some("new".into()), b.now);
        assert_eq!(b.session.stored(), Some(&b.stored));
        b.pass(0);
        b.session.set_whose(Whose::Usual);
        b.session.undo_screen(b.now);
        b.session.undo_scenes(b.now);
        b.pass(0);
        assert!(b.stored.scenes[1].screen.is_none());
        let night = &b.stored.scenes[0];
        assert!(!night.require_all);
        for screen in [&b.stored.screen, &b.stored.screens["block"], night.screen.as_ref().unwrap(), &night.screens["lcd"]] {
            assert_eq!(screen.media_id.as_deref(), Some("new"));
            assert_eq!(screen.design.background.media_id.as_deref(), Some("new"));
        }
    }

    #[test]
    fn a_refused_replacement_cannot_make_the_deleted_picture_current_again() {
        let mut b = Bench::new();
        b.stored.screen.media_id = Some("old".into());
        b.session.on_event(ServiceEvent::Config(Arc::new(b.stored.clone())), b.now);
        b.stored.screen.media_id = None;
        b.refusal = Some("No.".into());
        b.session.replace_picture("old", Some("another".into()), b.now);
        b.pass(0);
        assert_eq!(b.session.screen_of(None).unwrap().media_id, None);
        assert!(!b.session.can_undo_screen());
    }

    #[test]
    fn scene_keys_survive_undo_refusal_and_unhealthy_settings() {
        let mut b = with_scenes(&[]);
        b.session.delete_scene("game", b.now);
        b.pass(0);
        assert!(b.session.take_retired_scenes().is_empty());
        assert!(b.session.scene_id_reserved("game"));
        b.session.undo_scenes(b.now);
        b.pass(0);
        b.session.expire_scene_undo();
        assert!(b.session.take_retired_scenes().is_empty());
        b.refusal = Some("No.".into());
        b.session.delete_scene("game", b.now);
        b.session.expire_scene_undo();
        b.pass(0);
        assert!(b.session.take_retired_scenes().is_empty());
        b.refusal = None;
        b.session.delete_scene("game", b.now);
        b.session.expire_scene_undo();
        assert!(b.session.take_retired_scenes().is_empty());
        b.pass(0);
        let mut state = SystemState::default();
        state.alerts.push(nocue_core::state::Alert::new("config-backup", nocue_core::state::AlertLevel::Warning, "Recovered."));
        b.session.on_event(ServiceEvent::State(Arc::new(state)), b.now);
        assert!(b.session.take_retired_scenes().is_empty());
        b.report();
        assert_eq!(b.session.take_retired_scenes(), ["game"]);
        assert!(!b.session.is_settled());
        b.session.scene_keys_finished();
        assert!(b.session.is_settled());
    }

    #[test]
    fn whoever_changes_the_lights_changes_the_ones_they_see() {
        let mut bench = with_scenes(&["night", "game"]);
        let usual = bench.stored.lighting.clone();
        // "game" is on top, but says nothing about the lights.
        assert_eq!(bench.session.lighting_scene().map(|s| s.id.as_str()), Some("night"));
        assert_eq!(bench.session.lighting().map(|l| l.brightness), Some(10));
        bench.session.change_lighting(Pace::Click, bench.now, |l| l.brightness = 20);
        assert_eq!(bench.session.lighting_now().map(|l| l.brightness), Some(20), "at once");
        bench.pass(200);
        assert!(matches!(bench.sent.as_slice(), [Request::SetScenes(_)]), "{:?}", bench.sent);
        assert_eq!((&bench.stored.lighting, bench.stored.scenes[0].lighting.as_ref().map(|l| l.brightness)), (&usual, Some(20)));
        assert!(bench.session.can_undo_lighting() && !bench.session.can_undo_usual_lighting());
        bench.session.undo_lighting(bench.now);
        bench.pass(200);
        assert_eq!(bench.stored.scenes[0].lighting.as_ref().map(|l| l.brightness), Some(10));

        // What is usual can still be changed, and nothing of it shows for now.
        bench.session.set_whose(Whose::Usual);
        bench.session.change_lighting(Pace::Click, bench.now, |l| l.brightness = 70);
        bench.pass(200);
        assert_eq!((bench.stored.lighting.brightness, bench.session.lighting_now().map(|l| l.brightness)), (70, Some(10)));
    }

    #[test]
    fn a_scene_gets_its_own_when_something_is_changed_for_it() {
        let mut bench = with_scenes(&[]);
        bench.stored.lighting.brightness = 60;
        bench.session.on_event(ServiceEvent::Config(Arc::new(bench.stored.clone())), bench.now);
        assert!(bench.session.lighting_scene().is_none(), "nothing is on");
        bench.session.set_whose(Whose::Scene("game".into()));
        assert_eq!(bench.session.lighting().map(|l| l.brightness), Some(60), "as usual so far");
        bench.session.change_lighting(Pace::Click, bench.now, |l| l.enabled = false);
        bench.session.change_screen(Some("lcd"), Pace::Click, bench.now, |s| s.brightness = 5);
        bench.pass(200);
        let game = &bench.stored.scenes[1];
        assert!(game.lighting.as_ref().is_some_and(|l| !l.enabled && l.brightness == 60), "{game:?}");
        assert_eq!((game.screens["lcd"].brightness, &game.screen), (5, &None));
        assert_eq!((bench.stored.screens.len(), bench.session.own_screens().count()), (0, 1));
        assert!(bench.session.screen_now("lcd").is_some_and(|s| s.brightness != 5), "it isn't on");
        bench.session.forget_screen("lcd", bench.now);
        bench.pass(200);
        assert!(bench.stored.scenes[1].screens.is_empty());
        // One that is gone is as good as none.
        bench.session.set_whose(Whose::Scene("gone".into()));
        assert_eq!(bench.session.lighting().map(|l| l.brightness), Some(60));
    }

    #[test]
    fn a_new_scene_is_there_before_it_is_chosen() {
        let mut bench = with_scenes(&[]);
        bench.session.change_scenes(Pace::Click, bench.now, |all| all.push(Scene { id: "new".into(), ..Default::default() }));
        bench.session.choose_scene(Some("new"));
        assert!(!bench.session.is_settled());
        bench.hold = true;
        bench.pass(100);
        assert!(matches!(bench.sent.as_slice(), [Request::SetScenes(_)]));
        assert!(bench.session.next_wake().is_none_or(|at| at > bench.now));
        bench.release();
        bench.pass(200);
        assert!(matches!(bench.sent.as_slice(), [Request::SetScenes(_), Request::ChooseScene(Some(_))]), "{:?}", bench.sent);
        assert_eq!(bench.session.chosen_scene().map(|s| s.id.as_str()), Some("new"));
        bench.refusal = Some("No.".into());
        bench.session.choose_scene(None);
        bench.pass(200);
        assert_eq!(bench.session.take_refusals(), ["That change wasn't saved. No."]);
        assert!(bench.session.chosen_scene().is_some() && bench.session.is_settled());
    }
}
