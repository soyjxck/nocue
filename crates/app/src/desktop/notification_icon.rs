// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows owns the taskbar and notification area. The tray has its own invisible window
//! so it can receive messages after the last app window closes.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::{Rc, Weak},
};

use nocue_window::{Choice, Image, ModelRc};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY,
                NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONDATAW_0, NOTIFYICONIDENTIFIER,
                Shell_NotifyIconGetRect, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyWindow, EndMenu, GetCursorPos,
                HICON, HMENU, ICON_BIG, ICON_SMALL, ICONINFO, IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LoadImageW, MENUINFO, MF_CHECKED,
                MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MIM_APPLYTOSUBMENUS, MIM_STYLE, MNS_MODELESS, PostMessageW, RegisterClassW,
                RegisterWindowMessageW, SM_CXSMICON, SendMessageW, SetForegroundWindow, SetMenuDefaultItem, SetMenuInfo, SetTimer,
                TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, UnregisterClassW, WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_LBUTTONUP,
                WM_NULL, WM_RBUTTONUP, WM_SETICON, WM_TIMER, WM_UNINITMENUPOPUP, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{HSTRING, Owned, PCWSTR, w},
};

use super::WindowId;

thread_local! {
    // WM_SETICON borrows the icons. Keep one copy per size for the lifetime of the window thread.
    static ICONS: RefCell<HashMap<i32, Owned<HICON>>> = RefCell::default();
    static TRAY: RefCell<Weak<State>> = const { RefCell::new(Weak::new()) };
}

fn resource(size: i32) -> Option<HICON> {
    ICONS.with_borrow_mut(|icons| {
        if let Some(icon) = icons.get(&size) {
            return Some(**icon);
        }
        // SAFETY: build.rs embeds noCUE.ico as resource 1 of this executable. Without LR_SHARED
        // the new icon belongs to us and the cache frees it once, after the window loop ends.
        let icon = unsafe {
            let instance = HINSTANCE::from(GetModuleHandleW(PCWSTR::null()).ok()?);
            let name = PCWSTR(std::ptr::without_provenance(1));
            let image = LoadImageW(Some(instance), name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR).ok()?;
            Owned::new(HICON(image.0))
        };
        let handle = *icon;
        icons.insert(size, icon);
        Some(handle)
    })
}

pub(crate) fn apply(window: WindowId) {
    let window = window.handle();
    // SAFETY: these only query Windows for the size of the small icon on this window's screen.
    let small = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(window)) }.max(16);
    for (kind, size) in [(ICON_BIG, 64), (ICON_SMALL, small)] {
        if let Some(icon) = resource(size) {
            // SAFETY: the app calls this on the thread that owns the window. The icon stays cached there.
            let _ = unsafe { SendMessageW(window, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize))) };
        }
    }
}

fn picture(image: Image) -> Option<Owned<HICON>> {
    let pixels = image.to_rgba8()?;
    let size = image.size();
    let (width, height) = (i32::try_from(size.width).ok()?, i32::try_from(size.height).ok()?);
    if !(1..=256).contains(&width) || !(1..=256).contains(&height) || pixels.as_slice().len() != (width * height) as usize {
        return None;
    }
    // A negative height puts the first scanline at the top. Windows expects premultiplied BGRA.
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: the bitmap is 32 bits per pixel with no row padding. Its dimensions and pixel count
    // were checked above. Both bitmaps are owned here and CreateIconIndirect copies them.
    unsafe {
        let color = Owned::new(CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?);
        let mask = Owned::new(CreateBitmap(width, height, 1, 1, None));
        if mask.is_invalid() || bits.is_null() {
            return None;
        }
        let dest = bits.cast::<[u8; 4]>();
        for (i, p) in pixels.as_slice().iter().enumerate() {
            let scale = |c: u8| ((u16::from(c) * u16::from(p.a) + 127) / 255) as u8;
            dest.add(i).write([scale(p.b), scale(p.g), scale(p.r), p.a]);
        }
        let info = ICONINFO { fIcon: true.into(), hbmColor: *color, hbmMask: *mask, ..Default::default() };
        Some(Owned::new(CreateIconIndirect(&info).ok()?))
    }
}

const CLASS: PCWSTR = w!("noCUE.NotificationIcon");
const NOTIFY: u32 = WM_APP + 1;
const REFRESH: u32 = WM_APP + 2;
const ACTIVATE: u32 = WM_APP + 3;
const RETRY: usize = 1;
const ID: u32 = 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

// Version 4 sends raw mouse events as well as selection notifications. Only act on one
// of them. If Explorer rejected NIM_SETVERSION, the icon id is in WPARAM instead.
fn activation(w: WPARAM, l: LPARAM) -> Option<u32> {
    let event = l.0 as u32;
    match (event >> 16, event & 0xffff) {
        (ID, code @ (NIN_SELECT | NIN_KEYSELECT | WM_CONTEXTMENU)) => Some(code),
        (0, code @ (WM_LBUTTONUP | WM_RBUTTONUP)) if w.0 == ID as usize => Some(code),
        _ => None,
    }
}

pub struct Tray(Rc<State>);

struct State {
    window: HWND,
    instance: HINSTANCE,
    taskbar_created: u32,
    shown: Cell<bool>,
    added: Cell<bool>,
    pending: Cell<bool>,
    tip: Cell<[u16; 128]>,
    icon: RefCell<Option<Rc<Owned<HICON>>>>,
    choices: RefCell<Choices>,
    popup: RefCell<Option<Popup>>,
    tracking: Cell<bool>,
    callbacks: RefCell<Callbacks>,
}

#[derive(Clone)]
struct Callbacks {
    open: Rc<dyn Fn()>,
    profile: Rc<dyn Fn(String)>,
    scene: Rc<dyn Fn(String)>,
    quit: Rc<dyn Fn()>,
}

impl Default for Callbacks {
    fn default() -> Self {
        Self { open: Rc::new(|| {}), profile: Rc::new(|_| {}), scene: Rc::new(|_| {}), quit: Rc::new(|| {}) }
    }
}

impl Tray {
    pub fn new() -> Result<Self, String> {
        // A message-only window would miss Explorer's TaskbarCreated broadcast.
        // SAFETY: the class name is static, the procedure has the Windows ABI, and this thread
        // owns the class and window until State drops. No pointer into Rust is stored by Windows.
        let (instance, taskbar_created, window) = unsafe {
            let instance = HINSTANCE::from(GetModuleHandleW(PCWSTR::null()).map_err(|e| e.to_string())?);
            let created = RegisterWindowMessageW(w!("TaskbarCreated"));
            let class = WNDCLASSW { lpfnWndProc: Some(receive), hInstance: instance, lpszClassName: CLASS, ..Default::default() };
            if created == 0 || RegisterClassW(&class) == 0 {
                return Err(windows::core::Error::from_thread().to_string());
            }
            let window = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("noCUE"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)
                .map_err(|e| {
                    let _ = UnregisterClassW(CLASS, Some(instance));
                    e.to_string()
                })?;
            (instance, created, window)
        };
        let state = Rc::new(State {
            window,
            instance,
            taskbar_created,
            shown: Cell::new(false),
            added: Cell::new(false),
            pending: Cell::new(false),
            tip: Cell::new(tooltip("noCUE")),
            icon: RefCell::default(),
            choices: RefCell::new(Choices::default()),
            popup: RefCell::default(),
            tracking: Cell::new(false),
            callbacks: RefCell::default(),
        });
        TRAY.set(Rc::downgrade(&state));
        Ok(Self(state))
    }

    pub fn show(&self) -> Result<(), String> {
        if cfg!(test) {
            return Ok(());
        }
        self.0.shown.set(true);
        self.0.refresh_later().map_err(|e| e.to_string())
    }

    pub fn on_open(&self, f: impl Fn() + 'static) {
        self.0.callbacks.borrow_mut().open = Rc::new(f);
    }

    pub fn on_choose_profile(&self, f: impl Fn(String) + 'static) {
        self.0.callbacks.borrow_mut().profile = Rc::new(f);
    }

    pub fn on_choose_scene(&self, f: impl Fn(String) + 'static) {
        self.0.callbacks.borrow_mut().scene = Rc::new(f);
    }

    pub fn on_quit(&self, f: impl Fn() + 'static) {
        self.0.callbacks.borrow_mut().quit = Rc::new(f);
    }

    pub fn set_tip(&self, tip: String) {
        let tip = tooltip(&tip);
        if self.0.tip.replace(tip) != tip {
            let _ = self.0.refresh_later();
        }
    }

    pub fn set_picture(&self, image: Image) {
        if let Some(icon) = picture(image) {
            self.0.icon.replace(Some(Rc::new(icon)));
            let _ = self.0.refresh_later();
        }
    }

    pub fn set_profiles(&self, profiles: ModelRc<Choice>) {
        self.0.choices.borrow_mut().profiles = profiles;
    }

    pub fn set_current(&self, current: i32) {
        self.0.choices.borrow_mut().current = usize::try_from(current).ok();
    }

    pub fn set_scenes(&self, scenes: ModelRc<Choice>) {
        self.0.choices.borrow_mut().scenes = scenes;
    }

    pub fn set_scene(&self, scene: i32) {
        self.0.choices.borrow_mut().scene = usize::try_from(scene).ok();
    }
}

// The shell allows 127 UTF-16 units and a terminator. Never split a surrogate pair.
fn tooltip(text: &str) -> [u16; 128] {
    let mut tip = [0; 128];
    for (slot, unit) in tip.iter_mut().zip(text.encode_utf16().take_while(|u| *u != 0)) {
        *slot = unit;
    }
    if tip[127] != 0 {
        let cut = if (0xdc00..=0xdfff).contains(&tip[126]) { 125 } else { 126 };
        tip[cut] = '…' as u16;
        tip[cut + 1..].fill(0);
    }
    tip
}

// A restart can lose the icon before TaskbarCreated arrives. Conversely, a broadcast on
// a scale change may leave the old icon intact. Try both operations before scheduling a retry.
fn update_icon(added: bool, mut send: impl FnMut(NOTIFY_ICON_MESSAGE) -> bool) -> bool {
    if added && send(NIM_MODIFY) {
        return true;
    }
    let visible = send(NIM_ADD) || (!added && send(NIM_MODIFY));
    if visible {
        // Explorer forgets the callback version whenever an icon is added again.
        send(NIM_SETVERSION);
    }
    visible
}

impl State {
    fn post(&self, message: u32, w: WPARAM, l: LPARAM) -> windows::core::Result<()> {
        // SAFETY: our window lives as long as self. The posted values are numbers, never pointers.
        unsafe { PostMessageW(Some(self.window), message, w, l) }
    }

    // The runtime sets the picture and text separately, sometimes from a callback. Update
    // Explorer once after it finishes, with no app or tray borrow held across the call.
    fn refresh_later(&self) -> windows::core::Result<()> {
        if self.shown.get() && !self.pending.get() {
            self.post(REFRESH, WPARAM(0), LPARAM(0))?;
            self.pending.set(true);
        }
        Ok(())
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.window, uID: ID, ..Default::default() }
    }

    fn refresh(&self) {
        if !self.pending.replace(false) {
            return;
        }
        let icon = self.icon.borrow().clone();
        let Some(handle) = icon.as_deref().map(|i| **i).or_else(|| resource(16)) else { return };
        let data = NOTIFYICONDATAW {
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            hIcon: handle,
            szTip: self.tip.get(),
            uCallbackMessage: NOTIFY,
            Anonymous: NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 },
            ..self.data()
        };
        // SAFETY: the window, icon and correctly sized data live through these calls.
        // Windows copies the icon. The retry timer posts WM_TIMER to this window only.
        unsafe {
            let added = update_icon(self.added.get(), |message| Shell_NotifyIconW(message, &data).as_bool());
            let was_added = self.added.replace(added);
            if !added {
                SetTimer(Some(self.window), RETRY, 2000, None);
            } else if !was_added {
                let _ = KillTimer(Some(self.window), RETRY);
            }
        }
    }

    fn message(&self, message: u32, w: WPARAM, l: LPARAM) -> bool {
        match message {
            NOTIFY => {
                // Return to Explorer before opening the window or menu.
                if let Some(code) = activation(w, l) {
                    let _ = self.post(ACTIVATE, w, LPARAM(code as isize));
                }
            }
            ACTIVATE => match l.0 as u32 {
                NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP => self.invoke(Command::Open),
                WM_CONTEXTMENU => self.menu(Some(position(w))),
                WM_RBUTTONUP => self.menu(None),
                _ => {}
            },
            WM_COMMAND if l.0 == 0 => {
                let command = self.popup.borrow().as_ref().and_then(|menu| menu.command(w.0));
                if let Some(command) = command {
                    self.invoke(command);
                }
            }
            WM_UNINITMENUPOPUP if self.popup.borrow().as_ref().is_some_and(|popup| (*popup.menu).0 as usize == w.0) => {
                self.tracking.set(false);
                let _ = self.post(WM_NULL, WPARAM(0), LPARAM(0));
            }
            REFRESH => self.refresh(),
            WM_TIMER if w.0 == RETRY => {
                let _ = self.refresh_later();
            }
            _ if message == self.taskbar_created => {
                self.added.set(false);
                let _ = self.refresh_later();
            }
            _ => return false,
        }
        true
    }

    fn invoke(&self, command: Command) {
        // A callback can refresh the tray, replace a callback or close the app.
        let callbacks = self.callbacks.borrow().clone();
        match command {
            Command::Open => (callbacks.open)(),
            Command::Profile(id) => (callbacks.profile)(id),
            Command::Scene(id) => (callbacks.scene)(id),
            Command::Quit => (callbacks.quit)(),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // SAFETY: only this thread owns the window, its menus and the registered class.
        // The weak reference can no longer be upgraded during teardown.
        unsafe {
            if self.tracking.get() {
                let _ = EndMenu();
            }
            if self.added.get() {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            }
            let _ = DestroyWindow(self.window);
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

unsafe extern "system" fn receive(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // No borrow across a callback and no panic across the Windows ABI.
    let handled = catch_unwind(AssertUnwindSafe(|| {
        let state = TRAY.try_with(|tray| tray.borrow().upgrade()).ok().flatten();
        state.is_some_and(|state| state.window == window && state.message(message, w, l))
    }));
    if handled.unwrap_or(true) {
        return LRESULT(0);
    }
    // SAFETY: the unhandled message and its parameters came directly from Windows.
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn position(w: WPARAM) -> POINT {
    // A monitor to the left or above the primary one has negative coordinates.
    POINT { x: i32::from(w.0 as i16), y: i32::from((w.0 >> 16) as i16) }
}

#[derive(Default)]
struct Choices {
    profiles: ModelRc<Choice>,
    current: Option<usize>,
    scenes: ModelRc<Choice>,
    scene: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Open,
    Profile(String),
    Scene(String),
    Quit,
}

#[derive(Debug, PartialEq, Eq)]
enum Row {
    Item { label: String, checked: bool, command: Command },
    Separator,
    Unavailable,
    Scenes(Vec<Row>),
}

fn item(label: &str, checked: bool, command: Command) -> Row {
    // A single ampersand would turn the next letter into a keyboard shortcut.
    Row::Item { label: label.replace('&', "&&"), checked, command }
}

impl Choices {
    // Snapshot both names and ids. A service update can reorder the list while the menu is open.
    fn rows(&self) -> Vec<Row> {
        let mut rows = vec![item("Open noCUE", false, Command::Open), Row::Separator];
        if self.profiles.row_count() == 0 {
            rows.push(Row::Unavailable);
        }
        for (i, profile) in self.profiles.iter().enumerate() {
            rows.push(item(&profile.name, self.current == Some(i), Command::Profile(profile.id)));
        }
        rows.push(Row::Separator);
        if self.scenes.row_count() != 0 {
            let mut scenes = vec![item("As usual", self.scene.is_none(), Command::Scene(String::new()))];
            for (i, scene) in self.scenes.iter().enumerate() {
                scenes.push(item(&scene.name, self.scene == Some(i), Command::Scene(scene.id)));
            }
            rows.push(Row::Scenes(scenes));
        }
        rows.push(item("Quit (cooling keeps running)", false, Command::Quit));
        rows
    }
}

struct Popup {
    menu: Owned<HMENU>,
    commands: Vec<Command>,
}

impl Popup {
    fn new(rows: Vec<Row>) -> Option<Self> {
        let mut commands = Vec::new();
        let menu = popup(rows, &mut commands)?;
        // A modal TrackPopupMenu would run its own loop until dismissal, delaying app work.
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE | MIM_APPLYTOSUBMENUS,
            dwStyle: MNS_MODELESS,
            ..Default::default()
        };
        // SAFETY: menu is live and contains Open as its first item. Windows copies the style.
        unsafe {
            SetMenuInfo(*menu, &info).ok()?;
            let _ = SetMenuDefaultItem(*menu, 0, 1);
        }
        Some(Self { menu, commands })
    }

    fn command(&self, id: usize) -> Option<Command> {
        self.commands.get(id.checked_sub(1)?).cloned()
    }
}

fn popup(rows: Vec<Row>, commands: &mut Vec<Command>) -> Option<Owned<HMENU>> {
    // SAFETY: each new menu belongs to us until it becomes a submenu. Windows copies every
    // string before returning. An attached submenu is destroyed with its parent, even on error.
    unsafe {
        let menu = Owned::new(CreatePopupMenu().ok()?);
        for row in rows {
            match row {
                Row::Separator => AppendMenuW(*menu, MF_SEPARATOR, 0, PCWSTR::null()).ok()?,
                Row::Unavailable => AppendMenuW(*menu, MF_GRAYED, 0, w!("The noCUE service isn't answering")).ok()?,
                Row::Scenes(rows) => {
                    let scenes = popup(rows, commands)?;
                    AppendMenuW(*menu, MF_POPUP, (*scenes).0 as usize, w!("Scenes")).ok()?;
                    let _ = Owned::into_raw(scenes);
                }
                Row::Item { label, checked, command } => {
                    // WM_COMMAND has only 16 bits for the id. Zero is reserved for separators.
                    let id = u16::try_from(commands.len()).ok()?.checked_add(1)?;
                    let flags = if checked { MF_CHECKED } else { MF_STRING };
                    AppendMenuW(*menu, flags, usize::from(id), &HSTRING::from(label)).ok()?;
                    commands.push(command);
                }
            }
        }
        Some(menu)
    }
}

impl State {
    fn menu(&self, anchor: Option<POINT>) {
        if self.tracking.get() {
            return;
        }
        let Some(point) = self.menu_position(anchor) else { return };
        let rows = self.choices.borrow().rows();
        let Some(popup) = Popup::new(rows) else { return };
        let handle = *popup.menu;
        // WM_COMMAND can arrive after dismissal. Keep this snapshot until the next menu.
        self.popup.replace(Some(popup));
        self.tracking.set(true);
        // SAFETY: the window and menu belong to this thread and remain alive while tracking.
        // Explorer needs a foreground owner for a click elsewhere to dismiss the menu.
        unsafe {
            let _ = SetForegroundWindow(self.window);
            if !TrackPopupMenuEx(handle, (TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0, point.x, point.y, self.window, None).as_bool() {
                self.tracking.set(false);
            }
        }
    }

    fn menu_position(&self, anchor: Option<POINT>) -> Option<POINT> {
        if let Some(point) = anchor {
            if !matches!((point.x, point.y), (-1, -1) | (0, 0)) {
                return Some(point);
            }
            // A keyboard request may have no pointer position. Anchor it at the icon.
            let id =
                NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: self.window, uID: ID, ..Default::default() };
            // SAFETY: id identifies this icon and outlives the call.
            if let Ok(rect) = unsafe { Shell_NotifyIconGetRect(&id) } {
                return Some(POINT { x: rect.left, y: rect.top });
            }
        }
        let mut point = POINT::default();
        // SAFETY: point is writable and lives for the call.
        unsafe { GetCursorPos(&mut point) }.ok()?;
        Some(point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_native_taskbar_icon_loads_from_the_executable() {
        assert!(resource(16).is_some());
        assert!(resource(64).is_some());
    }

    #[test]
    fn mouse_and_keyboard_selection_open_once() {
        let notify = |code: u32| activation(WPARAM(1), LPARAM(((ID << 16) | code) as isize));
        assert_eq!(notify(WM_LBUTTONUP), None);
        assert_eq!(notify(WM_RBUTTONUP), None);
        for event in [NIN_SELECT, NIN_KEYSELECT, WM_CONTEXTMENU] {
            assert_eq!(notify(event), Some(event));
        }
        for event in [WM_LBUTTONUP, WM_RBUTTONUP] {
            assert_eq!(activation(WPARAM(ID as usize), LPARAM(event as isize)), Some(event));
        }
    }

    #[test]
    fn explorer_can_start_late_or_lose_the_icon_before_its_broadcast() {
        let attempt = |added, succeeds: Option<NOTIFY_ICON_MESSAGE>| {
            let mut calls = Vec::new();
            let visible = update_icon(added, |message| {
                calls.push(message);
                succeeds == Some(message)
            });
            (visible, calls)
        };
        assert_eq!(attempt(false, None), (false, vec![NIM_ADD, NIM_MODIFY]));
        assert_eq!(attempt(false, Some(NIM_ADD)), (true, vec![NIM_ADD, NIM_SETVERSION]));
        assert_eq!(attempt(true, Some(NIM_MODIFY)), (true, vec![NIM_MODIFY]));
        assert_eq!(attempt(true, Some(NIM_ADD)), (true, vec![NIM_MODIFY, NIM_ADD, NIM_SETVERSION]));
        assert_eq!(attempt(false, Some(NIM_MODIFY)), (true, vec![NIM_ADD, NIM_MODIFY, NIM_SETVERSION]));
        assert_eq!(attempt(true, None), (false, vec![NIM_MODIFY, NIM_ADD]));
    }

    #[test]
    fn tray_artwork_creates_native_icons_without_registering_with_explorer() {
        assert!(picture(Image::default()).is_none());
        for dark in [false, true] {
            for alert in [false, true] {
                assert!(picture(crate::icons::tray(dark, alert, 20)).is_some());
            }
        }
    }

    #[test]
    fn explorer_gets_a_terminated_tip_without_a_partial_character() {
        let check = |text: &str, expected: &str| {
            let tip = tooltip(text);
            assert_eq!(tip[127], 0);
            let end = tip.iter().position(|u| *u == 0).expect("terminator");
            assert_eq!(String::from_utf16(&tip[..end]).expect("complete UTF-16"), expected);
        };
        check("noCUE\nCoolant 32 °C", "noCUE\nCoolant 32 °C");
        check("first\0second", "first");
        check(&"a".repeat(127), &"a".repeat(127));
        check(&"a".repeat(128), &format!("{}…", "a".repeat(126)));
        for n in [125, 126] {
            let prefix = "a".repeat(n);
            check(&format!("{prefix}🌡x"), &format!("{prefix}…"));
        }
    }

    #[test]
    fn the_menu_can_open_on_a_monitor_above_and_to_the_left() {
        let p = position(WPARAM(0xfffe_fff0));
        assert_eq!((p.x, p.y), (-16, -2));
    }

    #[test]
    fn an_offline_menu_still_opens_and_quits() {
        assert_eq!(
            Choices::default().rows(),
            [
                item("Open noCUE", false, Command::Open),
                Row::Separator,
                Row::Unavailable,
                Row::Separator,
                item("Quit (cooling keeps running)", false, Command::Quit),
            ]
        );
    }

    #[test]
    fn the_open_menu_keeps_its_original_ids_and_checkmarks() {
        let choice = |id: &str, name: &str| Choice { id: id.into(), name: name.into(), ..Default::default() };
        let mut choices = Choices {
            profiles: [choice("low", "Quiet"), choice("high", "A & B")].into_iter().collect(),
            current: Some(1),
            scenes: [choice("night", "Night")].into_iter().collect(),
            scene: None,
        };
        let before = choices.rows();
        choices.profiles.update(choices.profiles.iter().rev());
        choices.current = Some(0);
        choices.scene = Some(0);
        assert_eq!(before[2], item("Quiet", false, Command::Profile("low".into())));
        assert_eq!(before[3], Row::Item { label: "A && B".into(), checked: true, command: Command::Profile("high".into()) });
        let scenes = |usual| {
            Row::Scenes(vec![item("As usual", usual, Command::Scene(String::new())), item("Night", !usual, Command::Scene("night".into()))])
        };
        assert_eq!(before[5], scenes(true));
        let after = choices.rows();
        assert_eq!(after[2], before[3]);
        assert_eq!(after[5], scenes(false));
        // Build the native menu without displaying it. Submenus share the command id space.
        let menu = Popup::new(before).expect("create menu");
        assert_eq!(menu.command(0), None);
        assert_eq!(menu.command(1), Some(Command::Open));
        assert_eq!(menu.command(2), Some(Command::Profile("low".into())));
        assert_eq!(menu.command(3), Some(Command::Profile("high".into())));
        assert_eq!(menu.command(4), Some(Command::Scene(String::new())));
        assert_eq!(menu.command(5), Some(Command::Scene("night".into())));
        assert_eq!(menu.command(6), Some(Command::Quit));
        assert_eq!(menu.command(7), None);
    }
}
