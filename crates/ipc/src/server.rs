// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::HashMap,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nocue_core::{
    config::NoCueConfig,
    ipc::{Handler, MAX_MEDIA_BYTES, MAX_MESSAGE_BYTES, Reply, Request, Response},
    key::{Hands, KeyNews},
    store::Log,
};

use crate::{
    lock,
    pipe::{Ends, Event, Link, Listener, Reader, Writer},
    wire::{self, Kind, VERSION},
};

pub(crate) const PIPE: &str = "noCUE.Service";

const NOT_UNDERSTOOD: &str = "The service does not know this request. Update noCUE, so that the app and the service are the same version.";
const NO_PICTURE: &str = "Choose a picture of up to 32 MB.";
const FAILED: &str = "The service could not do that. Try again, and restart the PC if it keeps happening.";

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub per_process: usize,
    pub total: usize,
    /// Requests per second on one connection. More than that have to wait.
    pub requests: u32,
    /// Live colours travel one zone at a time, on the same connection as ordinary requests.
    pub updates: u32,
    pub greeting: Duration,
    /// For a message that has begun to arrive, without its picture.
    pub message: Duration,
    /// For a picture, in either direction.
    pub file: Duration,
    /// For a message that a client has to take.
    pub push: Duration,
    /// For a key that an app has to press. Whoever turns a dial does not wait for an app that hangs.
    pub key: Duration,
    /// Between two states.
    pub pause: Duration,
}

impl Limits {
    pub const SERVICE: Self = Self {
        per_process: 3,
        total: 32,
        requests: 64,
        updates: 64 * 32,
        greeting: Duration::from_secs(3),
        message: Duration::from_secs(5),
        file: Duration::from_secs(20),
        push: Duration::from_secs(5),
        key: Duration::from_millis(500),
        pause: Duration::from_secs(1),
    };
}

/// Configuration announcements and replies must agree on what the client saw last.
struct Outgoing {
    pipe: Writer,
    sent: Option<Arc<NoCueConfig>>,
}

/// The app on one connection, for as long as that lasts.
struct App {
    shared: Arc<Shared>,
    link: Arc<Link>,
    writer: Arc<Mutex<Outgoing>>,
    session: u32,
}

impl Hands for App {
    fn session(&self) -> u32 {
        self.session
    }

    fn tell(&self, news: &KeyNews) -> bool {
        let Ok(text) = serde_json::to_vec(news) else { return false };
        let is_told = self.is_there()
            && wire::write_message(&mut lock(&self.writer).pipe, Kind::Key, &text, None, Instant::now() + self.shared.limits.key).is_ok();
        if !is_told {
            // Half a message, perhaps, or a key that is down and never comes up. The app starts again from the beginning.
            self.link.close();
        }
        is_told
    }

    fn is_there(&self) -> bool {
        !self.link.wait_closed(Duration::ZERO)
    }
}

/// The service's side of the pipe. Dropping it ends every connection, but a request that is being carried out may go on for a while.
pub struct Server {
    shared: Arc<Shared>,
    listener: Option<JoinHandle<()>>,
}

struct Shared {
    name: String,
    handler: Arc<dyn Handler>,
    log: Arc<dyn Log>,
    limits: Limits,
    closing: Event,
    clients: Mutex<Clients>,
    left: Condvar,
}

#[derive(Default)]
struct Clients {
    count: u64,
    present: HashMap<u64, Client>,
    pictures: usize,
}

/// More idle clients must not multiply the memory available for 32 MB pictures.
/// Keep a place from before the first allocation through the last byte of the reply.
struct Picture<'a>(&'a Shared);

impl<'a> Picture<'a> {
    fn take(shared: &'a Shared) -> io::Result<Self> {
        const MAX_PICTURES: usize = 8;
        let (mut clients, _) = shared
            .left
            .wait_timeout_while(lock(&shared.clients), shared.limits.file, |clients| {
                clients.pictures >= MAX_PICTURES && !shared.closing.is_set()
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if shared.closing.is_set() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if clients.pictures >= MAX_PICTURES {
            return Err(io::ErrorKind::TimedOut.into());
        }
        clients.pictures += 1;
        Ok(Self(shared))
    }
}

impl Drop for Picture<'_> {
    fn drop(&mut self) {
        lock(&self.0.clients).pictures -= 1;
        self.0.left.notify_all();
    }
}

struct Client {
    process: u32,
    link: Arc<Link>,
}

impl Server {
    /// Serves the app until dropped. When another program holds the name of the pipe, it keeps trying until it gets it.
    pub fn start(handler: Arc<dyn Handler>, log: Arc<dyn Log>) -> Result<Self, String> {
        Self::start_as(PIPE, handler, log)
    }

    /// For tests and console mode. `Client::new` finds only the installed service, so use `Client::without_check` with this.
    pub fn start_as(name: &str, handler: Arc<dyn Handler>, log: Arc<dyn Log>) -> Result<Self, String> {
        Self::with(name, handler, log, Limits::SERVICE)
    }

    pub(crate) fn with(name: &str, handler: Arc<dyn Handler>, log: Arc<dyn Log>, limits: Limits) -> Result<Self, String> {
        let failed = |error: io::Error| format!("The connection for the app could not be set up: {error}");
        let shared = Arc::new(Shared {
            name: name.into(),
            handler,
            log,
            limits,
            closing: Event::new().map_err(failed)?,
            clients: Mutex::default(),
            left: Condvar::new(),
        });
        // Right here if possible, so that the app can connect as soon as this returns.
        #[cfg(target_os = "linux")]
        let first = Some(Listener::create(name, true).map_err(failed)?);
        #[cfg(windows)]
        let first = Listener::create(name, true).ok();
        let listener = spawn("noCUE pipe", {
            let shared = shared.clone();
            move || listen(&shared, first)
        });
        Ok(Self { listener: Some(listener.map_err(failed)?), shared })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.closing.set();
        // First the listener, which could still let someone in.
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
        let clients = lock(&self.shared.clients);
        self.shared.left.notify_all();
        for client in clients.present.values() {
            client.link.close();
        }
        // A request that is being carried out cannot be interrupted from here. It ends by itself and finds nobody to answer.
        let _ = self.shared.left.wait_timeout_while(clients, Duration::from_secs(1), |clients| !clients.present.is_empty());
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<JoinHandle<()>> {
    thread::Builder::new().name(name.into()).spawn(work)
}

fn listen(shared: &Arc<Shared>, mut first: Option<Listener>) {
    let mut listener = loop {
        match first.take().map_or_else(|| Listener::create(&shared.name, true), Ok) {
            Ok(listener) => break listener,
            Err(error) => shared.log.problem(&format!("The app cannot connect. Another program may use the name of noCUE's pipe: {error}")),
        }
        if shared.closing.wait(Duration::from_millis(500)) {
            return;
        }
    };
    loop {
        let came = match listener.accept(&shared.closing) {
            Ok(true) => admit(shared, &mut listener),
            Ok(false) => return,
            Err(error) => Err(error),
        };
        // Whatever went wrong, this listener stays. If it closed before there is another one, the name would be free for anyone.
        if let Err(error) = came {
            shared.log.problem(&format!("A program could not connect to noCUE's pipe: {error}"));
            if listener.hang_up().is_err()
                && let Ok(next) = Listener::create(&shared.name, false)
            {
                listener = next;
            }
            if shared.closing.wait(Duration::from_millis(100)) {
                return;
            }
        }
    }
}

/// Turns the listener into a connection, and puts a new one in its place first.
fn admit(shared: &Arc<Shared>, listener: &mut Listener) -> io::Result<()> {
    let process = listener.client_process();
    let session = listener.client_session();
    {
        let clients = lock(&shared.clients);
        let same = clients.present.values().filter(|client| client.process == process).count();
        if same >= shared.limits.per_process || clients.present.len() >= shared.limits.total {
            drop(clients);
            shared.log.problem("A program was turned away: too many connections to noCUE's pipe.");
            return listener.hang_up();
        }
    }
    #[cfg(windows)]
    let next = Listener::create(&shared.name, false)?;
    #[cfg(target_os = "linux")]
    let ends = listener.take_ends()?;
    #[cfg(windows)]
    let ends = std::mem::replace(listener, next).into_ends()?;
    let seat = Seat::take(shared, process, &ends.link);
    spawn("noCUE pipe client", move || serve(&seat, ends, session)).map(drop)
}

/// A client's place among the few there are. Kept until its thread has ended, even when the client left long before: someone who
/// asks for something slow and hangs up, again and again, must not pile up work.
struct Seat {
    shared: Arc<Shared>,
    number: u64,
}

impl Seat {
    fn take(shared: &Arc<Shared>, process: u32, link: &Arc<Link>) -> Self {
        let mut clients = lock(&shared.clients);
        let number = clients.count;
        clients.count += 1;
        clients.present.insert(number, Client { process, link: link.clone() });
        Self { shared: shared.clone(), number }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(client) = lock(&self.shared.clients).present.remove(&self.number) {
            client.link.close();
        }
        self.shared.left.notify_all();
    }
}

fn serve(seat: &Seat, ends: Ends, session: Option<u32>) {
    let shared = &seat.shared;
    let Ends { link, mut reader, mut writer } = ends;
    let until = Instant::now() + shared.limits.greeting;
    let Ok(version) = wire::read_greeting(&mut reader, until) else { return };
    // Also to another version, so that the app can tell its user.
    if wire::write_greeting(&mut writer, VERSION, until).is_err() || version != VERSION {
        return;
    }
    let writer = Arc::new(Mutex::new(Outgoing { pipe: writer, sent: None }));
    let pusher = spawn("noCUE pipe news", {
        let (shared, link, writer) = (shared.clone(), link.clone(), writer.clone());
        move || {
            let _ = push(&shared, &link, &writer);
            // Also when the client only stopped taking what it is sent.
            link.close();
        }
    });
    if let Ok(pusher) = pusher {
        let _ = answer(shared, &link, &mut reader, &writer, session);
        link.close();
        let _ = pusher.join();
    }
}

/// Sends the settings when they changed, and the state all the time. This is also how a client that died or hangs is noticed.
fn push(shared: &Shared, link: &Link, writer: &Mutex<Outgoing>) -> io::Result<()> {
    loop {
        {
            // Asked for only when it is our turn to write. Otherwise a change and its answer could overtake the settings from before
            // it, and the client would hear about the old ones last.
            let mut writer = lock(writer);
            if let Ok((config, state)) = catch_unwind(AssertUnwindSafe(|| (shared.handler.ready_config(), shared.handler.state()))) {
                if let Some(config) = config
                    && !writer.sent.as_ref().is_some_and(|sent| Arc::ptr_eq(sent, &config))
                {
                    send(shared, &mut writer.pipe, Kind::Config, serde_json::to_vec(&*config))?;
                    writer.sent = Some(config);
                }
                send(shared, &mut writer.pipe, Kind::State, serde_json::to_vec(&*state))?;
            }
        }
        if link.wait_closed(shared.limits.pause) {
            return Ok(());
        }
    }
}

fn send(shared: &Shared, writer: &mut Writer, kind: Kind, text: serde_json::Result<Vec<u8>>) -> io::Result<()> {
    match text {
        Ok(text) if text.len() <= MAX_MESSAGE_BYTES => wire::write_message(writer, kind, &text, None, Instant::now() + shared.limits.push),
        _ => {
            shared.log.problem("The state or the settings do not fit in a message to the app.");
            Ok(())
        }
    }
}

struct Budget {
    start: Instant,
    used: u32,
    limit: u32,
}

impl Budget {
    fn new(limit: u32) -> Self {
        Self { start: Instant::now(), used: 0, limit }
    }

    // Wait only when the next request of this kind actually arrives. Exhausting one
    // budget must not delay a request that can still use the other one.
    fn admit(&mut self, link: &Link) -> bool {
        let second = Duration::from_secs(1);
        if self.used >= self.limit && link.wait_closed(second.saturating_sub(self.start.elapsed())) {
            return false;
        }
        if self.start.elapsed() >= second {
            self.start = Instant::now();
            self.used = 0;
        }
        self.used += 1;
        true
    }
}

/// One request after the other: the next one is read only when the last answer has been taken. So a connection never holds more than
/// one picture, and a client that asks faster than it reads waits for itself. An error is the end of the connection.
fn answer(
    shared: &Arc<Shared>,
    link: &Arc<Link>,
    reader: &mut Reader,
    writer: &Arc<Mutex<Outgoing>>,
    session: Option<u32>,
) -> io::Result<()> {
    let limits = &shared.limits;
    let (mut requests, mut updates) = (Budget::new(limits.requests), Budget::new(limits.updates));
    loop {
        let incoming = receive(shared, reader)?;
        let budget = if incoming.streaming { &mut updates } else { &mut requests };
        if !budget.admit(link) {
            return Ok(());
        }
        let _picture = match &incoming.request {
            Ok(Request::AddMedia { .. } | Request::GetMedia { .. }) => Some(Picture::take(shared)?),
            _ => None,
        };
        let (response, file) = match incoming.request {
            Ok(request @ (Request::Hands(_) | Request::Cued(_) | Request::CuedSince(_))) => {
                if let Some(session) = session {
                    let app = Arc::new(App { shared: shared.clone(), link: link.clone(), writer: writer.clone(), session });
                    let _ = catch_unwind(AssertUnwindSafe(|| match request {
                        Request::Hands(jobs) => shared.handler.lend(app, jobs),
                        Request::Cued(scenes) => shared.handler.cued(app, scenes),
                        Request::CuedSince(scenes) => shared.handler.cued_since(app, scenes),
                        _ => {}
                    }));
                }
                (Response::Done, None)
            }
            Ok(request) => {
                let file = (incoming.file > 0).then(|| wire::read_part(reader, incoming.file, Instant::now() + limits.file)).transpose()?;
                handle(shared, session, request, file)
            }
            Err(refusal) => (Response::Error(refusal.into()), None),
        };
        let (text, file) = match serde_json::to_vec(&response) {
            Ok(text) if text.len() <= MAX_MESSAGE_BYTES && file.as_ref().is_none_or(|file| file.len() <= MAX_MEDIA_BYTES) => (text, file),
            _ => {
                shared.log.problem("An answer does not fit in a message to the app.");
                (serde_json::to_vec(&Response::Error(FAILED.into()))?, None)
            }
        };
        let time = if file.is_some() { limits.file } else { limits.push };
        let mut writer = lock(writer);
        wire::write_message(&mut writer.pipe, Kind::Reply, &text, file.as_deref(), Instant::now() + time)?;
        if matches!(response, Response::Config(_)) {
            // A newer push may have overtaken this reply while the handler ran. The next
            // push must publish the current settings even if their Arc hasn't changed.
            writer.sent = None;
        }
    }
}

/// A validated request header. Reserve space for a picture before reading it.
struct Incoming {
    request: Result<Request, &'static str>,
    file: usize,
    streaming: bool,
}

/// There is no limit on the wait for a request to begin: `push` ends the connection when the client is gone.
fn receive(shared: &Shared, reader: &mut Reader) -> io::Result<Incoming> {
    let limits = &shared.limits;
    let head = wire::read_head(reader, None, limits.message)?;
    if head.kind != Kind::Request {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let text = wire::read_part(reader, head.text, Instant::now() + limits.message)?;
    let request = match (wire::parse_request(&text), head.file) {
        (Some(request @ Request::RestoreIfUnchanged(_)), 1..=MAX_MESSAGE_BYTES) | (Some(request @ Request::AddMedia { .. }), 1..) => {
            Ok(request)
        }
        // Nobody asked for these bytes, so nobody reads them.
        (_, 1..) => return Err(io::ErrorKind::InvalidData.into()),
        (Some(Request::AddMedia { .. }), 0) => Err(NO_PICTURE),
        (Some(Request::RestoreIfUnchanged(_)) | None, 0) => Err(NOT_UNDERSTOOD),
        (Some(request), 0) => Ok(request),
    };
    // A 4,096-pixel zone fits comfortably. Large padded messages still use the ordinary limit.
    let streaming = head.text <= 64 * 1024 && matches!(request, Ok(Request::StreamZone { .. }));
    Ok(Incoming { request, file: head.file, streaming })
}

fn handle(shared: &Shared, session: Option<u32>, request: Request, file: Option<Vec<u8>>) -> Reply {
    if shared.closing.is_set() {
        return (Response::Error(FAILED.into()), None);
    }
    catch_unwind(AssertUnwindSafe(|| shared.handler.handle_from(session, request, file))).unwrap_or_else(|_| {
        shared.log.problem("A request from the app ended in an internal error.");
        (Response::Error(FAILED.into()), None)
    })
}
