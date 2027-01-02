// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::VecDeque,
    io,
    mem::discriminant,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

use nocue_core::{
    config::NoCueConfig,
    ipc::{MAX_MEDIA_BYTES, MAX_MESSAGE_BYTES, Reply, Request, Response, ServiceClient, ServiceEvent},
    limit::Stop,
    state::SystemState,
};

use crate::{
    lock,
    pipe::{self, Ends, Link, Writer},
    server::PIPE,
    wire::{self, Kind, VERSION},
};

/// The name under which the installer registers the service.
#[cfg(windows)]
const SERVICE: &str = "noCUE";

#[cfg(target_os = "linux")]
const OFFLINE: &str = "The noCUE service is not running. Start nocue-service in your desktop session.";
#[cfg(windows)]
const OFFLINE: &str = "The noCUE service is not running. Restart the PC, or start noCUE in Windows Services.";
const BUSY: &str = "The noCUE service is still busy. Try again in a moment.";
const LOST: &str = "The connection to the noCUE service was lost. Check whether your change was made before you try again.";
const TOO_SLOW: &str = "The noCUE service did not answer in time. Check whether your change was made before you try again.";
const UNREADABLE: &str = "The noCUE service gave an answer that this app does not know. Update noCUE.";
const TOO_LARGE: &str = "This is more than the noCUE service can take at once.";
const NO_PICTURE: &str = "Choose a picture of up to 32 MB.";
const CLOSING: &str = "noCUE is closing.";

/// More keys than anybody can press while a listener is busy. Then it has to begin anew.
const KEYS: usize = 500;

#[derive(Clone, Copy)]
pub(crate) struct Times {
    pub greeting: Duration,
    /// The service sends its state every second. After this long without a word it is gone.
    pub quiet: Duration,
    /// For one message, once it has begun to arrive or to leave.
    pub message: Duration,
    pub answer: Duration,
    /// Looking through a long animation takes a while, and closing iCUE too.
    pub slow_answer: Duration,
    /// Between two attempts to connect. Grows to four times this.
    pub pause: Duration,
    /// Until the next look at a service of another version, which only an update can change.
    pub mismatch: Duration,
}

impl Times {
    const APP: Self = Self {
        greeting: Duration::from_secs(3),
        quiet: Duration::from_secs(10),
        message: Duration::from_secs(20),
        answer: Duration::from_secs(15),
        slow_answer: Duration::from_secs(75),
        pause: Duration::from_millis(500),
        mismatch: Duration::from_secs(5),
    };
}

/// The app's side of the pipe. Connects by itself, and again after a loss.
///
/// Pictures and other slow requests go through a second connection, so that a slider still works while an animation is being checked.
pub struct Client {
    shared: Arc<Shared>,
}

struct Shared {
    name: String,
    /// Whether to talk to a pipe that this process has set up. Asked before the first byte is sent.
    trusted: Box<dyn Fn(u32) -> bool + Send + Sync>,
    times: Times,
    stop: Stop,
    calls: Mutex<Calls>,
    calls_changed: Condvar,
    news: Mutex<News>,
    news_changed: Condvar,
}

impl Client {
    /// Checks the installed service PID on Windows. Linux authenticates the peer UID before the handshake.
    #[expect(clippy::new_without_default, reason = "it starts threads and connects")]
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        return Self::with(PIPE, Box::new(|_| true), Times::APP);
        #[cfg(windows)]
        Self::with(PIPE, Box::new(|process| crate::service::process_of(SERVICE) == Some(process)), Times::APP)
    }

    /// For tests and console mode: believes whoever answers under this name.
    pub fn without_check(name: &str) -> Self {
        Self::with(name, Box::new(|_| true), Times::APP)
    }

    pub(crate) fn with(name: &str, trusted: Box<dyn Fn(u32) -> bool + Send + Sync>, times: Times) -> Self {
        let shared = Arc::new(Shared {
            name: name.into(),
            trusted,
            times,
            stop: Stop::new(),
            calls: Mutex::default(),
            calls_changed: Condvar::new(),
            news: Mutex::default(),
            news_changed: Condvar::new(),
        });
        // Without its threads the client is one that never connects, and every call says so.
        for (name, work) in [("noCUE client", Shared::stay_connected as fn(&Shared)), ("noCUE client news", Shared::tell_listeners)] {
            let shared = shared.clone();
            let _ = thread::Builder::new().name(name.into()).spawn(move || work(&shared));
        }
        Self { shared }
    }
}

impl ServiceClient for Client {
    /// Every listener first hears how things are now. A slow one misses states in between, but never the latest.
    fn listen(&self, listener: Box<dyn Fn(ServiceEvent) + Send + Sync>) {
        let mut news = lock(&self.shared.news);
        if !news.closed {
            news.joining.push(listener);
            self.shared.news_changed.notify_all();
        }
    }

    /// A refusal by the service is an `Err` too. Nothing is ever sent twice.
    fn call(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        let fits = file.as_ref().map(|file| (1..=MAX_MEDIA_BYTES).contains(&file.len()));
        if matches!(request, Request::RestoreIfUnchanged(_)) {
            if !file.as_ref().is_some_and(|json| (1..=MAX_MESSAGE_BYTES).contains(&json.len())) {
                return Err("The settings to compare are missing or too large.".into());
            }
        } else if fits != matches!(request, Request::AddMedia { .. }).then_some(true) {
            return Err(NO_PICTURE.into());
        }
        let text = serde_json::to_vec(&request).ok().filter(|text| text.len() <= MAX_MESSAGE_BYTES).ok_or(TOO_LARGE)?;
        let answer = match request {
            Request::AddMedia { .. }
            | Request::RestoreIfUnchanged(_)
            | Request::GetMedia { .. }
            | Request::CloseIcue
            | Request::ForgetAbsent(_)
            | Request::PauseFirmware(_)
            | Request::ClearFirmwarePause(_)
            | Request::ResumeFirmware(_) => self.shared.call_apart(&text, file.as_deref()),
            _ => self.shared.call(&text),
        };
        match answer? {
            (Response::Error(refusal), _) => Err(refusal),
            reply => Ok(reply),
        }
    }

    /// Waits for a listener that is being called right now, unless it is the listener that calls this.
    fn close(&self) {
        self.shared.close();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shared.close();
    }
}

#[derive(Default)]
struct Calls {
    closed: bool,
    /// How many connections there have been, so that an answer from an earlier one is never taken for this one's.
    count: u64,
    session: Option<Session>,
    /// One request at a time on the lasting connection, and one on a connection of its own.
    busy: [bool; 2],
    answer: Option<Result<Reply, &'static str>>,
    /// Every connection there is, also one that is still being greeted, so that `close` can end them all.
    links: Vec<Weak<Link>>,
}

#[derive(Clone)]
struct Session {
    number: u64,
    link: Arc<Link>,
    writer: Arc<Mutex<Writer>>,
}

/// The right to use one of the two ways to the service, until dropped.
struct Turn<'a> {
    shared: &'a Shared,
    way: usize,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut calls = lock(&self.shared.calls);
        if let Some(busy) = calls.busy.get_mut(self.way) {
            *busy = false;
        }
        drop(calls);
        self.shared.calls_changed.notify_all();
    }
}

enum Refusal {
    NoService,
    OtherVersion,
}

impl From<io::Error> for Refusal {
    fn from(_: io::Error) -> Self {
        Self::NoService
    }
}

impl Shared {
    fn stay_connected(&self) {
        let mut pause = self.times.pause;
        loop {
            match self.connect() {
                Ok(ends) => {
                    self.converse(ends);
                    pause = self.times.pause;
                }
                Err(Refusal::NoService) => {
                    self.tell(ServiceEvent::Disconnected);
                    pause = (pause * 2).min(self.times.pause * 4);
                }
                Err(Refusal::OtherVersion) => {
                    self.tell(ServiceEvent::VersionMismatch);
                    pause = self.times.mismatch;
                }
            }
            if self.stop.wait(pause) {
                return;
            }
        }
    }

    fn connect(&self) -> Result<Ends, Refusal> {
        // When every listener is taken for a moment, the next one comes soon.
        let patience = Instant::now() + Duration::from_secs(1);
        let (mut ends, process) = loop {
            match pipe::connect(&self.name) {
                Ok(found) => break found,
                Err(error) if error.kind() == io::ErrorKind::NotFound || Instant::now() >= patience => return Err(Refusal::NoService),
                Err(_) => {}
            }
            if self.stop.wait(Duration::from_millis(10)) {
                return Err(Refusal::NoService);
            }
        };
        if !(self.trusted)(process) {
            return Err(Refusal::NoService);
        }
        {
            let mut calls = lock(&self.calls);
            if calls.closed {
                return Err(Refusal::NoService);
            }
            calls.links.retain(|link| link.strong_count() > 0);
            calls.links.push(Arc::downgrade(&ends.link));
        }
        let until = Instant::now() + self.times.greeting;
        wire::write_greeting(&mut ends.writer, VERSION, until)?;
        match wire::read_greeting(&mut ends.reader, until)? {
            VERSION => Ok(ends),
            _ => Err(Refusal::OtherVersion),
        }
    }

    /// Reads what the service sends until the connection ends.
    fn converse(&self, ends: Ends) {
        let Ends { link, mut reader, writer } = ends;
        let number = {
            let mut calls = lock(&self.calls);
            if calls.closed {
                return;
            }
            calls.count += 1;
            calls.session = Some(Session { number: calls.count, link: link.clone(), writer: Arc::new(Mutex::new(writer)) });
            calls.count
        };
        self.tell(ServiceEvent::Connected);
        while let Ok((kind, text, file)) = wire::read_message(&mut reader, self.times.quiet, self.times.message) {
            match kind {
                // News that cannot be read is no reason to give up a connection that works.
                Kind::State => {
                    if let Ok(state) = serde_json::from_slice(&text) {
                        self.tell(ServiceEvent::State(Arc::new(state)));
                    }
                }
                Kind::Config => {
                    if let Ok(config) = serde_json::from_slice(&text) {
                        self.tell(ServiceEvent::Config(Arc::new(config)));
                    }
                }
                Kind::Reply => {
                    let answer = read_reply(&text, file);
                    // The settings in an answer are news too. A listener may still be busy with older ones, and those must not be the last
                    // it hears of.
                    if let Ok((Response::Config(config), _)) = &answer {
                        self.tell(ServiceEvent::Config(Arc::new(config.clone())));
                    }
                    lock(&self.calls).answer = Some(answer);
                    self.calls_changed.notify_all();
                }
                Kind::Key => {
                    if let Ok(key) = serde_json::from_slice(&text) {
                        self.tell(ServiceEvent::Key(key));
                    }
                    if lock(&self.news).keys() > KEYS {
                        break;
                    }
                }
                Kind::Request => break,
            }
        }
        self.give_up(number);
        self.tell(ServiceEvent::Disconnected);
    }

    /// Ends a session, if it is still the one in use, and wakes the call that waits for its answer.
    fn give_up(&self, number: u64) {
        if let Some(session) = lock(&self.calls).session.take_if(|session| session.number == number) {
            session.link.close();
        }
        self.calls_changed.notify_all();
    }

    /// Waits until nobody else uses this way to the service. There is no waiting for a service that is not there.
    fn turn(&self, way: usize, until: Instant) -> Result<(Turn<'_>, Session), &'static str> {
        let mut calls = lock(&self.calls);
        loop {
            if calls.closed {
                return Err(CLOSING);
            }
            let session = calls.session.clone().ok_or(OFFLINE)?;
            match calls.busy.get_mut(way) {
                Some(busy) if !*busy => {
                    *busy = true;
                    return Ok((Turn { shared: self, way }, session));
                }
                _ => calls = self.wait(calls, until).ok_or(BUSY)?,
            }
        }
    }

    /// Until something about the calls changes. `None` when the time is up.
    fn wait<'a>(&self, calls: MutexGuard<'a, Calls>, until: Instant) -> Option<MutexGuard<'a, Calls>> {
        let time = until.saturating_duration_since(Instant::now());
        if time.is_zero() {
            return None;
        }
        Some(self.calls_changed.wait_timeout(calls, time).unwrap_or_else(PoisonError::into_inner).0)
    }

    fn call(&self, text: &[u8]) -> Result<Reply, &'static str> {
        let until = Instant::now() + self.times.answer;
        let (_turn, session) = self.turn(0, until)?;
        lock(&self.calls).answer = None;
        // From here on the service may have carried out the request, whatever goes wrong. Never send it again. An answer that
        // comes too late would look like the answer to the next request, so the connection goes with it.
        if wire::write_message(&mut lock(&session.writer), Kind::Request, text, None, until).is_err() {
            self.give_up(session.number);
            return Err(LOST);
        }
        let mut calls = lock(&self.calls);
        loop {
            if let Some(answer) = calls.answer.take() {
                return answer;
            }
            if calls.closed {
                return Err(CLOSING);
            }
            if calls.session.as_ref().is_none_or(|now| now.number != session.number) {
                return Err(LOST);
            }
            match self.wait(calls, until) {
                Some(changed) => calls = changed,
                None => {
                    self.give_up(session.number);
                    return Err(TOO_SLOW);
                }
            }
        }
    }

    fn call_apart(&self, text: &[u8], file: Option<&[u8]>) -> Result<Reply, &'static str> {
        let until = Instant::now() + self.times.slow_answer;
        let (_turn, _) = self.turn(1, until)?;
        // The service may still be putting away the connection before this one. No request has been sent yet, so try again.
        let patience = until.min(Instant::now() + self.times.message);
        let mut ends = loop {
            match self.connect() {
                Ok(ends) => break ends,
                Err(_) if Instant::now() < patience && !self.stop.wait(Duration::from_millis(20)) => {}
                Err(_) if self.stop.is_requested() => return Err(CLOSING),
                Err(_) => return Err(BUSY),
            }
        };
        let result = self.exchange(&mut ends, text, file, until);
        ends.link.close();
        match result {
            Ok(answer) => answer,
            Err(_) if self.stop.is_requested() => Err(CLOSING),
            Err(_) if Instant::now() >= until => Err(TOO_SLOW),
            Err(_) => Err(LOST),
        }
    }

    /// One request and its answer. The state arrives here too, and tells that the service is still at it.
    fn exchange(&self, ends: &mut Ends, text: &[u8], file: Option<&[u8]>, until: Instant) -> io::Result<Result<Reply, &'static str>> {
        wire::write_message(&mut ends.writer, Kind::Request, text, file, until.min(Instant::now() + self.times.message))?;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match wire::read_message(&mut ends.reader, self.times.quiet.min(left), self.times.message.min(left))? {
                (Kind::Reply, text, file) => return Ok(read_reply(&text, file)),
                (Kind::State | Kind::Config | Kind::Key, ..) => {}
                (Kind::Request, ..) => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
    }

    fn close(&self) {
        self.stop.request();
        let mut calls = lock(&self.calls);
        calls.closed = true;
        calls.session = None;
        for link in calls.links.drain(..).filter_map(|link| link.upgrade()) {
            link.close();
        }
        drop(calls);
        self.calls_changed.notify_all();

        let mut news = lock(&self.news);
        news.closed = true;
        self.news_changed.notify_all();
        if news.caller != Some(thread::current().id()) {
            let _done = self.news_changed.wait_while(news, |news| news.calling);
        }
    }

    fn tell(&self, event: ServiceEvent) {
        lock(&self.news).add(event);
        self.news_changed.notify_all();
    }

    /// Calls the listeners on a thread of its own, so that a slow one holds up neither the pipe nor a call it makes itself.
    fn tell_listeners(&self) {
        let mut listeners: Vec<Listener> = Vec::new();
        lock(&self.news).caller = Some(thread::current().id());
        loop {
            let nothing = |news: &mut News| !news.closed && news.waiting.is_empty() && news.joining.is_empty();
            let mut news = self.news_changed.wait_while(lock(&self.news), nothing).unwrap_or_else(PoisonError::into_inner);
            if news.closed {
                return;
            }
            news.calling = true;
            let events = news.take();
            let joining = std::mem::take(&mut news.joining);
            let now = news.now();
            drop(news);

            let old = listeners.iter().flat_map(|listener| events.iter().map(move |event| (listener, event)));
            let new = joining.iter().flat_map(|listener| now.iter().map(move |event| (listener, event)));
            for (listener, event) in old.chain(new) {
                if lock(&self.news).closed {
                    break;
                }
                // A mistake in a window must not cut the app off from the service.
                let _ = catch_unwind(AssertUnwindSafe(|| listener(event.clone())));
            }
            listeners.extend(joining);
            lock(&self.news).calling = false;
            self.news_changed.notify_all();
        }
    }
}

fn read_reply(text: &[u8], file: Option<Vec<u8>>) -> Result<Reply, &'static str> {
    serde_json::from_slice::<Response>(text).map(|response| (response, file)).map_err(|_| UNREADABLE)
}

type Listener = Box<dyn Fn(ServiceEvent) + Send + Sync>;

/// What the listeners have not heard yet. Never more than a handful: something newer replaces what it makes obsolete.
#[derive(Default)]
struct News {
    closed: bool,
    calling: bool,
    caller: Option<ThreadId>,
    joining: Vec<Listener>,
    waiting: VecDeque<ServiceEvent>,
    /// Connected, disconnected or another version: how it is, and what the listeners heard last.
    status: Option<ServiceEvent>,
    told: Option<ServiceEvent>,
    config: Option<Arc<NoCueConfig>>,
    state: Option<Arc<SystemState>>,
}

fn same_kind(a: Option<&ServiceEvent>, b: &ServiceEvent) -> bool {
    a.is_some_and(|a| discriminant(a) == discriminant(b))
}

impl News {
    fn add(&mut self, event: ServiceEvent) {
        match &event {
            ServiceEvent::State(state) => self.state = Some(state.clone()),
            ServiceEvent::Config(config) => self.config = Some(config.clone()),
            ServiceEvent::Key(_) => {
                self.waiting.push_back(event);
                return;
            }
            status => {
                if same_kind(self.status.as_ref(), status) {
                    return;
                }
                self.status = Some(status.clone());
                (self.config, self.state) = (None, None);
                if !matches!(status, ServiceEvent::Connected) {
                    // All that is still waiting is about a connection that no longer exists.
                    self.waiting.clear();
                    if same_kind(self.told.as_ref(), status) {
                        return;
                    }
                }
            }
        }
        self.waiting.retain(|old| discriminant(old) != discriminant(&event));
        self.waiting.push_back(event);
    }

    /// How many keys are still waiting for the listeners.
    fn keys(&self) -> usize {
        self.waiting.iter().filter(|event| matches!(event, ServiceEvent::Key(_))).count()
    }

    fn take(&mut self) -> VecDeque<ServiceEvent> {
        let events = std::mem::take(&mut self.waiting);
        let is_status = |event: &&ServiceEvent| !matches!(event, ServiceEvent::State(_) | ServiceEvent::Config(_) | ServiceEvent::Key(_));
        if let Some(status) = events.iter().rev().find(is_status) {
            self.told = Some(status.clone());
        }
        events
    }

    /// For a listener that has heard nothing yet.
    fn now(&self) -> Vec<ServiceEvent> {
        let config = self.config.clone().map(ServiceEvent::Config);
        let state = self.state.clone().map(ServiceEvent::State);
        self.status.clone().into_iter().chain(config).chain(state).collect()
    }
}
