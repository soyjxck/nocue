// SPDX-License-Identifier: GPL-3.0-or-later
//! One abstract socket per user. Linux releases the name even after a crash.
//! Names are public, so authenticate both endpoints before the wire handshake.
use nocue_core::limit::Stop;
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    io::Errno,
    net::{RecvFlags, SendFlags, recv, send},
    process::geteuid,
};
use std::{
    io,
    net::Shutdown,
    os::fd::{AsRawFd, OwnedFd},
    os::linux::net::SocketAddrExt,
    os::unix::net::{SocketAddr, UnixListener, UnixStream},
    sync::Arc,
    time::{Duration, Instant},
};

fn address(name: &str) -> io::Result<SocketAddr> {
    SocketAddr::from_abstract_name(format!("nocue.{}.{}", geteuid().as_raw(), name))
}
fn peer(s: &UnixStream) -> io::Result<u32> {
    // Across PID namespaces Linux can return zero, which rustix 1.1.7's UCred cannot represent.
    let mut cred = libc::ucred { pid: -1, uid: 0, gid: 0 };
    let size = size_of::<libc::ucred>() as libc::socklen_t;
    let mut len = size;
    // SAFETY: the borrowed socket stays open. The kernel receives a writable ucred of exactly
    // the supplied length and a writable socklen_t. Every bit pattern of its integer fields is valid.
    let result = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if len != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    check_peer(cred.uid, cred.pid)
}

fn check_peer(uid: u32, pid: i32) -> io::Result<u32> {
    if uid != geteuid().as_raw() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // All peers whose processes are invisible share the same per-process connection limit.
    u32::try_from(pid).map_err(|_| io::ErrorKind::InvalidData.into())
}

pub struct Event(Stop, OwnedFd);
impl Event {
    pub fn new() -> io::Result<Self> {
        Ok(Self(Stop::new(), eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?))
    }
    pub fn set(&self) {
        self.0.request();
        // Leave it readable forever, also if shutdown happened just before poll.
        while rustix::io::write(&self.1, &1u64.to_ne_bytes()) == Err(Errno::INTR) {}
    }
    pub fn is_set(&self) -> bool {
        self.0.is_requested()
    }
    pub fn wait(&self, t: Duration) -> bool {
        self.0.wait(t)
    }
}
pub struct Link(UnixStream, Stop);
impl Link {
    /// The socket calls themselves never wait. A slow reader must not restart a send timeout
    /// every time it makes a little room in the socket buffer.
    fn transfer(
        &self,
        interest: PollFlags,
        until: Option<Instant>,
        mut act: impl FnMut() -> rustix::io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            if self.1.is_requested() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if let Some(deadline) = until {
                remaining(deadline)?;
            }
            let result = act();
            if self.1.is_requested() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            match result {
                Err(Errno::INTR) => continue,
                Err(Errno::AGAIN) => {}
                other => return other.map_err(Into::into),
            }
            let timeout = until.map(remaining).transpose()?.map(Timespec::try_from).transpose().map_err(|_| io::ErrorKind::InvalidInput)?;
            match poll(&mut [PollFd::new(&self.0, interest)], timeout.as_ref()) {
                Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
                Ok(_) | Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    pub fn close(&self) {
        self.1.request();
        let _ = self.0.shutdown(Shutdown::Both);
    }
    pub fn wait_closed(&self, t: Duration) -> bool {
        if t.is_zero() { self.1.is_requested() } else { self.1.wait(t) }
    }
}
pub struct Ends {
    pub link: Arc<Link>,
    pub reader: Reader,
    pub writer: Writer,
}
impl Ends {
    fn new(s: UnixStream) -> Self {
        let link = Arc::new(Link(s, Stop::new()));
        Self { reader: Reader(link.clone()), writer: Writer(link.clone()), link }
    }
}
fn remaining(t: Instant) -> io::Result<Duration> {
    t.checked_duration_since(Instant::now()).filter(|t| !t.is_zero()).ok_or(io::ErrorKind::TimedOut.into())
}
pub struct Reader(Arc<Link>);
impl Reader {
    pub fn read(&mut self, b: &mut [u8], until: Option<Instant>) -> io::Result<usize> {
        match self.0.transfer(PollFlags::IN, until, || recv(&self.0.0, &mut *b, RecvFlags::DONTWAIT).map(|(_, n)| n))? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            n => Ok(n),
        }
    }
    pub fn read_exact(&mut self, mut b: &mut [u8], until: Option<Instant>) -> io::Result<()> {
        while !b.is_empty() {
            let n = self.read(b, until)?;
            b = &mut b[n..]
        }
        Ok(())
    }
}
pub struct Writer(Arc<Link>);
impl Writer {
    pub fn write_all(&mut self, mut b: &[u8], until: Instant) -> io::Result<()> {
        while !b.is_empty() {
            let piece = &b[..b.len().min(64 * 1024)];
            let n = self.0.transfer(PollFlags::OUT, Some(until), || send(&self.0.0, piece, SendFlags::DONTWAIT | SendFlags::NOSIGNAL))?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            b = &b[n..]
        }
        Ok(())
    }
}
pub struct Listener(UnixListener, Option<UnixStream>, u32);
impl Listener {
    pub fn create(name: &str, _: bool) -> io::Result<Self> {
        let l = UnixListener::bind_addr(&address(name)?)?;
        l.set_nonblocking(true)?;
        Ok(Self(l, None, 0))
    }
    pub fn accept(&mut self, closing: &Event) -> io::Result<bool> {
        while !closing.is_set() {
            match self.0.accept() {
                Ok((s, _)) => {
                    self.2 = peer(&s)?;
                    self.1 = Some(s);
                    return Ok(true);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let mut wait = [PollFd::new(&self.0, PollFlags::IN), PollFd::new(&closing.1, PollFlags::IN)];
                    match poll(&mut wait, None) {
                        Ok(_) | Err(Errno::INTR) => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }
    pub fn hang_up(&mut self) -> io::Result<()> {
        self.1 = None;
        Ok(())
    }
    pub fn client_process(&self) -> u32 {
        self.2
    }
    pub fn client_session(&self) -> Option<u32> {
        Some(geteuid().as_raw())
    }
    pub fn take_ends(&mut self) -> io::Result<Ends> {
        self.1.take().map(Ends::new).ok_or(io::ErrorKind::NotConnected.into())
    }
}
pub fn connect(name: &str) -> io::Result<(Ends, u32)> {
    // A saturated accept queue must not block client shutdown.
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
    let addr = address(name)?;
    let addr = SocketAddrUnix::new_abstract_name(addr.as_abstract_name().ok_or(io::ErrorKind::InvalidInput)?)?;
    let fd = socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC | SocketFlags::NONBLOCK, None)?;
    match connect(&fd, &addr) {
        // No listener owns this name. Let the client use its ordinary offline backoff.
        Err(Errno::CONNREFUSED) => return Err(io::ErrorKind::NotFound.into()),
        other => other?,
    }
    let s = UnixStream::from(fd);
    let pid = peer(&s)?;
    Ok((Ends::new(s), pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire;
    use std::{io::Read, thread};

    #[test]
    fn a_hidden_pid_still_requires_the_same_uid() {
        let uid = geteuid().as_raw();
        assert_eq!(check_peer(uid, 0).unwrap(), 0);
        assert_eq!(check_peer(uid, -1).unwrap_err().kind(), io::ErrorKind::InvalidData);
        for pid in [0, 1] {
            assert_eq!(check_peer(uid ^ 1, pid).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn a_missing_service_uses_the_offline_backoff() {
        let name = format!("absent.{}", std::process::id());
        assert!(matches!(connect(&name), Err(e) if e.kind() == io::ErrorKind::NotFound));
    }

    #[test]
    fn shutting_down_wakes_an_idle_listener_and_stays_set() {
        let name = format!("idle.{}", std::process::id());
        let mut listener = Listener::create(&name, true).unwrap();
        let closing = Event::new().unwrap();
        thread::scope(|scope| {
            let waiting = scope.spawn(|| listener.accept(&closing));
            thread::sleep(Duration::from_millis(20));
            closing.set();
            assert!(!waiting.join().unwrap().unwrap());
        });
        assert!(!listener.accept(&closing).unwrap());
        // A poll started after shutdown also sees the wakeup.
        assert_eq!(poll(&mut [PollFd::new(&closing.1, PollFlags::IN)], Some(&Timespec::default())).unwrap(), 1);
    }

    #[test]
    fn slow_progress_does_not_extend_a_write_deadline() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut sender = Ends::new(a);
        let reader = thread::spawn(move || {
            let mut buf = [0; 32 * 1024];
            while let Ok(1..) = b.read(&mut buf) {
                thread::sleep(Duration::from_millis(10));
            }
        });
        let data = vec![0; 8 * 1024 * 1024];
        let start = Instant::now();
        let result = sender.writer.write_all(&data, start + Duration::from_millis(100));
        let elapsed = start.elapsed();
        sender.link.close();
        reader.join().unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!((Duration::from_millis(90)..Duration::from_secs(1)).contains(&elapsed), "{elapsed:?}");
    }

    #[test]
    fn credential_handshake_ownership_and_teardown() {
        let name = format!("test.{}", std::process::id());
        let mut listener = Listener::create(&name, true).unwrap();
        assert!(Listener::create(&name, true).is_err());
        let (mut client, pid) = connect(&name).unwrap();
        assert_eq!(pid, std::process::id());
        assert!(listener.accept(&Event::new().unwrap()).unwrap());
        assert_eq!(listener.client_process(), pid);
        let mut server = listener.take_ends().unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        wire::write_greeting(&mut client.writer, wire::VERSION, until).unwrap();
        assert_eq!(wire::read_greeting(&mut server.reader, until).unwrap(), wire::VERSION);
        client.link.close();
        assert!(server.reader.read_exact(&mut [0], Some(until)).is_err());
        drop(listener);
        // A process that another test starts at this very moment holds on to the name until it runs its own program.
        while Listener::create(&name, true).is_err() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    /// Ctrl+Z and `fg` do this to a service in a terminal. Linux then ends a read that has a deadline, although nothing is wrong with the
    /// connection.
    #[test]
    fn a_process_that_was_stopped_and_continued_keeps_its_connection() {
        use rustix::process::{Pid, Signal, kill_process};
        const NAME: &str = "NOCUE_TEST_STOPPED";
        let until = Instant::now() + Duration::from_secs(10);
        // The same test in a process of its own, because every thread of it stands still for a moment.
        if let Ok(name) = std::env::var(NAME) {
            let (mut client, _) = connect(&name).unwrap();
            client.writer.write_all(b"ready", until).unwrap();
            let mut word = [0; 5];
            client.reader.read_exact(&mut word, Some(until)).expect("the rest of the conversation");
            assert_eq!(&word, b"still");
            return;
        }
        let name = format!("stopped.{}", std::process::id());
        let mut listener = Listener::create(&name, true).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "pipe::tests::a_process_that_was_stopped_and_continued_keeps_its_connection"])
            .env(NAME, &name)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        assert!(listener.accept(&Event::new().unwrap()).unwrap());
        let mut server = listener.take_ends().unwrap();
        server.reader.read_exact(&mut [0; 5], Some(until)).unwrap();
        let state = || std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap().rsplit(')').next().unwrap().as_bytes()[1];
        let wait_for = |is_stopped: bool| {
            while (state() == b'T') != is_stopped {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let pid = Pid::from_raw(child.id() as i32).unwrap();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(20));
            kill_process(pid, Signal::STOP).unwrap();
            wait_for(true);
            kill_process(pid, Signal::CONT).unwrap();
            wait_for(false);
        }
        server.writer.write_all(b"still", until).unwrap();
        let end = child.wait_with_output().unwrap();
        assert!(end.status.success(), "{}", String::from_utf8_lossy(&end.stdout));
    }
    #[test]
    fn deadlines_and_bad_handshakes_are_enforced() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut a, mut b) = (Ends::new(a), Ends::new(b));
        let until = Instant::now() + Duration::from_millis(30);
        assert!(wire::read_greeting(&mut a.reader, until).is_err());
        assert!(a.writer.write_all(b"not sent", Instant::now()).is_err());
        let until = Instant::now() + Duration::from_secs(1);
        b.writer.write_all(b"bad hello", until).unwrap();
        assert_eq!(wire::read_greeting(&mut a.reader, until).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
