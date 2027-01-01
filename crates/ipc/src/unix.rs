// SPDX-License-Identifier: GPL-3.0-or-later
//! One abstract socket per user. Linux releases the name even after a crash.
//! Names are public, so authenticate both endpoints before the wire handshake.
use crate::lock;
use rustix::{net::sockopt::socket_peercred, process::geteuid};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::linux::net::SocketAddrExt,
    os::unix::net::{SocketAddr, UnixListener, UnixStream},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

fn address(name: &str) -> io::Result<SocketAddr> {
    SocketAddr::from_abstract_name(format!("nocue.{}.{}", geteuid().as_raw(), name))
}
fn peer(s: &UnixStream) -> io::Result<u32> {
    let cred = socket_peercred(s)?;
    if cred.uid != geteuid() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(cred.pid.as_raw_nonzero().get() as u32)
}
#[derive(Default)]
pub struct Event(Mutex<bool>, Condvar);
impl Event {
    pub fn new() -> io::Result<Self> {
        Ok(Self::default())
    }
    pub fn set(&self) {
        *lock(&self.0) = true;
        self.1.notify_all()
    }
    pub fn is_set(&self) -> bool {
        *lock(&self.0)
    }
    pub fn wait(&self, t: Duration) -> bool {
        let _ = self.1.wait_timeout_while(lock(&self.0), t, |v| !*v);
        self.is_set()
    }
}
pub struct Link(UnixStream, Event);
impl Link {
    /// One read or write. `prepare` sets how long it may take, and fails once there is no time left.
    fn transfer(&self, prepare: impl Fn() -> io::Result<()>, mut act: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
        loop {
            prepare()?;
            let result = act();
            if self.1.is_set() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            match result {
                // A signal, or the process was stopped for a while. The connection is as good as before.
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(io::ErrorKind::TimedOut.into()),
                other => return other,
            }
        }
    }
    pub fn close(&self) {
        self.1.set();
        let _ = self.0.shutdown(Shutdown::Both);
    }
    pub fn wait_closed(&self, t: Duration) -> bool {
        self.1.wait(t)
    }
}
pub struct Ends {
    pub link: Arc<Link>,
    pub reader: Reader,
    pub writer: Writer,
}
impl Ends {
    fn new(s: UnixStream) -> Self {
        let link = Arc::new(Link(s, Event::default()));
        Self { reader: Reader(link.clone()), writer: Writer(link.clone()), link }
    }
}
fn remaining(t: Instant) -> io::Result<Duration> {
    t.checked_duration_since(Instant::now()).filter(|t| !t.is_zero()).ok_or(io::ErrorKind::TimedOut.into())
}
pub struct Reader(Arc<Link>);
impl Reader {
    pub fn read(&mut self, b: &mut [u8], until: Option<Instant>) -> io::Result<usize> {
        let mut stream = &self.0.0;
        match self.0.transfer(|| stream.set_read_timeout(until.map(remaining).transpose()?), || stream.read(b))? {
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
            let mut stream = &self.0.0;
            let n = self.0.transfer(|| stream.set_write_timeout(Some(remaining(until)?)), || stream.write(b))?;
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
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    closing.wait(Duration::from_millis(25));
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
    let addr = SocketAddrUnix::new_abstract_name(addr.as_abstract_name().unwrap())?;
    let fd = socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC | SocketFlags::NONBLOCK, None)?;
    connect(&fd, &addr)?;
    let s = UnixStream::from(fd);
    s.set_nonblocking(false)?;
    let pid = peer(&s)?;
    Ok((Ends::new(s), pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire;
    #[test]
    fn credential_handshake_ownership_and_teardown() {
        let name = format!("test.{}", std::process::id());
        let mut listener = Listener::create(&name, true).unwrap();
        assert!(Listener::create(&name, true).is_err());
        let (mut client, pid) = connect(&name).unwrap();
        assert_eq!(pid, std::process::id());
        assert!(listener.accept(&Event::default()).unwrap());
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
        assert!(listener.accept(&Event::default()).unwrap());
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
