// SPDX-License-Identifier: GPL-3.0-or-later
//! Cross-process exclusion for a transaction. Kernel releases the abstract
//! socket on drop, including process death. This only coordinates noCUE.
use nocue_core::{
    device::{DeviceError, DeviceResult},
    limit::Limit,
};
use std::{
    io,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    },
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
static ISOLATE: AtomicBool = AtomicBool::new(false);
pub struct SharedMutex(String);
// Keep the fd on the acquiring thread so even a forgotten guard is released on thread exit.
thread_local! {static HELD:std::cell::RefCell<std::collections::HashMap<String,UnixDatagram>>=Default::default();}
pub struct Guard<'a> {
    owner: &'a SharedMutex,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        HELD.with_borrow_mut(|m| {
            m.remove(&self.owner.0);
        });
    }
}
impl SharedMutex {
    pub fn isolate_for_tests() -> bool {
        ISOLATE.store(true, Ordering::Relaxed);
        true
    }
    pub fn new(name: &str) -> Self {
        let instance = if ISOLATE.load(Ordering::Relaxed) { std::process::id() } else { 0 };
        Self(format!("nocue.hid.{instance}.{name}"))
    }
    pub fn acquire(&self, wait: Duration, limit: &Limit, closed: &AtomicBool) -> DeviceResult<Option<Guard<'_>>> {
        let addr = SocketAddr::from_abstract_name(&self.0).map_err(|_| DeviceError::not_allowed("Invalid device lock."))?;
        let start = Instant::now();
        loop {
            if closed.load(Ordering::Acquire) {
                return Err(DeviceError::lost("Device closed."));
            }
            limit.check()?;
            match UnixDatagram::bind_addr(&addr) {
                Ok(token) => {
                    HELD.with_borrow_mut(|m| {
                        m.insert(self.0.clone(), token);
                    });
                    return Ok(Some(Guard { owner: self, _thread: Default::default() }));
                }
                Err(e) if e.kind() == io::ErrorKind::AddrInUse && start.elapsed() < wait => {
                    std::thread::sleep(Duration::from_millis(2).min(limit.remaining()))
                }
                _ => return Ok(None),
            }
        }
    }
}
