// SPDX-License-Identifier: GPL-3.0-or-later
//! Standalone so that the allocator, panic hook and private HID mutex belong to this test alone.
//! Run with `cargo test -j 4 -p nocue-liar -- --nocapture`. Use `long -- --ignored --nocapture` for the soak.
//! NOCUE_LIAR_SEED (decimal) replays a round, NOCUE_LIAR_ROUNDS sets its length.
//! Optional filters are NOCUE_LIAR_PID (hex) and NOCUE_LIAR_STAGE (Clean, Open, Running or Payload).
//! The generator repeats the data and operation choices. Thread interleavings can still vary.
#![forbid(unsafe_code)]

mod bragi;
mod firmware;
mod host;
mod models;
mod transport;
mod watch;

use peak_alloc::PeakAlloc;
use std::{
    env,
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};
use transport::{Random, Stage};
use watch::{CALLS, OPENS, PANICS, Slot};

#[global_allocator]
static MEMORY: PeakAlloc = PeakAlloc;
static TEST: Mutex<()> = Mutex::new(());

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only isolated mutex required")]
fn short() {
    run(1);
}

#[test]
#[ignore = "soak all products with successive seeds"]
fn long() {
    run(32);
}

fn isolate() {
    #[cfg(debug_assertions)]
    assert!(nocue_hid::SharedMutex::isolate_for_tests(), "real Corsair mutex selected, refusing to run");
    #[cfg(not(debug_assertions))]
    panic!("nocue-liar requires a debug build with an isolated mutex");
}

fn run(default_rounds: usize) {
    let _test = TEST.lock().unwrap();
    isolate();
    let initial = env::var("NOCUE_LIAR_SEED").map(|v| v.parse::<u64>().unwrap()).unwrap_or(20261230);
    let rounds = env::var("NOCUE_LIAR_ROUNDS").map(|v| v.parse::<usize>().unwrap()).unwrap_or(default_rounds);
    assert!(rounds > 0);
    let filter = env::var("NOCUE_LIAR_PID").ok().map(|v| u16::from_str_radix(v.trim_start_matches("0x"), 16).unwrap());
    let selected = env::var("NOCUE_LIAR_STAGE").ok();
    let models: Arc<[_]> = models::catalogue().into_iter().filter(|m| filter.is_none_or(|pid| m.pid == pid)).collect();
    assert!(!models.is_empty());
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        PANICS.fetch_add(1, Relaxed);
        previous(info);
    }));
    transport::COVERED.store(0, Relaxed);
    transport::UNSOLICITED.store(0, Relaxed);
    let before = MEMORY.current_usage_as_mb();
    MEMORY.reset_peak_usage();
    let start = Instant::now();
    let count = CALLS.load(Relaxed);
    let opens = OPENS.load(Relaxed);
    let mut warmed = None;
    for round in 0..rounds {
        let seed = initial.wrapping_add(round as u64);
        let mut workers = Vec::new();
        for (i, stage) in [Stage::Clean, Stage::Open, Stage::Running, Stage::Payload].into_iter().enumerate() {
            if selected.as_ref().is_some_and(|s| !s.eq_ignore_ascii_case(&format!("{stage:?}"))) {
                continue;
            }
            let stream = Random(seed ^ (i as u64).rotate_left(32)).next();
            eprintln!("liar seed {seed}, {stage:?} stream {stream}, {} products", models.len());
            let slots = [Slot::default(), Slot::default()];
            let monitor = slots.clone();
            let cases = models.clone();
            let progress = Arc::new(Mutex::new((0u16, Instant::now())));
            let current = progress.clone();
            let worker = thread::spawn(move || {
                for &m in cases.iter() {
                    *current.lock().unwrap() = (m.pid, Instant::now());
                    let case = Random(stream ^ u64::from(m.pid)).next();
                    host::exercise(m, case, stage, &slots);
                }
            });
            workers.push((worker, monitor, progress, stage));
        }
        assert!(!workers.is_empty(), "unknown stage");
        while workers.iter().any(|(w, ..)| !w.is_finished()) {
            for (w, slots, current, stage) in &workers {
                if !w.is_finished() {
                    let (pid, at) = *current.lock().unwrap();
                    assert!(at.elapsed() < Duration::from_secs(12), "stall at {pid:04x} {stage:?} seed {seed}");
                    for s in slots {
                        s.inspect();
                    }
                }
            }
            if PANICS.load(Relaxed) > 0 {
                break;
            }
            assert!(MEMORY.peak_usage_as_mb() - before < 64.0, "simulated devices exceeded the heap budget");
            thread::sleep(Duration::from_millis(5));
        }
        if PANICS.load(Relaxed) > 0 {
            for (_, slots, current, stage) in &workers {
                let pid = current.lock().unwrap().0;
                eprintln!(
                    "NOCUE_LIAR_SEED={seed} NOCUE_LIAR_STAGE={stage:?} NOCUE_LIAR_PID={pid:04x} {} {}",
                    slots[0].describe(),
                    slots[1].describe()
                );
            }
            panic!("a worker or driver panicked");
        }
        for (worker, ..) in workers {
            worker.join().unwrap();
        }
        let retained = MEMORY.current_usage_as_mb() - before;
        assert!(MEMORY.peak_usage_as_mb() - before < 64.0, "heap exceeded its peak budget");
        assert!(retained < 2.0, "retained {retained:.3} MiB of heap");
        assert!(retained - *warmed.get_or_insert(retained) < 0.125, "heap growth after warmup, now {retained:.3} MiB");
    }
    let elapsed = start.elapsed().as_secs_f64();
    let calls = CALLS.load(Relaxed) - count;
    eprintln!(
        "{} products, {} opens, {calls} calls in {elapsed:.3}s ({:.0} calls/s), faults {:04x}, {} unsolicited, heap peak +{:.3} MiB, retained {:+.3} MiB",
        models.len(),
        OPENS.load(Relaxed) - opens,
        calls as f64 / elapsed,
        transport::COVERED.load(Relaxed),
        transport::UNSOLICITED.load(Relaxed),
        MEMORY.peak_usage_as_mb() - before,
        MEMORY.current_usage_as_mb() - before
    );
    if filter.is_none() && selected.is_none() {
        assert_eq!(transport::COVERED.load(Relaxed), transport::ALL, "incomplete fault coverage");
        assert!(transport::UNSOLICITED.load(Relaxed) >= 2048);
    }
    assert_eq!(PANICS.load(Relaxed), 0);
}
