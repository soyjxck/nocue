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
    fn transfer(&self, result: io::Result<usize>) -> io::Result<usize> {
        if self.1.is_set() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        match result {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(io::ErrorKind::TimedOut.into()),
            other => other,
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
        self.0.0.set_read_timeout(until.map(remaining).transpose()?)?;
        match self.0.transfer((&self.0.0).read(b))? {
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
            self.0.0.set_write_timeout(Some(remaining(until)?))?;
            let n = self.0.transfer((&self.0.0).write(b))?;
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
        assert!(Listener::create(&name, true).is_ok());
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
