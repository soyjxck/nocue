// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{Cooler, attempt, ms, platform};
use nocue_core::{
    device::{CoolerRescue, Handback, Which},
    limit::Limit,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::Instant,
};

/// The coolers of all families, for whoever has to see to every one of them.
pub(crate) struct Everyone {
    families: Vec<Arc<dyn Cooler>>,
    /// Which family runs on the caller. Rotate in case Windows cannot start any more threads.
    next: AtomicUsize,
    retry_until: Option<Instant>,
}

impl Everyone {
    pub fn new(families: Vec<Arc<dyn Cooler>>) -> Self {
        for family in &families {
            family.set_rescue_priority(platform::priority);
        }
        Self { families, next: 0.into(), retry_until: None }
    }

    /// After a crash a resetting cooler can be absent on the first scan, even if a second cooler is already there.
    pub fn recovering(families: Vec<Arc<dyn Cooler>>) -> Self {
        Self { retry_until: Some(Instant::now() + ms(1300)), ..Self::new(families) }
    }

    /// Each family gets the same deadline, including when the only cooler known to need help has a stuck driver. Join even a stuck
    /// call so the watchdog can see it, and so repeated attempts cannot leave an unbounded number of threads behind.
    fn parallel(&self, limit: &Limit, work: impl Fn(&dyn Cooler) -> Handback + Sync) -> Handback {
        if limit.check().is_err() {
            return Handback::Failed;
        }
        let first = self.next.fetch_add(1, SeqCst) % self.families.len().max(1);
        let (before, after) = self.families.split_at(first);
        let ask = |family: &Arc<dyn Cooler>| {
            if limit.check().is_err() {
                return Handback::Failed;
            }
            attempt(|| work(&**family)).unwrap_or(Handback::Failed)
        };
        thread::scope(|scope| {
            let mut here = Vec::new();
            let mut workers = Vec::new();
            for (index, family) in after.iter().chain(before).enumerate() {
                if index != 0
                    && let Ok(worker) = thread::Builder::new().name("hand back".into()).spawn_scoped(scope, || {
                        platform::priority();
                        ask(family)
                    })
                {
                    workers.push(worker);
                } else {
                    // A thread that Windows refuses must not cost a cooler its chance.
                    here.push(family);
                }
            }
            let mut result = here.into_iter().map(ask).fold(Handback::NoCooler, together);
            for worker in workers {
                result = together(result, worker.join().unwrap_or(Handback::Failed));
            }
            if limit.check().is_err() { Handback::Failed } else { result }
        })
    }
}

impl CoolerRescue for Everyone {
    fn hand_back(&self, which: Which, limit: &Limit) -> Handback {
        let retry = self.retry_until.is_some_and(|until| Instant::now() < until);
        // The watchdog grants the entire listening interval in one call. If another family is
        // stuck enumerating devices, there may be no second call to finish listening on this one.
        let independent = self.families.len() > 1 && matches!(which, Which::Silent { patience, .. } if patience < limit.remaining());
        let result = self.parallel(limit, |family| {
            loop {
                let answer = family.hand_back(which, limit);
                if !independent || answer != Handback::Listening || limit.remaining() <= ms(50) || limit.is_stopped() {
                    break answer;
                }
                thread::sleep(ms(50));
            }
        });
        match result {
            Handback::Done { .. } | Handback::Controlled if retry => Handback::Listening,
            result => result,
        }
    }

    fn hand_back_one(&self, id: &str, limit: &Limit) -> Handback {
        self.parallel(limit, |family| family.hand_back_one(id, limit))
    }

    fn is_concerned(&self) -> bool {
        self.families.iter().any(|family| family.is_concerned())
    }

    fn permit(&self, control: Option<&BTreeMap<String, bool>>) {
        self.families.iter().for_each(|family| family.permit(control));
    }

    fn recover(&self, pending: &std::collections::BTreeSet<String>) {
        self.families.iter().for_each(|family| family.recover(pending));
    }

    fn remember_identities(&self, ids: &std::collections::BTreeSet<String>) {
        for family in &self.families {
            family.remember_identities(ids);
        }
    }

    fn confirmed_handbacks(&self) -> Vec<String> {
        self.families.iter().flat_map(|family| family.confirmed_handbacks()).collect()
    }

    fn forget_absent(&self, id: &str) -> bool {
        self.families.iter().any(|family| family.forget_absent(id))
    }

    fn distrust(&self) {
        self.families.iter().for_each(|family| family.distrust());
    }
}

/// What two of them have to say together. The worst news counts.
fn together(a: Handback, b: Handback) -> Handback {
    let rank = |result| match result {
        Handback::Failed => 4,
        Handback::Listening => 3,
        Handback::Controlled => 2,
        Handback::Done { .. } => 1,
        Handback::NoCooler => 0,
    };
    match (a, b) {
        (Handback::Done { rescued: a }, Handback::Done { rescued: b }) => Handback::Done { rescued: a || b },
        _ if rank(b) > rank(a) => b,
        _ => a,
    }
}
