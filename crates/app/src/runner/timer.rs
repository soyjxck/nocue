// SPDX-License-Identifier: GPL-3.0-or-later
//! Timers wake on GPUI's scheduler but run the callback on the window thread. No idle polling.
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use gpui::{ForegroundExecutor, Task};

thread_local! {
    static EXECUTOR: RefCell<Option<ForegroundExecutor>> = const { RefCell::new(None) };
}

pub(super) fn set_executor(executor: Option<ForegroundExecutor>) {
    EXECUTOR.set(executor);
}

/// Dropping the task cancels its outstanding wait, including a wake that is already queued.
#[derive(Default)]
pub struct Timer {
    wait: Cell<Option<Task<()>>>,
    #[cfg(any(test, feature = "demo"))]
    token: Cell<Option<std::rc::Rc<()>>>,
}

impl Timer {
    pub fn start(&self, after: Duration, callback: impl FnOnce() + 'static) {
        self.stop();
        if let Some(executor) = EXECUTOR.with_borrow(Clone::clone) {
            self.wait.set(Some(schedule(executor, after, callback)));
        } else {
            #[cfg(any(test, feature = "demo"))]
            {
                let token = std::rc::Rc::new(());
                simulated::schedule(after, Some(std::rc::Rc::downgrade(&token)), callback);
                self.token.set(Some(token));
            }
        }
    }

    pub fn stop(&self) {
        self.wait.set(None);
        #[cfg(any(test, feature = "demo"))]
        self.token.set(None);
    }

    #[cfg(any(test, feature = "demo"))]
    pub fn single_shot(after: Duration, callback: impl FnOnce() + 'static) {
        if let Some(executor) = EXECUTOR.with_borrow(Clone::clone) {
            schedule(executor, after, callback).detach();
        } else {
            simulated::schedule(after, None, callback);
        }
    }
}

fn schedule(executor: ForegroundExecutor, after: Duration, callback: impl FnOnce() + 'static) -> Task<()> {
    let wait = executor.background_executor().timer(after);
    executor.spawn(async move {
        wait.await;
        callback();
    })
}

#[cfg(any(test, feature = "demo"))]
pub use simulated::{advance_timers, reset_timers};

#[cfg(any(test, feature = "demo"))]
mod simulated {
    use std::{cell::RefCell, rc::Weak, time::Duration};

    thread_local! {
        static CLOCK: RefCell<Clock> = RefCell::default();
    }

    #[derive(Default)]
    struct Clock {
        now: Duration,
        pending: Vec<Alarm>,
    }

    struct Alarm {
        at: Duration,
        owner: Option<Weak<()>>,
        callback: Box<dyn FnOnce()>,
    }

    impl Alarm {
        fn live(&self) -> bool {
            self.owner.as_ref().is_none_or(|owner| owner.strong_count() != 0)
        }
    }

    pub(super) fn schedule(after: Duration, owner: Option<Weak<()>>, callback: impl FnOnce() + 'static) {
        CLOCK.with_borrow_mut(|clock| {
            clock.pending.retain(Alarm::live);
            let at = clock.now.saturating_add(after);
            clock.pending.push(Alarm { at, owner, callback: Box::new(callback) });
        });
    }

    pub fn reset_timers() {
        CLOCK.set(Clock::default());
    }

    pub fn advance_timers(step: Duration) {
        CLOCK.with_borrow_mut(|clock| clock.now = clock.now.saturating_add(step));
        loop {
            let next = CLOCK.with_borrow_mut(|clock| {
                let index =
                    clock.pending.iter().enumerate().filter(|(_, alarm)| alarm.at <= clock.now).min_by_key(|(_, alarm)| alarm.at)?.0;
                Some(clock.pending.remove(index))
            });
            let Some(next) = next else { break };
            // The callback may cancel, start or replace any of the timers.
            if next.live() {
                (next.callback)();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn gpui_can_rearm_the_timer_from_its_own_foreground_callback() {
        let cx = gpui::TestAppContext::single();
        set_executor(Some(cx.foreground_executor().clone()));
        let log = Rc::new(Cell::new(0));
        let timer = Rc::new(Timer::default());
        let delay = Duration::from_millis(8);
        timer.start(delay, || panic!("the new wait must replace this one"));
        let weak = Rc::downgrade(&timer);
        let fired = log.clone();
        timer.start(delay, move || {
            fired.set(1);
            if let Some(timer) = weak.upgrade() {
                timer.start(delay, move || fired.set(2));
            }
        });
        cx.run_until_parked();
        assert_eq!(log.get(), 0);
        for count in [1, 2] {
            cx.advance_clock(delay);
            cx.run_until_parked();
            assert_eq!(log.get(), count);
        }
        timer.stop();
        set_executor(None);
        cx.quit();
        cx.run_until_parked();
    }

    #[test]
    fn a_callback_can_cancel_or_replace_another_due_at_the_same_time() {
        reset_timers();
        let log = Rc::new(Cell::new(0));
        let timer = Rc::new(Timer::default());
        let delay = Duration::from_millis(3);
        let other = timer.clone();
        let output = log.clone();
        Timer::single_shot(delay, move || other.start(delay, move || output.set(1)));
        timer.start(delay, || panic!("the first callback replaced me"));
        advance_timers(delay);
        assert_eq!(log.get(), 0);
        advance_timers(delay);
        assert_eq!(log.get(), 1);
        timer.start(delay, || panic!("the owner was dropped"));
        drop(timer);
        advance_timers(delay);
    }
}
