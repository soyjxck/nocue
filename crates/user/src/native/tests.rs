// SPDX-License-Identifier: GPL-3.0-or-later
//! What always runs here only looks at this very process. The rest is there on request, because it needs a desktop.
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        mpsc::{RecvTimeoutError, channel},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nocue_core::{
    config::NoCueConfig,
    ipc::ServiceEvent,
    scene::{Cue, Scene},
    state::SystemState,
};
use windows::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{GetCurrentProcess, GetCurrentThread, GetProcessTimes, GetThreadTimes},
    },
    UI::WindowsAndMessaging::{DestroyWindow, SW_MINIMIZE, SW_SHOWNOACTIVATE, ShowWindow, WS_OVERLAPPEDWINDOW},
};

use super::*;
use crate::{
    User,
    look::{Eyes, Front, file_name},
    tests::fake::{FakeService, Folder, until},
};

fn own_path() -> String {
    std::env::current_exe().unwrap().to_str().unwrap().to_owned()
}

#[test]
fn a_process_is_found_by_its_number_and_by_its_name() {
    let path = path_of(std::process::id()).unwrap();
    assert_eq!(path.to_lowercase(), own_path().to_lowercase());
    let mut own = None;
    each_process(|id, name| {
        if id == std::process::id() {
            own = Some(name.to_owned());
        }
    })
    .unwrap();
    assert_eq!(own.as_deref(), Some(file_name(&path)));
    assert_eq!(path_of(0), None);
    let ids = processes().unwrap();
    assert!(ids.contains(&std::process::id()) && ids.len() > 5);
    let names = [file_name(&path).to_lowercase(), "no such program.exe".into()].into();
    let mut desktop = watch::Desktop::default();
    // The first list looks at everybody, those after that only at whoever is new, and then once more at everybody.
    for _ in 0..30 {
        let running = desktop.running(&names).unwrap();
        assert!(running.contains(&path) && running.iter().all(|one| file_name(one) == file_name(&path)));
    }
}

#[test]
fn windows_says_what_time_it_is_and_how_numbers_look() {
    let WallClock { year, month, day, hour, minute, second, .. } = clock();
    assert!(year >= 2026 && (1..=12).contains(&month) && (1..=31).contains(&day) && hour < 24 && minute < 60 && second < 60);
    let moment = moment();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
    assert!(now - moment.now < 5000 && moment.second < 86_400);
    let (decimal, separator) = signs();
    assert!(!decimal.is_empty() && !separator.is_empty());
    assert!(documents().is_some_and(|folder| folder.is_absolute()));
}

#[test]
fn a_watch_speaks_first_and_ends_with_its_owner() {
    let running = |name: &str| Cue::Running(name.into());
    let own = running(file_name(&own_path()));
    let (heard, words) = channel();
    let alive = Arc::new(());
    let held = alive.clone();
    let tell = move |met| {
        let _ = (&held, heard.send(met));
    };
    let guard = watch(vec![running("no such program.exe"), own.clone()], Box::new(tell)).unwrap();
    assert_eq!(words.recv_timeout(Duration::from_secs(5)).unwrap(), [own]);
    assert_eq!(words.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout), "nothing has changed since");
    assert_eq!(Arc::strong_count(&alive), 2);
    drop(guard);
    until("the thread to end", || Arc::strong_count(&alive) == 1);
}

/// `artifacts/user/station.ps1` runs it where nobody sees its window.
#[test]
#[ignore = "opens a window, so run it on a desktop of its own"]
fn news_from_windows_wakes_the_watch() {
    let over = watch::Event::new().unwrap();
    // A message-only window hears about the monitors as soon as it asks.
    let window = watch::Window::new(true, true).expect("a window that nobody sees");
    let start = Instant::now();
    let mut is_dark = None;
    while is_dark.is_none() && start.elapsed() < Duration::from_secs(3) {
        assert!(watch::wait(&over, None, Some(Duration::from_secs(3))));
        is_dark = watch::listen().is_dark;
    }
    println!("monitors dark: {is_dark:?} after {:?}", start.elapsed());
    assert!(is_dark.is_some());
    drop(window);

    let hooks = watch::Hooks::new();
    let (ready, go) = channel();
    let other = std::thread::spawn(move || {
        // SAFETY: a window of this thread, of a class that Windows brings along, and gone before the thread ends.
        unsafe {
            let window = windows::Win32::UI::WindowsAndMessaging::CreateWindowExW(
                Default::default(),
                w!("Static"),
                w!("noCUE test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            ready.send(Instant::now()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            let _ = ShowWindow(window, SW_MINIMIZE);
            ready.send(Instant::now()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            let _ = DestroyWindow(window);
        }
    });
    go.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    watch::listen();
    let start = Instant::now();
    assert!(watch::wait(&over, None, Some(Duration::from_secs(5))));
    let news = watch::listen();
    println!("the hook woke it after {:?}: {}", start.elapsed(), news.is_stirred);
    assert!(news.is_stirred && start.elapsed() < Duration::from_secs(1));
    other.join().unwrap();
    drop(hooks);
    // And the end wakes it as well.
    let over = Arc::new(over);
    let setter = over.clone();
    let ending = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        setter.set();
    });
    assert!(!watch::wait(&over, None, None));
    ending.join().unwrap();
}

/// How long this thread has kept a processor busy.
fn busy() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [made, ended, kernel, user] = &mut times;
    // SAFETY: four structures of our own, and a pseudo handle that needs no closing.
    unsafe { GetThreadTimes(GetCurrentThread(), made, ended, kernel, user) }.unwrap();
    let ticks = |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

/// Only looks, and only counts: no names. The user goes on working meanwhile. `LOOK_FOR`: seconds.
#[test]
#[ignore = "looks at the desktop of whoever is working on this PC"]
fn how_the_real_desktop_answers() {
    let time = Duration::from_secs(std::env::var("LOOK_FOR").ok().and_then(|text| text.parse().ok()).unwrap_or(50));
    let hooks = watch::Hooks::new();
    let _window = watch::Window::new(true, true);
    let over = watch::Event::new().unwrap();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut note = |what| *seen.entry(what).or_default() += 1;
    let (start, before) = (Instant::now(), busy());
    let (mut looks, mut slowest) = (0, Duration::ZERO);
    let mut desktop = watch::Desktop::default();
    let mut last = desktop.front();
    let mut heard_at = Instant::now();
    while start.elapsed() < time {
        // Woken by Windows or, to see what it doesn't say, every quarter of a second.
        watch::wait(&over, None, Some(Duration::from_millis(250)));
        let news = watch::listen();
        if news.is_stirred {
            note("words from the hooks");
            heard_at = Instant::now();
        }
        if let Some(is_dark) = news.is_dark {
            note(if is_dark { "monitors off" } else { "monitors on" });
        }
        let look = Instant::now();
        let now = desktop.front();
        slowest = slowest.max(look.elapsed());
        looks += 1;
        if now != last {
            note("changes in front");
            if heard_at.elapsed() > Duration::from_millis(600) {
                note("changes that nobody has announced");
            }
            note(match &now {
                Front::Nobody => "nobody",
                Front::Own => "own",
                Front::Frame => "an empty frame",
                Front::Hung => "hung",
                Front::Program { path, .. } if path.contains('\\') => "a program with its path",
                Front::Program { path, .. } if !path.is_empty() => "a program with only its name",
                Front::Program { .. } => "a program without a name",
            });
            last = now;
        }
    }
    println!("{looks} looks in {:?}, {:?} of processor time, the slowest {slowest:?}", start.elapsed(), busy() - before);
    println!("{seen:?}");
    drop(hooks);

    let ids = processes().unwrap();
    println!("{} processes, {} of them say where they are", ids.len(), ids.iter().filter(|id| path_of(**id).is_some()).count());
    let (names, start, before) = (["no such program.exe".into()].into(), Instant::now(), busy());
    desktop.running(&names).unwrap();
    let (first, start) = (start.elapsed(), Instant::now());
    for _ in 1..240 {
        desktop.running(&names).unwrap();
    }
    println!("the first list takes {first:?}, the next ones {:?}, all 240 {:?} of processor time", start.elapsed() / 239, busy() - before);

    let start = Instant::now();
    let programs = crate::programs(32);
    let count = |is_so: fn(&crate::Program) -> bool| programs.iter().filter(|program| is_so(program)).count();
    println!(
        "{} programs with a window in {:?}: {} with an icon, {} with a name of their own, {} from the store",
        programs.len(),
        start.elapsed(),
        count(|program| program.icon.is_some()),
        count(|program| program.name != program.title),
        count(|program| program.path.contains("WindowsApps")),
    );
    let clear = |program: &crate::Program| nocue_core::scene::is_meant(&program.cue(&programs), &program.path);
    println!("{} cues that are only the name of a file", programs.iter().filter(|program| !program.cue(&programs).contains('\\')).count());
    assert!(programs.iter().all(clear));
}

/// Processor time and memory of this process.
fn costs() -> (Duration, usize) {
    let mut times = [FILETIME::default(); 4];
    let [made, ended, kernel, user] = &mut times;
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: structures of our own that are as large as they say, and a pseudo handle that needs no closing.
    unsafe {
        GetProcessTimes(GetCurrentProcess(), made, ended, kernel, user).unwrap();
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut memory).cast(), size).unwrap();
    }
    let ticks = |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    (Duration::from_nanos((ticks(kernel) + ticks(user)) * 100), memory.PrivateUsage)
}

/// With a state every second, as from the service. Watches the desktop of whoever is working on this PC, but shows and presses nothing.
#[test]
#[ignore = "takes a minute, and watches the real desktop"]
fn what_it_costs_while_nothing_happens() {
    let seconds = 16;
    let service = Arc::new(FakeService::default());
    let folder = Folder::new();
    let start = |scenes: Vec<Scene>| {
        service.set(NoCueConfig { scenes, ..Default::default() });
        let user = User::start_in(service.clone(), folder.0.clone());
        user.hear(&ServiceEvent::Connected);
        user.hear(&ServiceEvent::Config(Arc::new(service.config())));
        user
    };
    // Whatever the program itself needs at its start is not the point.
    drop(start(vec![]));
    let all = vec![Cue::Locked, Cue::Dark, Cue::Front("no such program.exe".into()), Cue::Running("no such program.exe".into())];
    for cues in [vec![], all[..3].to_vec(), all] {
        let before = costs();
        let scenes = cues.iter().map(|cue| Scene { id: format!("{cue:?}"), cues: vec![cue.clone()], ..Default::default() }).collect();
        let user = start(scenes);
        let state = Arc::new(SystemState::default());
        std::thread::sleep(Duration::from_millis(500));
        let middle = costs();
        for _ in 0..seconds {
            user.hear(&ServiceEvent::State(state.clone()));
            std::thread::sleep(Duration::from_secs(1));
        }
        let after = costs();
        println!(
            "{} cues: {} KB, {:?} for the start, {:?} of processor time in {seconds} s after that",
            cues.len(),
            (after.1.saturating_sub(before.1)) >> 10,
            middle.0 - before.0,
            after.0 - middle.0,
        );
        user.close();
    }
}
