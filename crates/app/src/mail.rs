// SPDX-License-Identifier: GPL-3.0-or-later
//! How other threads reach the app. The window's thread never waits for anything: slow work runs elsewhere and posts what is to be
//! done with its result.

use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use crate::app::App;

pub type Step = Box<dyn FnOnce(&mut App) + Send>;

#[derive(Clone)]
pub struct Mail(Arc<Post>);

struct Post {
    steps: Mutex<VecDeque<Step>>,
    wake: Box<dyn Fn() + Send + Sync>,
    /// Off in tests and when drawing pictures: work is then done at once, so that everything happens in the same order every time.
    has_threads: bool,
}

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Mail {
    /// `wake` is called from any thread when there is something to collect.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(Post { steps: Mutex::default(), wake: Box::new(wake), has_threads: true }))
    }

    #[cfg(any(test, debug_assertions, feature = "demo"))]
    pub fn without_threads() -> Self {
        Self(Arc::new(Post { steps: Mutex::default(), wake: Box::new(|| {}), has_threads: false }))
    }

    pub fn post(&self, step: impl FnOnce(&mut App) + Send + 'static) {
        lock(&self.0.steps).push_back(Box::new(step));
        (self.0.wake)();
    }

    pub fn collect(&self) -> Option<Step> {
        lock(&self.0.steps).pop_front()
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.0.steps).is_empty()
    }

    /// Does slow work on a thread of its own, and then something with the result on the window's thread. There is always a result:
    /// if the work itself goes wrong, it is an error like any other.
    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        then: impl FnOnce(&mut App, Result<T, String>) + Send + 'static,
    ) {
        let mail = self.clone();
        let task = move || {
            let result = catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err("Something went wrong in the app.".into()));
            mail.post(move |app| then(app, result));
        };
        if !self.0.has_threads {
            task();
            return;
        }
        // Without memory for another thread the work is done here: a hitch is better than an answer that never comes.
        let task = Arc::new(Mutex::new(Some(task)));
        let theirs = task.clone();
        let take = |slot: &Mutex<Option<_>>| lock(slot).take();
        let started = thread::Builder::new().name("noCUE work".into()).spawn(move || {
            let task = lock(&theirs).take();
            if let Some(task) = task {
                task();
            }
        });
        if started.is_err()
            && let Some(task) = take(&task)
        {
            task();
        }
    }
}
