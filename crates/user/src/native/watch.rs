// SPDX-License-Identifier: GPL-3.0-or-later
//! A thread that sleeps until Windows has something to say, and looks around then.
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    io,
    mem::take,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::addr_of,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use nocue_core::scene::Cue;
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, LRESULT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification, UnregisterPowerSettingNotification},
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTSFreeMemory, WTSINFOEXW,
                WTSQuerySessionInformationW, WTSRegisterSessionNotification, WTSSessionInfoEx, WTSUnRegisterSessionNotification,
            },
            SystemServices::GUID_SESSION_DISPLAY_STATUS,
            Threading::{CreateEventW, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, SetEvent, WaitForSingleObject},
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            WindowsAndMessaging::{
                CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_SWITCHSTART, GetForegroundWindow, HWND_MESSAGE, MSG, MWMO_INPUTAVAILABLE,
                MsgWaitForMultipleObjectsEx, PBT_POWERSETTINGCHANGE, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW,
                WINDOW_EX_STYLE, WINDOW_STYLE, WINEVENT_OUTOFCONTEXT, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSEXW,
                WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
            },
        },
    },
    core::{PCWSTR, PWSTR, w},
};

use super::{FRAME, class_of, each_process, handle, open, path_of, process_in_frame, process_of, processes};
use crate::look::{Eyes, Front, Look, file_name};

/// Says which of these cues are met, first at the beginning and then whenever that changes, until the answer is dropped.
pub(crate) fn watch(cues: Vec<Cue>, tell: crate::user::Tell) -> io::Result<Box<dyn Send>> {
    let over = Arc::new(Event::new()?);
    let watch = Watch(over.clone());
    thread::Builder::new().name("noCUE scenes".into()).spawn(move || keep_watch(cues, &over, tell))?;
    Ok(Box::new(watch))
}

struct Watch(Arc<Event>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.set();
    }
}

/// Once set, it stays set.
pub(super) struct Event(OwnedHandle);

impl Event {
    pub fn new() -> io::Result<Self> {
        // SAFETY: the handle is new and belongs to nobody else.
        unsafe { Ok(Self(OwnedHandle::from_raw_handle(CreateEventW(None, true, false, PCWSTR::null())?.0))) }
    }

    pub fn set(&self) {
        // SAFETY: the handle is open for as long as this is there.
        let _ = unsafe { SetEvent(handle(&self.0)) };
    }
}

fn is_set(waited: HANDLE) -> bool {
    // SAFETY: the callers' handles are open, and nothing is waited for.
    unsafe { WaitForSingleObject(waited, 0) == WAIT_OBJECT_0 }
}

fn keep_watch(cues: Vec<Cue>, over: &Event, tell: crate::user::Tell) {
    let has = |wanted: fn(&Cue) -> bool| cues.iter().any(wanted);
    let has_front = has(|cue| matches!(cue, Cue::Front(_)));
    // Whatever cannot be had is left out: the other cues are still worth something.
    let _hooks = has_front.then(Hooks::new);
    // When the PC is unlocked, somebody else is in front, and not everybody says so.
    let _window = Window::new(has_front || has(|cue| *cue == Cue::Locked), has(|cue| *cue == Cue::Dark));
    let start = Instant::now();
    let mut desktop = Desktop::default();
    let mut look = Look::new(cues, is_locked(), start.elapsed(), &mut desktop);
    let mut told = look.met();
    tell(told.clone(), &desktop.started(&told, look.waits_for()));
    // The one in front, if anybody has to know when it ends.
    let mut in_front: Option<(u32, Option<OwnedHandle>)> = None;
    loop {
        let awaited = look.waits_for();
        if in_front.as_ref().map(|(id, _)| *id) != awaited {
            in_front = awaited.map(|id| (id, open(id, PROCESS_SYNCHRONIZE)));
        }
        let end = in_front.as_ref().and_then(|(_, process)| process.as_ref()).map(handle);
        if in_front.is_some() && end.is_none() {
            look.cannot_wait();
        }
        if !wait(over, end, look.next().map(|at| at.saturating_sub(start.elapsed()))) {
            return;
        }
        let news = listen();
        let now = start.elapsed();
        if let Some(is_dark) = news.is_dark {
            look.set_dark(is_dark);
        }
        if let Some(is_locked) = news.is_locked {
            look.set_locked(is_locked, now, &mut desktop);
        } else if news.is_stirred {
            look.stirred(now, &mut desktop);
        }
        if end.is_some_and(is_set) {
            in_front = None;
            look.ended(now, &mut desktop);
        }
        look.tick(now, &mut desktop);
        let met = look.met();
        if met != told {
            told = met;
            tell(told.clone(), &[]);
        }
    }
}

/// Until there is something to do. False when it is over.
pub(super) fn wait(over: &Event, end: Option<HANDLE>, time: Option<Duration>) -> bool {
    let time = time.map_or(INFINITE, |time| u32::try_from(time.as_millis()).unwrap_or(INFINITE - 1).saturating_add(1));
    let handles = [Some(handle(&over.0)), end];
    let handles: Vec<_> = handles.into_iter().flatten().collect();
    // SAFETY: both handles are open until this returns.
    let woken = unsafe { MsgWaitForMultipleObjectsEx(Some(&handles), time, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    if woken == WAIT_FAILED {
        // It should not, but then it must not keep the processor busy either.
        thread::sleep(Duration::from_secs(1));
    }
    !is_set(handle(&over.0))
}

/// What Windows has said since the last look.
#[derive(Default)]
pub(super) struct News {
    pub is_stirred: bool,
    pub is_locked: Option<bool>,
    pub is_dark: Option<bool>,
}

thread_local! {
    static NEWS: Cell<News> = const { Cell::new(News { is_stirred: false, is_locked: None, is_dark: None }) };
}

fn hear(change: impl FnOnce(&mut News)) {
    NEWS.with(|kept| {
        let mut news = kept.take();
        change(&mut news);
        kept.set(news);
    });
}

/// Takes all messages. Hooks and the window are called meanwhile, on this thread.
pub(super) fn listen() -> News {
    let mut message = MSG::default();
    // SAFETY: `message` is only written during the call, and is handed on as it came.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&message);
        }
    }
    NEWS.with(Cell::take)
}

pub(super) struct Hooks([HWINEVENTHOOK; 2]);

impl Hooks {
    /// Another window has come to the front. The second hook also hears of Alt+Tab, and of windows that are put away or come back, because after
    /// some full-screen games the first one says nothing.
    pub fn new() -> Self {
        let ranges = [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_SYSTEM_SWITCHSTART, EVENT_SYSTEM_MINIMIZEEND)];
        // SAFETY: out of context, so nothing is loaded anywhere, and `on_event` is called on this thread while it takes its messages. It is a
        // plain function that is there for as long as the program.
        Self(ranges.map(|(first, last)| unsafe { SetWinEventHook(first, last, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT) }))
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for hook in take(&mut self.0) {
            // SAFETY: on the thread that has set it, and only once. An empty one is refused.
            let _ = unsafe { UnhookWinEvent(hook) };
        }
    }
}

/// Called by Windows. Looks at nothing it is given.
unsafe extern "system" fn on_event(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    hear(|news| news.is_stirred = true);
}

/// Nobody can see it. It is there because some news only comes to windows.
pub(super) struct Window {
    window: HWND,
    power: Option<HPOWERNOTIFY>,
}

impl Window {
    pub fn new(has_lock: bool, has_monitors: bool) -> Option<Self> {
        if !has_lock && !has_monitors {
            return None;
        }
        const CLASS: PCWSTR = w!("noCUE scenes");
        // SAFETY: the class and its procedure are there for as long as the program. The window belongs to this thread, takes its messages here,
        // and what is registered for it is taken back before it goes.
        unsafe {
            let module = GetModuleHandleW(PCWSTR::null()).ok()?;
            let class = WNDCLASSEXW {
                cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).ok()?,
                lpfnWndProc: Some(on_message),
                hInstance: module.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            // Refused if it has been there before, and that is fine.
            RegisterClassExW(&class);
            let (style, nothing) = (WINDOW_STYLE::default(), PCWSTR::null());
            let window =
                CreateWindowExW(WINDOW_EX_STYLE::default(), CLASS, nothing, style, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
                    .ok()?;
            if has_lock {
                let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
            }
            // The first word about the monitors comes at once.
            let ask = || RegisterPowerSettingNotification(HANDLE(window.0), &GUID_SESSION_DISPLAY_STATUS, DEVICE_NOTIFY_WINDOW_HANDLE).ok();
            Some(Self { window, power: has_monitors.then(ask).flatten() })
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: on the thread that has made all of this, and only once.
        unsafe {
            if let Some(power) = self.power {
                let _ = UnregisterPowerSettingNotification(power);
            }
            let _ = WTSUnRegisterSessionNotification(self.window);
            let _ = DestroyWindow(self.window);
        }
    }
}

/// Called by Windows for the window above.
unsafe extern "system" fn on_message(window: HWND, message: u32, what: WPARAM, more: LPARAM) -> LRESULT {
    let what_is = |value: u32| u32::try_from(what.0) == Ok(value);
    match message {
        WM_WTSSESSION_CHANGE => hear(|news| {
            news.is_stirred = true;
            if what_is(WTS_SESSION_LOCK) || what_is(WTS_SESSION_UNLOCK) {
                news.is_locked = Some(what_is(WTS_SESSION_LOCK));
            }
        }),
        WM_POWERBROADCAST if what_is(PBT_POWERSETTINGCHANGE) && more.0 != 0 => {
            let setting = more.0 as *const POWERBROADCAST_SETTING;
            // SAFETY: with this message comes a setting that is there until this returns, and says itself how much data follows.
            let status = unsafe {
                let is_ours = (*setting).PowerSetting == GUID_SESSION_DISPLAY_STATUS && (*setting).DataLength as usize >= size_of::<u32>();
                is_ours.then(|| addr_of!((*setting).Data).cast::<u32>().read_unaligned())
            };
            if let Some(status) = status {
                // 1 is on, and 2 is dimmed.
                hear(|news| news.is_dark = Some(status == 0));
            }
        }
        // SAFETY: handed on as it came.
        _ => return unsafe { DefWindowProcW(window, message, what, more) },
    }
    LRESULT(1)
}

/// Whether the PC is locked right now. No if nobody can say.
fn is_locked() -> bool {
    let (mut data, mut length) = (PWSTR::null(), 0);
    // SAFETY: Windows hands out a buffer of its own. It is only read if it is long enough, by the member that its level names, and given back once.
    unsafe {
        if WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut data, &mut length).is_err() || data.is_null() {
            return false;
        }
        let is_whole = length as usize >= size_of::<WTSINFOEXW>();
        let info = is_whole.then(|| data.0.cast::<WTSINFOEXW>().read_unaligned());
        WTSFreeMemory(data.0.cast());
        info.is_some_and(|info| info.Level == 1 && info.Data.WTSInfoExLevel1.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK)
    }
}

/// The one that the user sees.
#[derive(Default)]
pub(super) struct Desktop {
    /// Everybody who was there the last time, so that only the new ones have to be looked at.
    known: BTreeMap<u32, Process>,
    lists: u32,
}

enum Process {
    Wanted {
        path: String,
        /// Open for as long as it is known. Until then nobody else gets its number.
        process: Option<OwnedHandle>,
    },
    Other,
}

fn created(process: &OwnedHandle) -> Option<u64> {
    use windows::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let [made, ended, kernel, user] = &mut [FILETIME::default(); 4];
    // SAFETY: the process handle stays open and all four outputs are distinct and live for this call.
    unsafe { GetProcessTimes(handle(process), made, ended, kernel, user) }.ok()?;
    let ticks = u64::from(made.dwHighDateTime) << 32 | u64::from(made.dwLowDateTime);
    // FILETIME counts 100 ns since 1601. Moment counts ms since 1970.
    (ticks / 10_000).checked_sub(11_644_473_600_000)
}

impl Desktop {
    fn started(&self, met: &[Cue], front: Option<u32>) -> Vec<(Cue, u64)> {
        let foreground = front.and_then(|id| open(id, PROCESS_QUERY_LIMITED_INFORMATION)).as_ref().and_then(created);
        let running: Vec<_> = self
            .known
            .values()
            .filter_map(|process| match process {
                Process::Wanted { path, process: Some(process) } => Some((path, created(process)?)),
                _ => None,
            })
            .collect();
        met.iter()
            .filter_map(|cue| {
                let at = match cue {
                    Cue::Front(_) => foreground,
                    Cue::Running(name) => {
                        running.iter().filter(|(path, _)| nocue_core::scene::is_meant(name, path)).map(|(_, at)| *at).min()
                    }
                    _ => None,
                }?;
                Some((cue.clone(), at))
            })
            .collect()
    }
}

/// How many lists later everybody is looked at again. The number of one that has ended may belong to another program by now.
const AFRESH: u32 = 24;

impl Eyes for Desktop {
    fn front(&mut self) -> Front {
        // SAFETY: takes nothing. The window may be gone the next moment.
        let window = unsafe { GetForegroundWindow() };
        let mut id = process_of(window);
        if id == std::process::id() {
            return Front::Own;
        }
        let class = class_of(window);
        if class == "Ghost" {
            return Front::Hung;
        }
        if class == FRAME {
            let Some(inner) = process_in_frame(window) else { return Front::Frame };
            id = inner;
        }
        if id == 0 { Front::Nobody } else { Front::Program { id, path: name_or_path(id) } }
    }

    fn running(&mut self, names: &BTreeSet<String>) -> Option<Vec<String>> {
        let there = processes()?;
        let is_afresh = self.lists.is_multiple_of(AFRESH);
        self.lists = self.lists.wrapping_add(1);
        self.known.retain(|id, known| match known {
            Process::Wanted { process: Some(process), .. } => !is_set(handle(process)),
            _ => !is_afresh && there.contains(id),
        });
        let see = |id: u32, path: String| {
            if !names.contains(&file_name(&path).to_lowercase()) {
                return Process::Other;
            }
            Process::Wanted { path, process: open(id, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) }
        };
        let mut silent = BTreeSet::new();
        for id in there {
            if let Entry::Vacant(place) = self.known.entry(id) {
                match path_of(id) {
                    Some(path) => _ = place.insert(see(id, path)),
                    None => _ = silent.insert(id),
                }
            }
        }
        if !silent.is_empty() {
            // Parts of Windows, mostly, and at least they have a name.
            each_process(|id, name| {
                if silent.remove(&id) {
                    self.known.insert(id, see(id, name.into()));
                }
            })?;
            self.known.extend(silent.into_iter().map(|id| (id, Process::Other)));
        }
        let wanted =
            self.known.values().filter_map(|known| if let Process::Wanted { path, .. } = known { Some(path.clone()) } else { None });
        Some(wanted.collect())
    }
}

/// Windows keeps some paths to itself, but never the name of the file.
fn name_or_path(process: u32) -> String {
    path_of(process).unwrap_or_else(|| {
        let mut found = String::new();
        each_process(|id, name| {
            if id == process {
                found = name.into();
            }
        });
        found
    })
}
