// SPDX-License-Identifier: GPL-3.0-or-later
//! Cross-process exclusion for a transaction. Kernel releases the abstract
//! socket on drop, including process death. This only coordinates noCUE.
use nocue_core::{
    device::{DeviceError, DeviceResult},
    limit::Limit,
};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    io,
    marker::PhantomData,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    },
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

static ISOLATE: AtomicBool = AtomicBool::new(false);
static QUEUES: Mutex<Option<HashMap<String, Weak<Queue>>>> = Mutex::new(None);

// Keep the fd on the acquiring thread so even a forgotten guard is released on thread exit.
thread_local! { static HELD: RefCell<HashMap<String, UnixDatagram>> = Default::default(); }

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The threads of this process that wait for one name, the one that came first in front. Windows hands a mutex to whoever waits for it.
/// A socket does not, and a thread that takes it again at once would keep all the others out.
#[derive(Default)]
struct Queue {
    waiting: Mutex<(u64, VecDeque<u64>)>,
    changed: Condvar,
}

/// Given up when it is dropped, for whatever reason.
struct Place<'a>(&'a Queue, u64);

impl Queue {
    fn of(name: &str) -> Arc<Self> {
        let mut queues = lock(&QUEUES);
        let queues = queues.get_or_insert_default();
        if let Some(queue) = queues.get(name).and_then(Weak::upgrade) {
            return queue;
        }
        queues.retain(|_, queue| queue.strong_count() > 0);
        let queue = Arc::<Self>::default();
        queues.insert(name.into(), Arc::downgrade(&queue));
        queue
    }

    fn join(&self) -> Place<'_> {
        let mut waiting = lock(&self.waiting);
        waiting.0 += 1;
        let number = waiting.0;
        waiting.1.push_back(number);
        Place(self, number)
    }
}

impl Place<'_> {
    fn is_first(&self) -> bool {
        lock(&self.0.waiting).1.front() == Some(&self.1)
    }

    /// Until something changes here. Another process says nothing when it is done, so the first one looks again soon.
    fn wait(&self, time: Duration) {
        let waiting = lock(&self.0.waiting);
        let pause = if waiting.1.front() == Some(&self.1) { 2 } else { 10 };
        drop(self.0.changed.wait_timeout(waiting, time.min(Duration::from_millis(pause))));
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        lock(&self.0.waiting).1.retain(|number| *number != self.1);
        self.0.changed.notify_all();
    }
}

pub struct SharedMutex {
    name: String,
    queue: Arc<Queue>,
}

/// Held until it is dropped, on the thread that got it.
pub struct Guard<'a> {
    owner: &'a SharedMutex,
    _thread: PhantomData<Rc<()>>,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        HELD.with_borrow_mut(|held| held.remove(&self.owner.name));
        self.owner.queue.changed.notify_all();
    }
}

impl SharedMutex {
    pub fn isolate_for_tests() -> bool {
        ISOLATE.store(true, Ordering::Relaxed);
        true
    }

    pub fn new(name: &str) -> Self {
        let instance = if ISOLATE.load(Ordering::Relaxed) { std::process::id() } else { 0 };
        let name = format!("nocue.hid.{instance}.{name}");
        Self { queue: Queue::of(&name), name }
    }

    /// `None` when somebody else keeps it for longer than `wait`.
    pub fn acquire(&self, wait: Duration, limit: &Limit, closed: &AtomicBool) -> DeviceResult<Option<Guard<'_>>> {
        let addr = SocketAddr::from_abstract_name(&self.name).map_err(|_| DeviceError::not_allowed("Invalid device lock."))?;
        let start = Instant::now();
        let place = self.queue.join();
        loop {
            if closed.load(Ordering::Acquire) {
                return Err(DeviceError::lost("Device closed."));
            }
            limit.check()?;
            if place.is_first() {
                match UnixDatagram::bind_addr(&addr) {
                    Ok(token) => {
                        HELD.with_borrow_mut(|held| held.insert(self.name.clone(), token));
                        return Ok(Some(Guard { owner: self, _thread: PhantomData }));
                    }
                    Err(e) if e.kind() == io::ErrorKind::AddrInUse => {}
                    Err(_) => return Ok(None),
                }
            }
            let left = wait.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            place.wait(left.min(limit.remaining()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    const LONG: Duration = Duration::from_secs(10);

    fn take(mutex: &SharedMutex, wait: Duration) -> Option<Guard<'_>> {
        mutex.acquire(wait, &Limit::time_only(LONG), &AtomicBool::new(false)).unwrap()
    }

    fn named(test: &str) -> SharedMutex {
        SharedMutex::new(&format!("{test}.{}", std::process::id()))
    }

    /// As the lighting of one cooler does to everybody else who has something to say to theirs.
    #[test]
    fn a_thread_that_takes_it_again_at_once_keeps_nobody_out() {
        let (busy, other) = (named("fair"), named("fair"));
        let (start, done) = (Barrier::new(2), AtomicBool::new(false));
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut held = take(&busy, LONG);
                start.wait();
                while !done.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                    drop(held);
                    held = take(&busy, LONG);
                }
            });
            start.wait();
            let served = (0..40).filter(|_| take(&other, Duration::from_millis(100)).is_some()).count();
            done.store(true, Ordering::Relaxed);
            assert_eq!(served, 40);
        });
    }

    #[test]
    fn whoever_came_first_is_served_first_and_whoever_gave_up_holds_up_nobody() {
        let mutex = named("order");
        let served = Mutex::new(vec![]);
        let waiting = |count: usize| {
            let start = Instant::now();
            while lock(&mutex.queue.waiting).1.len() != count {
                assert!(start.elapsed() < LONG);
                thread::sleep(Duration::from_millis(1));
            }
        };
        let held = take(&mutex, LONG).unwrap();
        thread::scope(|scope| {
            for number in 0..4 {
                let (mutex, served) = (&mutex, &served);
                scope.spawn(move || {
                    let patience = if number == 1 { Duration::from_millis(60) } else { LONG };
                    let guard = take(mutex, patience);
                    assert_eq!(guard.is_some(), number != 1);
                    if guard.is_some() {
                        lock(served).push(number);
                    }
                });
                waiting(number + 1);
            }
            waiting(3);
            drop(held);
        });
        assert_eq!(*lock(&served), [0, 2, 3]);
        assert!(take(&mutex, Duration::ZERO).is_some());
    }

    #[test]
    fn a_lock_that_is_taken_is_not_waited_for_longer_than_asked() {
        let mutex = named("patience");
        let _held = take(&mutex, LONG);
        thread::scope(|scope| {
            scope.spawn(|| {
                assert!(take(&mutex, Duration::ZERO).is_none());
                let start = Instant::now();
                assert!(take(&mutex, Duration::from_millis(30)).is_none());
                assert!((30..1000).contains(&start.elapsed().as_millis()));
                let closed = mutex.acquire(LONG, &Limit::time_only(LONG), &AtomicBool::new(true));
                assert!(closed.is_err_and(|e| e.fault == nocue_core::device::Fault::ConnectionLost));
                let late = mutex.acquire(LONG, &Limit::time_only(Duration::from_millis(20)), &AtomicBool::new(false));
                assert!(late.is_err_and(|e| e.fault == nocue_core::device::Fault::Timeout));
            });
        });
    }
}
