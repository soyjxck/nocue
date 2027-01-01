// SPDX-License-Identifier: GPL-3.0-or-later
//! A short-lived, read-only subscription for the interactive keyboard guide.
use super::usb_id;
use crate::monitor::Backend;
use nocue_core::{
    ipc::ServiceEvent,
    pairing::watch::{LOST, Progress, Target, Watch},
};
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const USAGE: &str =
    "Use nocuectl pairing watch followed by one keyboard cable PID (2B02, 2B0F or 2B21). For other models use nocuectl pairing PID.";
const OUTPUT: &str = "Could not display the pairing instructions.";

fn parse(args: &[String]) -> Result<Target, &'static str> {
    let [pid] = args else { return Err(USAGE) };
    usb_id(pid).and_then(Target::new).ok_or(USAGE)
}

fn guide(target: &Target, out: &mut dyn Write) -> Result<(), &'static str> {
    writeln!(
        out,
        "Check that this is your {} and its original adapter. Keep a spare input device ready.\n\
         Pairing can replace a previous link. If unsure, press Ctrl+C before touching the keyboard.\n\
         Leave the adapter plugged in. Unplug the keyboard cable and select 2.4 GHz.\n\
         If it doesn't reconnect, hold Fn + Delete for two seconds. Keep the keyboard awake.\n\
         Watching for a new pairing for up to two minutes. Ctrl+C stops watching only.",
        target.model().name
    )
    .map_err(|_| OUTPUT)?;
    out.flush().map_err(|_| OUTPUT)
}

type Event = (Duration, ServiceEvent);

fn follow(
    target: &Target,
    mut next: impl FnMut(Duration) -> Option<Event>,
    now: impl Fn() -> Duration,
    out: &mut dyn Write,
) -> Result<Value, &'static str> {
    let mut watch = Watch::new(*target, Duration::ZERO);
    loop {
        let previous = watch.progress();
        let result = match next(watch.until()) {
            Some((at, event)) => watch.hear(&event, at, now()),
            None => match watch.poll(now()) {
                Progress::Stopped(reason) => return Err(reason),
                _ => return Err(LOST),
            },
        };
        if result == previous {
            continue;
        }
        match result {
            Progress::Checking => (),
            Progress::Ready => guide(target, out)?,
            Progress::Observed => {
                writeln!(out, "New keyboard observed. Keep it awake while the receiver checks it again.").map_err(|_| OUTPUT)?;
            }
            Progress::Confirmed(slot) => {
                return Ok(json!({"pairing":{
                    "source":"watch", "pid":format!("{:04X}",target.model().pid),
                    "model":target.model().name, "slot":slot, "association":"confirmed", "connected":true
                }}));
            }
            Progress::Stopped(reason) => return Err(reason),
        }
    }
}

pub fn run(backend: &mut dyn Backend, args: &[String], out: &mut dyn Write) -> Result<Value, String> {
    let target = parse(args)?;
    let origin = Instant::now();
    let (tx, rx) = mpsc::sync_channel(12);
    let lost = Arc::<AtomicBool>::default();
    let interrupted = lost.clone();
    backend.subscribe(Box::new(move |event| {
        if matches!(event, ServiceEvent::Config(_) | ServiceEvent::Key(_)) {
            return;
        }
        // A disconnect also invalidates any confirmation still in the queue.
        if matches!(event, ServiceEvent::Disconnected | ServiceEvent::VersionMismatch) {
            interrupted.store(true, Ordering::Release);
        }
        if tx.try_send((origin.elapsed(), event)).is_err() {
            interrupted.store(true, Ordering::Release);
        }
    }))?;
    let next = |until: Duration| {
        let event = rx.recv_timeout(until.checked_sub(origin.elapsed())?).ok()?;
        (!lost.load(Ordering::Acquire)).then_some(event)
    };
    let result = follow(&target, next, || origin.elapsed(), out)?;
    if lost.load(Ordering::Acquire) {
        return Err(LOST.into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
