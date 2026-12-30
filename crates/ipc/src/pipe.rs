// SPDX-License-Identifier: GPL-3.0-or-later
//! Named pipes on which every wait can be ended. With `service.rs` the only unsafe code of this crate.
//!
//! Waiting for a client, reading and writing go on in the background ("overlapped") while the thread waits for the end of the call,
//! the end of its time, or `Link::close` on another thread. Whichever comes first, `run` returns only when Windows has let go of the
//! buffer.

use std::{
    fs::OpenOptions,
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0, WIN32_ERROR},
        Security::{
            Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA, PIPE_ACCESS_DUPLEX,
            ReadFile, SECURITY_ANONYMOUS, SYNCHRONIZE, WriteFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, GetNamedPipeClientSessionId,
                GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
                PIPE_WAIT,
            },
            Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
        },
    },
    core::{PCWSTR, w},
};

use crate::lock;

/// Who may use the pipe, from first to last: nobody over the network; SYSTEM, administrators and the owner everything; and whoever is
/// signed in at this PC may read and write. That leaves out the right to add an instance (4), with which a program could pose as
/// the service. The owner of the service's pipe is the administrators group; only in tests is it an ordinary user.
pub const SECURITY: PCWSTR = w!("D:P(D;;FA;;;NU)(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)(A;;0x100083;;;IU)");

/// What Windows keeps per direction for a side that is not reading yet. Also the most that is written at once.
const BUFFER: usize = 64 * 1024;

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn is(error: &io::Error, code: WIN32_ERROR) -> bool {
    error.raw_os_error() == Some(code.0 as i32)
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "The pipe was closed.")
}

/// Rounded up, or a short rest would turn into a busy loop. Never the value that means "for ever".
fn milliseconds(time: Duration) -> u32 {
    u32::try_from(time.as_nanos().div_ceil(1_000_000)).unwrap_or(INFINITE).min(INFINITE - 1)
}

/// Stays set once it is.
pub struct Event(OwnedHandle);

impl Event {
    pub fn new() -> io::Result<Self> {
        // SAFETY: neither attributes nor a name are passed, only plain values.
        let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
        // SAFETY: the handle is new and belongs to nobody else.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
    }

    pub fn set(&self) {
        // SAFETY: the handle is an event and stays open as long as `self`. Setting one cannot fail then.
        let _ = unsafe { SetEvent(raw(&self.0)) };
    }

    pub fn is_set(&self) -> bool {
        self.wait(Duration::ZERO)
    }

    /// True as soon as it is set, false when the time is up.
    pub fn wait(&self, time: Duration) -> bool {
        // SAFETY: the handle is an event and stays open as long as `self`.
        unsafe { WaitForSingleObject(raw(&self.0), milliseconds(time)) == WAIT_OBJECT_0 }
    }
}

enum Call<'a> {
    Connect,
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

/// One call from start to end, and the number of bytes it moved. `done` must not be in use by another call.
fn run(handle: &OwnedHandle, done: &Event, closing: &Event, until: Option<Instant>, mut call: Call<'_>) -> io::Result<usize> {
    if closing.is_set() {
        return Err(closed());
    }
    // Windows would still move whatever it can move at once.
    if until.is_some_and(|until| until <= Instant::now()) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let handle = raw(handle);
    let mut request = OVERLAPPED { hEvent: raw(&done.0), ..Default::default() };
    let request = &raw mut request;
    // SAFETY: the handle is a pipe opened for overlapped calls. It, the event, `request` and the buffer in `call` all outlive the
    // call: unless it failed at once, nothing below returns before GetOverlappedResult has seen the end of it.
    let started = unsafe {
        match &mut call {
            Call::Connect => ConnectNamedPipe(handle, Some(request)),
            Call::Read(buffer) => ReadFile(handle, Some(buffer), None, Some(request)),
            Call::Write(bytes) => WriteFile(handle, Some(bytes), None, Some(request)),
        }
    };
    if let Err(error) = started.map_err(io::Error::from)
        && !is(&error, ERROR_IO_PENDING)
    {
        return Err(error);
    }

    let time = until.map_or(INFINITE, |until| milliseconds(until.saturating_duration_since(Instant::now())));
    // SAFETY: two events that stay open during the wait.
    let finished = unsafe { WaitForMultipleObjects(&[raw(&done.0), raw(&closing.0)], false, time) } == WAIT_OBJECT_0;
    if !finished {
        // SAFETY: names exactly the call started above. Whether it was still there to cancel shows below.
        let _ = unsafe { CancelIoEx(handle, Some(request)) };
    }
    let mut count = 0;
    // SAFETY: the same handle and request as above. Waits for the end of the call, which a cancelled one reaches at once.
    let result = unsafe { GetOverlappedResult(handle, request, &mut count, true) };
    match result {
        Ok(()) => Ok(count as usize),
        Err(error) if finished => Err(error.into()),
        Err(_) if closing.is_set() => Err(closed()),
        Err(_) => Err(io::ErrorKind::TimedOut.into()),
    }
}

/// An open connection, shared by everyone who may have to end it.
pub struct Link {
    handle: Mutex<Option<Arc<OwnedHandle>>>,
    closing: Event,
}

impl Link {
    /// Ends calls in progress on other threads, and later ones at once. What was written before still reaches the other side.
    pub fn close(&self) {
        self.closing.set();
        // The handle itself closes with the last call that uses it, so its number cannot be given to another file too early.
        lock(&self.handle).take();
    }

    /// Sleeps, but not past the end of the connection. True when it has ended.
    pub fn wait_closed(&self, time: Duration) -> bool {
        self.closing.wait(time)
    }

    fn handle(&self) -> io::Result<Arc<OwnedHandle>> {
        lock(&self.handle).clone().ok_or_else(closed)
    }
}

/// Both directions of a connection. They work at the same time, each on one thread.
pub struct Ends {
    pub link: Arc<Link>,
    pub reader: Reader,
    pub writer: Writer,
}

impl Ends {
    fn new(handle: OwnedHandle) -> io::Result<Self> {
        let link = Arc::new(Link { handle: Mutex::new(Some(Arc::new(handle))), closing: Event::new()? });
        let reader = Reader { link: link.clone(), done: Event::new()? };
        let writer = Writer { link: link.clone(), done: Event::new()? };
        Ok(Self { link, reader, writer })
    }
}

pub struct Reader {
    link: Arc<Link>,
    done: Event,
}

impl Reader {
    /// At least one byte. Without `until` it waits for as long as the connection lasts.
    pub fn read(&mut self, buffer: &mut [u8], until: Option<Instant>) -> io::Result<usize> {
        match run(&*self.link.handle()?, &self.done, &self.link.closing, until, Call::Read(buffer))? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            count => Ok(count),
        }
    }

    pub fn read_exact(&mut self, mut buffer: &mut [u8], until: Option<Instant>) -> io::Result<()> {
        while !buffer.is_empty() {
            let count = self.read(buffer, until)?;
            buffer = buffer.get_mut(count..).unwrap_or_default();
        }
        Ok(())
    }
}

pub struct Writer {
    link: Arc<Link>,
    done: Event,
}

impl Writer {
    pub fn write_all(&mut self, bytes: &[u8], until: Instant) -> io::Result<()> {
        // In pieces, because Windows sets aside memory of its own for whatever is not read at once.
        for mut piece in bytes.chunks(BUFFER) {
            while !piece.is_empty() {
                match run(&*self.link.handle()?, &self.done, &self.link.closing, Some(until), Call::Write(piece))? {
                    0 => return Err(io::ErrorKind::WriteZero.into()),
                    count => piece = piece.get(count..).unwrap_or_default(),
                }
            }
        }
        Ok(())
    }
}

/// The server's end before a client has come. The name of the pipe exists as long as one of these or a connection does.
pub struct Listener {
    handle: OwnedHandle,
    done: Event,
}

impl Listener {
    /// The first one fails when the name exists already, so the service never joins a pipe that another program set up.
    pub fn create(name: &str, first: bool) -> io::Result<Self> {
        let path: Vec<u16> = path(name).encode_utf16().chain([0]).collect();
        let once = if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { Default::default() };
        let mut security = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a constant text that ends in zero goes in. What comes out is freed below, on the only way there is.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(SECURITY, SDDL_REVISION_1, &mut security, None) }?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: the name ends in zero, and it and the attributes outlive the call.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(path.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | once,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUFFER as u32,
                BUFFER as u32,
                0,
                Some(&attributes),
            )
        };
        let error = io::Error::last_os_error();
        // SAFETY: allocated by the conversion above and not used any more.
        unsafe { LocalFree(Some(HLOCAL(security.0))) };
        if handle.is_invalid() {
            return Err(error);
        }
        // SAFETY: the handle is new and belongs to nobody else.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        Ok(Self { handle, done: Event::new()? })
    }

    /// Waits for a client. False when `closing` was set instead.
    pub fn accept(&mut self, closing: &Event) -> io::Result<bool> {
        loop {
            match run(&self.handle, &self.done, closing, None, Call::Connect) {
                Ok(_) => return Ok(true),
                Err(_) if closing.is_set() => return Ok(false),
                // Came before we asked.
                Err(error) if is(&error, ERROR_PIPE_CONNECTED) => return Ok(true),
                // Came and went before we asked.
                Err(error) if is(&error, ERROR_NO_DATA) => self.hang_up()?,
                Err(error) => return Err(error),
            }
        }
    }

    /// Throws the client out. After that, `accept` can wait for another one.
    pub fn hang_up(&mut self) -> io::Result<()> {
        // SAFETY: the server's end of a pipe, with no call in progress on it.
        Ok(unsafe { DisconnectNamedPipe(raw(&self.handle)) }?)
    }

    /// The process that opened the other end. Good enough for counting, not for deciding who may do what.
    pub fn client_process(&self) -> u32 {
        let mut process = 0;
        // SAFETY: an open pipe, and a number that is written during the call.
        let _ = unsafe { GetNamedPipeClientProcessId(raw(&self.handle), &mut process) };
        process
    }

    /// The Windows session of that process, as Windows itself says. `None` if nobody can tell.
    pub fn client_session(&self) -> Option<u32> {
        let mut session = 0;
        // SAFETY: an open pipe, and a number that is written during the call.
        unsafe { GetNamedPipeClientSessionId(raw(&self.handle), &mut session) }.is_ok().then_some(session)
    }

    pub fn into_ends(self) -> io::Result<Ends> {
        Ends::new(self.handle)
    }

    /// The rights that Windows really gave the pipe, as text.
    #[cfg(test)]
    pub fn security(&self) -> String {
        use windows::{
            Win32::Security::{
                Authorization::{ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SE_KERNEL_OBJECT},
                DACL_SECURITY_INFORMATION,
            },
            core::PWSTR,
        };
        let (mut security, mut text) = (PSECURITY_DESCRIPTOR::default(), PWSTR::null());
        // SAFETY: an open pipe, and two results that are used only after success. A test may leave them allocated.
        unsafe {
            GetSecurityInfo(raw(&self.handle), SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION, None, None, None, None, Some(&mut security))
                .ok()
                .unwrap();
            let wanted = DACL_SECURITY_INFORMATION;
            ConvertSecurityDescriptorToStringSecurityDescriptorW(security, SDDL_REVISION_1, wanted, &mut text, None).unwrap();
            text.to_string().unwrap()
        }
    }
}

/// The client's end, and the process that set up the pipe.
pub fn connect(name: &str) -> io::Result<(Ends, u32)> {
    let file = OpenOptions::new()
        .access_mode((FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE).0)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OVERLAPPED.0)
        // Whoever is on the other side can neither act in our name nor find out who we are.
        .security_qos_flags(SECURITY_ANONYMOUS.0)
        .open(path(name))?;
    let handle = OwnedHandle::from(file);
    let mut process = 0;
    // SAFETY: an open pipe, and a number that is written during the call.
    unsafe { GetNamedPipeServerProcessId(raw(&handle), &mut process) }?;
    Ok((Ends::new(handle)?, process))
}

fn path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}
