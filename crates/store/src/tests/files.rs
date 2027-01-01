// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::Instant,
};

use super::ms;
use crate::files;

/// Somebody has Windows wait for his answer before it opens a file for others, and does not answer.
#[test]
fn nobody_waits_for_ever() {
    struct Open(Arc<AtomicBool>);
    impl Drop for Open {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }
    let (closed, gate) = (Arc::<AtomicBool>::default(), Arc::new(Barrier::new(2)));
    let (file, wait) = (Open(closed.clone()), gate.clone());
    let start = Instant::now();
    let work = move || {
        wait.wait();
        file
    };
    assert!(files::in_time(ms(50), work).is_none() && start.elapsed() < ms(1000));
    assert!(!closed.load(SeqCst));
    // Whatever comes too late is closed, so that it is in nobody's way.
    gate.wait();
    while !closed.load(SeqCst) {
        assert!(start.elapsed() < ms(5000));
        thread::sleep(ms(1));
    }
    assert_eq!(files::in_time(ms(5000), || 7), Some(7));
}
