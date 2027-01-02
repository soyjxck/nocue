// SPDX-License-Identifier: GPL-3.0-or-later
//! Everything the app asks of Windows itself: one app per user, starting with Windows, its colours and country settings, choosing
//! and opening files, the clipboard, and what notifications need. The only place in the app with unsafe code.

pub(crate) mod bluetooth;
pub(crate) mod notification_icon;
pub(crate) mod update_http;
mod update_signature;
#[cfg(test)]
pub(crate) use update_signature::TEST_UPDATE_SIGNATURE;
pub(crate) use update_signature::{check_update_version, verify_update};

use std::{
    cell::RefCell,
    ffi::{OsString, c_void},
    os::windows::ffi::{OsStrExt, OsStringExt},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use nocue_core::{color::Rgb, screen::WallClock};
use windows::{
    Win32::{
        Foundation::{
            CLASS_E_NOAGGREGATION, CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SERVICE_DOES_NOT_EXIST,
            ERROR_SERVICE_NEVER_STARTED, ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
            WPARAM,
        },
        Globalization::GetLocaleInfoEx,
        Graphics::Gdi::{
            COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
            GetSysColor, MONITOR_DEFAULTTONULL, MonitorFromPoint, SYS_COLOR_INDEX,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoRegisterClassObject, CoTaskMemFree, CoUninitialize, IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE,
            },
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            LibraryLoader::{GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock, HeapOptimizeResources, HeapSetInformation},
            Ole::CF_UNICODETEXT,
            Recovery::{RESTART_NO_CRASH, RESTART_NO_HANG, RESTART_NO_REBOOT, RegisterApplicationRestart},
            Registry::{
                HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
                RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
            },
            Services::{
                OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOPPED,
            },
            SystemInformation::{GetLocalTime, GetTickCount},
            Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize},
        },
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            HiDpi::GetDpiForSystem,
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            Notifications::{INotificationActivationCallback, INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA},
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog,
                IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, SetCurrentProcessExplicitAppUserModelID, ShellExecuteW,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, EndMenu, FindWindowW, GetSystemMetrics,
                GetWindowThreadProcessId, PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SPI_GETHIGHCONTRAST,
                SPI_GETWORKAREA, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, UnregisterClassW,
                WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_ENDSESSION, WM_QUERYENDSESSION, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE,
                WM_THEMECHANGED, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{BOOL, GUID, HSTRING, IUnknown, IUnknownImpl, Owned, PCSTR, PCWSTR, Ref, implement_decl, w},
};

use crate::logic::units::Separators;

// One app per signed-in user

/// Held for as long as the app runs. Windows lets go of it even when the program crashes.
pub struct Claim(HANDLE);

/// `None` when this user is already running the app.
pub fn claim(name: &str) -> Option<Claim> {
    let name = HSTRING::from(format!(r"Local\{name}"));
    // SAFETY: the name is a string that ends in zero and outlives the call.
    let handle = unsafe { CreateMutexW(None, false, &name) }.ok()?;
    // SAFETY: reads the result of the call above, on the same thread and with nothing in between.
    let taken = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let claim = Claim(handle);
    (!taken).then_some(claim)
}

impl Drop for Claim {
    fn drop(&mut self) {
        // SAFETY: the handle is this program's own and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn show_message() -> u32 {
    // SAFETY: a constant string. Asking again gives the same number.
    unsafe { RegisterWindowMessageW(w!("noCUE.ShowWindow")) }
}

/// Register the tray command for installers that ask Restart Manager to reopen the app after an update.
/// Sign-in uses the user's separate preference.
pub fn come_back_after_updates(options: &str) {
    let options = HSTRING::from(options);
    // SAFETY: the text ends in zero, and Windows copies it. If it says no, the app has to be started by hand after an update.
    if let Err(error) = unsafe { RegisterApplicationRestart(&options, RESTART_NO_CRASH | RESTART_NO_HANG | RESTART_NO_REBOOT) } {
        crate::troubles::note(format!("Registering for restart after updates failed ({:#010X}).", error.code().0));
    }
}

/// Asks the app that is already running to show its window. It may still be starting up, so this waits up to three seconds for it.
pub fn show_first(name: &str) {
    let class = HSTRING::from(name);
    for _ in 0..30 {
        // SAFETY: the class name is a string that ends in zero and outlives the call.
        if let Ok(window) = unsafe { FindWindowW(&class, PCWSTR::null()) } {
            let mut process = 0;
            // SAFETY: a window that has gone meanwhile only makes these calls fail. The number is written to a variable that outlives them.
            // Windows lets a program come to the front only if the one in front allows it. That is this one: the user just started it.
            unsafe {
                GetWindowThreadProcessId(window, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(window), show_message(), WPARAM(0), LPARAM(0));
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// The user started the app again.
    ShowWindow,
    /// Colours, contrast or the size of icons may be different now. Usually comes several times in a row.
    LooksChanged,
    /// The program has to end: Setup is about to replace it, or the user signs out. Once the listener returns, Windows may end it any moment.
    End,
}

type Listening = Rc<dyn Fn(News)>;

thread_local! {
    static LISTENER: RefCell<Option<Listening>> = const { RefCell::new(None) };
}

/// A window that is never shown. Windows tells it about changed settings and asks it to end, and a second launch finds it by its name. It
/// isn't one for messages only, because Windows wouldn't tell that anything.
pub struct Listener {
    window: HWND,
    class: HSTRING,
}

impl Listener {
    /// One at a time on each thread. The listener is called on this thread, from its message loop.
    pub fn new(name: &str, listener: impl Fn(News) + 'static) -> Option<Self> {
        let class = HSTRING::from(name);
        // SAFETY: the class and its name outlive the calls that use them, `receive` has the right signature, and the window belongs
        // to this thread, which also destroys it.
        let window = unsafe {
            let instance = HINSTANCE::from(GetModuleHandleW(PCWSTR::null()).ok()?);
            let details =
                WNDCLASSW { lpfnWndProc: Some(receive), hInstance: instance, lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
            RegisterClassW(&details);
            CreateWindowExW(WS_EX_TOOLWINDOW, &class, PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)
        };
        let window = window.ok()?;
        LISTENER.set(Some(Rc::new(listener)));
        Some(Self { window, class })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        LISTENER.set(None);
        // SAFETY: the window was made by this thread, since `HWND` keeps `Listener` from moving to another one.
        unsafe {
            let _ = DestroyWindow(self.window);
            let _ = UnregisterClassW(&self.class, None);
        }
    }
}

unsafe extern "system" fn receive(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let news = match message {
        // May the program end? Always: nothing here is worth keeping anybody waiting for.
        WM_QUERYENDSESSION => return LRESULT(1),
        // Without a number, somebody else has said no.
        WM_ENDSESSION if w.0 != 0 => Some(News::End),
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED | WM_DWMCOLORIZATIONCOLORCHANGED | WM_DISPLAYCHANGE => {
            Some(News::LooksChanged)
        }
        _ if message == show_message() => Some(News::ShowWindow),
        _ => None,
    };
    if let Some(news) = news {
        // Cloned out first, so that a listener may drop the `Listener` it belongs to.
        let listener = LISTENER.try_with(|l| l.try_borrow().ok().and_then(|l| l.clone())).ok().flatten();
        if let Some(listener) = listener {
            // Nothing may unwind into Windows.
            let _ = catch_unwind(AssertUnwindSafe(|| listener(news)));
        }
        if news == News::End {
            // As long as the menu of the tray icon is open, the program can't get to its end.
            // SAFETY: only concerns menus of this thread, and fails if there are none.
            let _ = unsafe { EndMenu() };
            return LRESULT(0);
        }
    }
    // SAFETY: passes on exactly what Windows passed in.
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// Names a window for another thread. Only ever handed back to Windows, which checks that it still exists.
#[derive(Clone, Copy, Debug)]
pub struct WindowId(pub isize);

impl WindowId {
    fn handle(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    /// Activation on the GPUI thread alone does not mean our window is in front of other apps.
    pub fn in_front(self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};
        let window = self.handle();
        // SAFETY: these read window state without changing the handle or retaining our data.
        unsafe { GetForegroundWindow() == window && IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() }
    }

    pub fn flash_warning(self) {
        use windows::Win32::UI::WindowsAndMessaging::{FLASHW_TRAY, FLASHWINFO, FlashWindowEx};
        let details =
            FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd: self.handle(), dwFlags: FLASHW_TRAY, uCount: 5, dwTimeout: 0 };
        // SAFETY: Windows checks the window handle and reads this structure only during the call.
        unsafe {
            let _ = FlashWindowEx(&details);
        }
    }

    /// A launcher can override the first ShowWindow with SW_HIDE. A later
    /// explicit request from the tray must still bring up the GPUI window.
    pub fn reveal_if_hidden(self) {
        use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_SHOW, ShowWindowAsync};
        // SAFETY: called with the live window's handle on its owning thread.
        // Post the request so Windows cannot re-enter the current GPUI update.
        unsafe {
            if !IsWindowVisible(self.handle()).as_bool() {
                let _ = ShowWindowAsync(self.handle(), SW_SHOW);
            }
        }
    }
}

// Colours

/// DWM takes a COLORREF. Windows 10 ignores these two attributes and high contrast restores the system colours.
pub fn paint_title_bar(window: WindowId, background: Option<(u8, u8, u8)>, text: Option<(u8, u8, u8)>) {
    use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute};
    for (attribute, rgb) in [(DWMWA_CAPTION_COLOR, background), (DWMWA_TEXT_COLOR, text)] {
        let value = rgb.map_or(u32::MAX, |(r, g, b)| u32::from_le_bytes([r, g, b, 0]));
        // SAFETY: both attributes take a four-byte colour. The value lives throughout the synchronous call.
        let _ = unsafe { DwmSetWindowAttribute(window.handle(), attribute, (&raw const value).cast(), size_of::<u32>() as u32) };
    }
}

/// The colours of a contrast theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contrast {
    pub window: Rgb,
    pub window_text: Rgb,
    pub button: Rgb,
    pub button_text: Rgb,
    pub highlight: Rgb,
    pub highlight_text: Rgb,
    pub gray_text: Rgb,
}

/// How Windows is set to look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Looks {
    pub dark: bool,
    pub dark_taskbar: bool,
    pub contrast: Option<Contrast>,
}

impl Default for Looks {
    fn default() -> Self {
        Self { dark: true, dark_taskbar: true, contrast: None }
    }
}

pub fn looks() -> Looks {
    const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    // Without the value, as on a fresh account, Windows is light.
    let dark = |name| read_number(HKEY_CURRENT_USER, PERSONALIZE, name).is_some_and(|light| light == 0);
    Looks { dark: dark("AppsUseLightTheme"), dark_taskbar: dark("SystemUsesLightTheme"), contrast: contrast() }
}

fn contrast() -> Option<Contrast> {
    let mut details = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: the structure says how large it is and outlives the call. The name it receives is not used.
    let read = unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, details.cbSize, Some((&raw mut details).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
    if read.is_err() || !details.dwFlags.contains(HCF_HIGHCONTRASTON) {
        return None;
    }
    let color = |index: SYS_COLOR_INDEX| {
        // SAFETY: only takes a number.
        let [r, g, b, _] = unsafe { GetSysColor(index) }.to_le_bytes();
        Rgb::new(r, g, b)
    };
    Some(Contrast {
        window: color(COLOR_WINDOW),
        window_text: color(COLOR_WINDOWTEXT),
        button: color(COLOR_BTNFACE),
        button_text: color(COLOR_BTNTEXT),
        highlight: color(COLOR_HIGHLIGHT),
        highlight_text: color(COLOR_HIGHLIGHTTEXT),
        gray_text: color(COLOR_GRAYTEXT),
    })
}

/// Where a window of this size goes to be in the middle of the main screen, taskbar left out. Both sizes and positions are logical pixels.
pub fn centre(width: f32, height: f32) -> Option<(f32, f32)> {
    let mut area = RECT::default();
    // SAFETY: the rectangle is what this question is answered with, and it outlives the call.
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut area).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.ok()?;
    // SAFETY: takes nothing and returns a number.
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let room = |from: i32, to: i32, size: f32| from as f32 / scale + ((to - from) as f32 / scale - size).max(0.0) / 2.0;
    Some((room(area.left, area.right, width), room(area.top, area.bottom, height)))
}

/// A monitor may have been unplugged since a window was there.
pub fn is_on_a_screen(x: i32, y: i32) -> bool {
    // SAFETY: only takes numbers.
    !unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) }.is_invalid()
}

/// How large an icon by the clock is, in pixels.
pub fn tray_icon_size() -> u32 {
    // SAFETY: only takes a number.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(size).unwrap_or(16).max(16)
}

/// Lets the menu of the tray icon be dark when Windows is. Call before there is any window.
///
/// Microsoft never documented it, but it has been export 135 of uxtheme since Windows 10 1903, and Explorer relies on it. Without it
/// the menu is simply light.
pub fn allow_dark_menus() {
    const ALLOW_DARK: i32 = 1;
    // SAFETY: uxtheme is one of Windows' own libraries and stays loaded. An export can be asked for by its number instead of a name.
    // From build 18362 on, number 135 is `SetPreferredAppMode`, which takes and returns an int.
    unsafe {
        let Ok(library) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        if windows_build() < 18_362 {
            return;
        }
        if let Some(function) = GetProcAddress(library, PCSTR(135 as *const u8)) {
            let set_preferred_app_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(function);
            set_preferred_app_mode(ALLOW_DARK);
        }
    }
}

// The registry

fn read(root: HKEY, path: &str, name: &str, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (path, name) = (HSTRING::from(path), HSTRING::from(name));
    let mut size = 0;
    // SAFETY: both names end in zero and outlive the calls. The first call only asks for the size, and the second one writes at most
    // that many bytes into a buffer that is exactly as large.
    unsafe {
        if RegGetValueW(root, &path, &name, kind, None, None, Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let mut data = vec![0; size as usize];
        if RegGetValueW(root, &path, &name, kind, None, Some(data.as_mut_ptr().cast()), Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        data.truncate(size as usize);
        Some(data)
    }
}

fn read_number(root: HKEY, path: &str, name: &str) -> Option<u32> {
    read(root, path, name, RRF_RT_REG_DWORD)?.try_into().ok().map(u32::from_le_bytes)
}

fn read_text(root: HKEY, path: &str, name: &str) -> Option<String> {
    let data = read(root, path, name, RRF_RT_REG_SZ)?;
    let text: Vec<u16> = data.as_chunks().0.iter().map(|pair| u16::from_le_bytes(*pair)).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&text))
}

/// For a bug report.
pub fn system() -> String {
    format!("Windows build {}", windows_build())
}

/// 0 when Windows doesn't say.
pub fn windows_build() -> u32 {
    read_text(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber")
        .and_then(|build| build.parse().ok())
        .unwrap_or(0)
}

/// Whether the tray icon starts when the user signs in: one value under the user's own Run key. No administrator rights, no
/// scheduled task, easy to remove.
#[derive(Clone, Debug)]
pub struct Startup {
    run: String,
    /// Where Task Manager notes that an entry was switched off: an odd first byte means off.
    approved: String,
    line: String,
}

impl Startup {
    const NAME: &str = "noCUE";

    pub fn for_this_user(program: &Path) -> Self {
        Self::under("Software", program)
    }

    fn under(root: &str, program: &Path) -> Self {
        Self {
            run: format!(r"{root}\Microsoft\Windows\CurrentVersion\Run"),
            approved: format!(r"{root}\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"),
            line: format!("\"{}\" {}", program.display(), crate::TRAY_ONLY),
        }
    }

    pub fn is_on(&self) -> bool {
        let is_off =
            read(HKEY_CURRENT_USER, &self.approved, Self::NAME, RRF_RT_REG_BINARY).is_some_and(|f| f.first().is_some_and(|f| f & 1 == 1));
        read_text(HKEY_CURRENT_USER, &self.run, Self::NAME).is_some() && !is_off
    }

    /// False when Windows refuses.
    pub fn set(&self, on: bool) -> bool {
        if !on {
            return delete_value(&self.run, Self::NAME);
        }
        let (path, name) = (HSTRING::from(&self.run), HSTRING::from(Self::NAME));
        let line: Vec<u16> = self.line.encode_utf16().chain([0]).collect();
        // SAFETY: the names end in zero, and the size given is that of the text, zero included. All of them outlive the call.
        let result = unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, &path, &name, REG_SZ.0, Some(line.as_ptr().cast()), size_of_val(line.as_slice()) as u32)
        };
        // The user asked for it here, so that outranks an earlier "off" in Task Manager.
        result == ERROR_SUCCESS && delete_value(&self.approved, Self::NAME)
    }
}

fn delete_value(path: &str, name: &str) -> bool {
    let (path, name) = (HSTRING::from(path), HSTRING::from(name));
    // SAFETY: both names end in zero and outlive the call.
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &path, &name) };
    result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND
}

// The country and the clock

pub fn separators() -> Separators {
    const DECIMAL: u32 = 0xE;
    const THOUSANDS: u32 = 0xF;
    let usual = Separators::default();
    let read = |what| {
        let mut text = [0; 8];
        // SAFETY: no name means the user's own settings. Windows writes at most as much as the buffer holds.
        let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut text)) };
        // The length counts the zero at the end.
        let text = text.get(..usize::try_from(length).ok()?.checked_sub(1)?)?;
        String::from_utf16(text).ok()
    };
    Separators { decimal: read(DECIMAL).unwrap_or(usual.decimal), thousands: read(THOUSANDS).unwrap_or(usual.thousands) }
}

pub fn local_time() -> WallClock {
    // SAFETY: takes nothing and returns plain numbers.
    let now = unsafe { GetLocalTime() };
    let small = |v: u16| u8::try_from(v).unwrap_or(0);
    WallClock {
        year: now.wYear,
        month: small(now.wMonth),
        day: small(now.wDay),
        weekday: small(now.wDayOfWeek),
        hour: small(now.wHour),
        minute: small(now.wMinute),
        second: small(now.wSecond),
        millisecond: now.wMilliseconds,
    }
}

/// How long nobody has touched the keyboard or the mouse.
pub fn idle_time() -> Duration {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, ..Default::default() };
    // SAFETY: the structure says how large it is and outlives the call. The second one takes nothing and returns a number.
    let (is_known, now) = unsafe { (GetLastInputInfo(&mut last).as_bool(), GetTickCount()) };
    // Both count milliseconds, and start again from zero every seven weeks.
    if is_known { Duration::from_millis(now.wrapping_sub(last.dwTime).into()) } else { Duration::ZERO }
}

// Files and the clipboard. All of these can take a while, so never call them on the thread of the window.

/// The shell asks before overwriting a file. Keep the names of private backups out of Recent Items.
pub fn choose_backup(owner: Option<WindowId>, save: bool) -> Result<Option<PathBuf>, String> {
    choose_file(owner, save, false)
}

pub(crate) fn choose_application(owner: Option<WindowId>) -> Result<Option<PathBuf>, String> {
    choose_file(owner, false, true)
}

fn choose_file(owner: Option<WindowId>, save: bool, application: bool) -> Result<Option<PathBuf>, String> {
    use windows::Win32::{
        Foundation::ERROR_CANCELLED,
        UI::Shell::{FOS_DONTADDTORECENT, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileSaveDialog, IFileDialog},
    };
    const FAILED: &str = "Windows could not open the file picker. Try again.";
    // SAFETY: all COM objects live on this worker thread and drop before CoUninitialize.
    // Windows owns the dialog. Its one allocated path is copied and freed once.
    let result = unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return Err(FAILED.into());
        }
        let ask = || -> windows::core::Result<PathBuf> {
            let class = if save { &FileSaveDialog } else { &FileOpenDialog };
            let dialog: IFileDialog = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)?;
            let mode = if save { FOS_OVERWRITEPROMPT } else { FOS_FILEMUSTEXIST };
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_DONTADDTORECENT | mode)?;
            if application {
                use windows::Win32::UI::Shell::FOS_NODEREFERENCELINKS;
                dialog.SetOptions(dialog.GetOptions()? | FOS_NODEREFERENCELINKS)?;
                dialog.SetTitle(w!("Choose an application for a high temperature warning"))?;
                dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Applications"), pszSpec: w!("*.exe") }])?;
                dialog.SetDefaultExtension(w!("exe"))?;
            } else {
                dialog.SetTitle(if save { w!("Save a noCUE backup") } else { w!("Review a noCUE backup") })?;
                dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("noCUE backups"), pszSpec: w!("*.nocue") }])?;
                dialog.SetDefaultExtension(w!("nocue"))?;
            }
            if save {
                dialog.SetFileName(w!("noCUE backup.nocue"))?;
            }
            dialog.Show(owner.map(WindowId::handle))?;
            let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.0.cast_const().cast()));
            Ok(path)
        };
        let result = ask();
        CoUninitialize();
        result
    };
    match result {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(None),
        Err(_) => Err(FAILED.into()),
    }
}

/// A child process must never inherit administrator rights from an elevated window.
pub(crate) fn ordinary_user() -> bool {
    use windows::Win32::{
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::OpenProcessToken,
    };
    let mut token = HANDLE::default();
    let mut flags = TOKEN_ELEVATION::default();
    let size = size_of::<TOKEN_ELEVATION>() as u32;
    let mut read = 0;
    // SAFETY: query our own process, pass live storage of the exact requested size and close the token exactly once on success.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let result = GetTokenInformation(token, TokenElevation, Some((&raw mut flags).cast()), size, &mut read);
        let _ = CloseHandle(token);
        result.is_ok() && read == size && flags.TokenIsElevated == 0
    }
}

pub(crate) fn fixed_drive(letter: u8) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    let root = HSTRING::from(format!("{}:\\", char::from(letter)));
    // SAFETY: the root name is terminated and lives through this synchronous call. DRIVE_FIXED is 3.
    unsafe { GetDriveTypeW(&root) == 3 }
}

pub(crate) fn system_directory() -> Option<PathBuf> {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 261];
    // SAFETY: Windows writes no more than the buffer size passed by the binding.
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    (length != 0 && length < buffer.len()).then(|| PathBuf::from(OsString::from_wide(&buffer[..length])))
}

/// Lets the user choose pictures. Empty when they changed their mind.
pub fn choose_pictures(owner: Option<WindowId>) -> Result<Vec<PathBuf>, String> {
    // SAFETY: COM is set up for this thread only for as long as the dialog is used, and `ask_for_pictures` lets go of all
    // of it before it returns.
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return Ok(Vec::new());
        }
        let files = ask_for_pictures(owner).unwrap_or_default();
        CoUninitialize();
        Ok(files)
    }
}

/// # Safety
/// COM must be set up on this thread.
unsafe fn ask_for_pictures(owner: Option<WindowId>) -> windows::core::Result<Vec<PathBuf>> {
    let types = [COMDLG_FILTERSPEC { pszName: w!("Pictures"), pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.gif") }];
    // SAFETY: COM is set up, as the caller promises. The strings are constants, and every name Windows hands out is given back once.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
        dialog.SetTitle(w!("Add pictures for the pump screen"))?;
        dialog.SetFileTypes(&types)?;
        dialog.Show(owner.map(WindowId::handle))?;
        let chosen = dialog.GetResults()?;
        let mut files = Vec::new();
        for index in 0..chosen.GetCount()? {
            let name = chosen.GetItemAt(index)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            files.push(PathBuf::from(OsString::from_wide(name.as_wide())));
            CoTaskMemFree(Some(name.0.cast_const().cast()));
        }
        Ok(files)
    }
}

/// No service-supplied address, device identifiers or query parameters.
pub fn open_firmware() -> bool {
    open(Path::new("https://www.corsair.com/firmware-updater/index.html"))
}

/// Opens a file in the program Windows has for it. False when that didn't work.
pub fn open(file: &Path) -> bool {
    let name: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the name ends in zero and outlives the call. COM is set up for this thread around it, as some programs need it to start.
    unsafe {
        let is_set_up = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = ShellExecuteW(None, w!("open"), PCWSTR(name.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        if is_set_up {
            CoUninitialize();
        }
        // A number and not really a handle: anything up to 32 is an error.
        result.0 as usize > 32
    }
}

/// Start the verified installer while its file is locked. The caller releases
/// that lock before waiting on the worker, or drops the wait when quitting.
pub fn start_setup(file: &Path) -> Result<impl FnOnce() -> Result<(), String>, String> {
    use windows::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{INFINITE, WaitForSingleObject},
        UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
    };

    let name = HSTRING::from(file.as_os_str());
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(name.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the terminated strings and request outlive the synchronous call.
    // Balance only our successful COM initialisation on this thread.
    let started = unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = ShellExecuteExW(&mut request);
        if initialized {
            CoUninitialize();
        }
        result
    };
    if started.is_err() || request.hProcess.is_invalid() {
        return Err("Setup didn’t start. Check the Windows prompt or try again.".into());
    }
    // SAFETY: SEE_MASK_NOCLOSEPROCESS transfers the returned process handle to us.
    let process = unsafe { Owned::new(request.hProcess) };
    Ok(move || {
        // SAFETY: the owned handle stays open for the whole wait.
        if unsafe { WaitForSingleObject(*process, INFINITE) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err("Windows couldn’t confirm that Setup closed. Check Setup before continuing.".into())
        }
    })
}

pub fn update_error(message: &str) {
    show_error("noCUE update", message);
}

pub fn show_error(title: &str, message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
    // SAFETY: the text and title remain alive for this synchronous Windows dialog.
    unsafe {
        let _ = MessageBoxW(None, &HSTRING::from(message), &HSTRING::from(title), MB_ICONWARNING | MB_OK);
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> Result<[u8; 32], String> {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut digest = [0; 32];
    if bytes.len() > 100 * 1024 * 1024 {
        return Err("The update is too large.".into());
    }
    // SAFETY: the OS provides the SHA-256 pseudo-handle. Input fits a ULONG,
    // the destination is exactly 32 bytes, and the call is synchronous.
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) }.ok().map_err(|_| "Windows could not verify the update.")?;
    Ok(digest)
}

/// Puts text on the clipboard. False when another program doesn't let go of it.
pub fn copy(text: &str) -> bool {
    let text: Vec<u16> = text.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().chain([0]).collect();
    // SAFETY: a window of a class that Windows itself provides, made and destroyed on this thread. The clipboard has to belong to one.
    let Ok(owner) =
        (unsafe { CreateWindowExW(Default::default(), w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, None, None) })
    else {
        return false;
    };
    let is_copied = copy_as(owner, &text);
    // SAFETY: made above, on the same thread.
    let _ = unsafe { DestroyWindow(owner) };
    is_copied
}

fn copy_as(owner: HWND, text: &[u16]) -> bool {
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(40));
        }
        // SAFETY: the clipboard is closed again on every way out. The memory is exactly as large as the text, is only written while it
        // is locked, and belongs to Windows once it has been handed over. Until then it is freed here.
        unsafe {
            if OpenClipboard(Some(owner)).is_err() {
                continue;
            }
            let handed_over = EmptyClipboard().and_then(|()| GlobalAlloc(GMEM_MOVEABLE, size_of_val(text))).and_then(|memory| {
                let target = GlobalLock(memory);
                if !target.is_null() {
                    text.as_ptr().copy_to_nonoverlapping(target.cast(), text.len());
                    let _ = GlobalUnlock(memory);
                }
                SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))).inspect_err(|_| {
                    let _ = GlobalFree(Some(memory));
                })
            });
            let _ = CloseClipboard();
            return handed_over.is_ok();
        }
    }
    false
}

// Notifications. `toasts.rs` does the rest, without any unsafe code.

/// Tells Windows which entry in the start menu this program belongs to. Call before there is any window.
pub fn introduce(app: &str) {
    // SAFETY: the id is a string that ends in zero and outlives the call.
    let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(app)) };
}

/// Whether the start menu has an entry with this id. Finding out loads a good part of the shell, so only ask when somebody wants to
/// know.
pub fn is_in_start_menu(app: &HSTRING) -> bool {
    let name = HSTRING::from(format!(r"shell:AppsFolder\{}", app.to_string_lossy()));
    if windows::core::init_mta().is_err() {
        return false;
    }
    // SAFETY: COM is set up. The name is a string that ends in zero and outlives the call.
    unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&name, None) }.is_ok()
}

/// What Windows calls when a notification is clicked. It is its own factory: there is nothing in it that needs a second one.
struct Clicks(fn(&str));

implement_decl! {
    impl Clicks as Clicks_Impl: [IClassFactory, INotificationActivationCallback]
}

impl IClassFactory_Impl for Clicks_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, interface: *const GUID, object: *mut *mut c_void) -> windows::core::Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        // SAFETY: COM passes in what `QueryInterface` expects as well: the id of an interface, and a place for the answer.
        unsafe { self.QueryInterface(interface, object) }.ok()
    }

    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

impl INotificationActivationCallback_Impl for Clicks_Impl {
    fn Activate(&self, _: &PCWSTR, argument: &PCWSTR, _: *const NOTIFICATION_USER_INPUT_DATA, _: u32) -> windows::core::Result<()> {
        // SAFETY: a string that ends in zero and lasts as long as this call. Checked for null first.
        let argument = if argument.is_null() { String::new() } else { unsafe { argument.to_string() }.unwrap_or_default() };
        // Nothing may unwind into Windows.
        let _ = catch_unwind(AssertUnwindSafe(|| (self.0)(&argument)));
        Ok(())
    }
}

/// From now on, and until the program ends, Windows passes on what was said in the notification that the user clicked. It does so on a
/// thread of its own. `activator` is the number under which it looks for this program.
pub fn listen_for_clicks(activator: &GUID, listener: fn(&str)) -> windows::core::Result<()> {
    windows::core::init_mta()?;
    let clicks: IClassFactory = Clicks(listener).into();
    // SAFETY: COM is set up and stays so. It keeps the object for as long as it needs it, and copies the number.
    unsafe { CoRegisterClassObject(activator, &clicks, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE) }.map(drop)
}

/// Whether a service is off because somebody wanted that: it was stopped in good order, it is never started, or there is none. Not when
/// it crashed, and not when Windows doesn't say.
pub fn is_switched_off(service: &str) -> bool {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: the name is a string that ends in zero and outlives the call. Each handle is checked, belongs to this function alone and
    // is closed once. The status is written to a variable that outlives the call.
    let result = unsafe {
        OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).map(|m| Owned::new(m)).and_then(|manager| {
            let service = Owned::new(OpenServiceW(*manager, &HSTRING::from(service), SERVICE_QUERY_STATUS)?);
            QueryServiceStatus(*service, &mut status)
        })
    };
    match result {
        Ok(()) => status.dwCurrentState == SERVICE_STOPPED && [0, ERROR_SERVICE_NEVER_STARTED.0].contains(&status.dwWin32ExitCode),
        Err(problem) => problem.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult(),
    }
}

/// Hands memory that is no longer needed back to Windows. For when the window has closed and may not come back today.
pub fn give_back_memory() {
    #[repr(C)]
    struct Optimize {
        version: u32,
        flags: u32,
    }
    let details = Optimize { version: 1, flags: 0 };
    // SAFETY: the structure is the one this call expects and outlives it. No heap given means all of them. The second call only
    // concerns this program, and "-1, -1" is the documented way to give back what isn't in use.
    unsafe {
        let _ = HeapSetInformation(None, HeapOptimizeResources, Some((&raw const details).cast()), size_of::<Optimize>());
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        os::windows::io::AsRawHandle,
        process::{Child, Command, Stdio},
    };

    use windows::{
        Win32::{
            Foundation::{FILETIME, WIN32_ERROR},
            System::{
                Com::CoCreateInstance,
                DataExchange::GetClipboardData,
                Recovery::{GetApplicationRestartSettings, UnregisterApplicationRestart},
                Registry::{REG_BINARY, RegDeleteTreeW},
                RestartManager::{
                    CCH_RM_SESSION_KEY, RM_APP_TYPE, RM_PROCESS_INFO, RM_UNIQUE_PROCESS, RmEndSession, RmGetList, RmOtherWindow,
                    RmRegisterResources, RmShutdown, RmStartSession,
                },
                Threading::GetProcessTimes,
            },
            UI::WindowsAndMessaging::{
                DispatchMessageW, ENDSESSION_CLOSEAPP, FindWindowExW, IDOK, MSG, PM_REMOVE, PeekMessageW, SendMessageW, TranslateMessage,
                WM_COMMAND, WM_SETTEXT,
            },
        },
        core::PWSTR,
    };

    use super::*;

    /// A corner of the registry that nothing else uses, gone again after the test.
    struct Corner(String);

    impl Corner {
        fn new(name: &str) -> Self {
            Self(format!(r"Software\noCUE.Tests.{name}-{}", std::process::id()))
        }
    }

    impl Drop for Corner {
        fn drop(&mut self) {
            let path = HSTRING::from(&self.0);
            // SAFETY: the name ends in zero and outlives the call.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &path) };
        }
    }

    #[test]
    fn starting_with_windows_is_one_value_and_respects_task_manager() {
        let corner = Corner::new("startup");
        let startup = Startup::under(&corner.0, Path::new(r"C:\Program Files\noCUE\noCUE.exe"));
        assert!(!startup.is_on());
        assert!(startup.set(false), "already off is fine");
        assert!(startup.set(true) && startup.is_on());
        assert_eq!(
            read_text(HKEY_CURRENT_USER, &startup.run, Startup::NAME).as_deref(),
            Some(r#""C:\Program Files\noCUE\noCUE.exe" --tray"#)
        );

        // Switched off in Task Manager
        let (path, name) = (HSTRING::from(&startup.approved), HSTRING::from(Startup::NAME));
        let off = [3u8, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        // SAFETY: the names end in zero, and the size given is that of the data. All of them outlive the call.
        let written =
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &path, &name, REG_BINARY.0, Some(off.as_ptr().cast()), off.len() as u32) };
        assert_eq!(written, ERROR_SUCCESS);
        assert!(!startup.is_on());
        assert!(startup.set(true) && startup.is_on(), "switching it on here outranks that");
        assert!(startup.set(false) && !startup.is_on());
    }

    #[test]
    fn only_one_app_can_run() {
        let name = format!("noCUE.Tests.{}", std::process::id());
        let first = claim(&name).expect("nobody has it yet");
        assert!(claim(&name).is_none());
        drop(first);
        assert!(claim(&name).is_some());
    }

    fn handle_messages() {
        let mut message = MSG::default();
        // SAFETY: the structure outlives the calls, which only handle messages of this thread.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    #[test]
    fn the_answer_is_yes_but_only_the_end_is_the_end() {
        let name = format!("noCUE.Tests.Yes.{}", std::process::id());
        let ends = Rc::new(Cell::new(0));
        let listener = Listener::new(&name, {
            let ends = ends.clone();
            move |news| ends.set(ends.get() + usize::from(news == News::End))
        });
        let window = listener.as_ref().expect("a window that nobody sees").window;
        let send = |message, is_so: usize| {
            // SAFETY: the window belongs to this thread and is there. The messages hold only numbers.
            unsafe { SendMessageW(window, message, Some(WPARAM(is_so)), Some(LPARAM(ENDSESSION_CLOSEAPP as isize))) }.0
        };
        assert_eq!((send(WM_QUERYENDSESSION, 0), ends.get()), (1, 0));
        // Another program has said no, so everything goes on.
        assert_eq!((send(WM_ENDSESSION, 0), ends.get()), (0, 0));
        assert_eq!((send(WM_ENDSESSION, 1), ends.get()), (0, 1));
    }

    #[test]
    fn setup_requests_restart_of_registered_apps() {
        let setup = include_str!("../../../installer/noCUE.iss");
        assert!(setup.lines().any(|line| line.trim().eq_ignore_ascii_case("RestartApplications=yes")));
    }

    #[test]
    fn registers_the_tray_command_only_for_an_update() {
        come_back_after_updates("--tray");
        let mut options = [0u16; 64];
        let (mut size, mut flags) = (options.len() as u32, 0);
        // SAFETY: Windows is told how much room there is, and everything outlives the calls. The second one takes back what the test has set.
        let read = unsafe {
            let read = GetApplicationRestartSettings(GetCurrentProcess(), Some(PWSTR(options.as_mut_ptr())), &mut size, Some(&mut flags));
            UnregisterApplicationRestart().expect("it was there");
            read
        };
        assert!(read.is_ok(), "{read:?}");
        let text = options.split(|letter| *letter == 0).next().unwrap_or_default();
        assert_eq!(String::from_utf16_lossy(text), "--tray");
        assert_eq!(flags, (RESTART_NO_CRASH | RESTART_NO_HANG | RESTART_NO_REBOOT).0);
    }

    const WAITING: &str = "NOCUE_TESTS_WAITING";

    #[test]
    #[ignore = "the program that the next test ends"]
    fn a_program_behind_its_tray_icon() {
        let Ok(name) = std::env::var(WAITING) else { return };
        let is_over = Rc::new(Cell::new(false));
        let listener = Listener::new(&name, {
            let is_over = is_over.clone();
            move |news| is_over.set(is_over.get() || news == News::End)
        });
        assert!(listener.is_some());
        // It doesn't stay for ever, even if nobody comes.
        for _ in 0..2000 {
            handle_messages();
            if is_over.get() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("nobody has asked it to end");
    }

    /// With the real Restart Manager, which only hears of this one program. It has nothing but the window that is never shown.
    #[test]
    fn setup_can_end_the_app_while_only_its_tray_icon_is_there() {
        let name = format!("noCUE.Tests.Setup.{}", std::process::id());
        let mut program = Command::new(std::env::current_exe().expect("this one"))
            .args(["--ignored", "--exact", "desktop::tests::a_program_behind_its_tray_icon"])
            .env(WAITING, &name)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("it starts");
        let class = HSTRING::from(&name);
        let wait = || std::thread::sleep(Duration::from_millis(10));
        // SAFETY: the name ends in zero and outlives the call.
        let is_there = (0..1500).any(|_| (wait(), unsafe { FindWindowW(&class, PCWSTR::null()) }.is_ok()).1);
        let asked = is_there.then(|| ask_like_setup(&program));
        let ended = (0..500).find_map(|_| (wait(), program.try_wait().ok().flatten()).1);
        // Nothing stays behind, whatever has happened.
        let _ = program.kill();
        let _ = program.wait();
        assert_eq!(asked, Some((1, RmOtherWindow, ERROR_SUCCESS)));
        assert!(ended.is_some_and(|status| status.success()), "{ended:?}");
    }

    /// How many programs it found, what kind the first one is, and what came of asking them to end. Nobody is forced.
    fn ask_like_setup(program: &Child) -> (u32, RM_APP_TYPE, WIN32_ERROR) {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let (mut session, mut needed, mut count, mut reasons) = (0, 0, 1, 0);
        let mut found = RM_PROCESS_INFO::default();
        // SAFETY: everything that is written to outlives the calls and is as large as they are told: the key has the length that Windows asks
        // for, and there is room for the one program that is counted. The handle belongs to `program`.
        unsafe {
            GetProcessTimes(HANDLE(program.as_raw_handle()), &mut start, &mut end, &mut kernel, &mut user).expect("it runs");
            assert_eq!(RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())), ERROR_SUCCESS);
            let only = RM_UNIQUE_PROCESS { dwProcessId: program.id(), ProcessStartTime: start };
            assert_eq!(RmRegisterResources(session, None, Some(&[only]), None), ERROR_SUCCESS);
            assert_eq!(RmGetList(session, &mut needed, &mut count, Some(&mut found), &mut reasons), ERROR_SUCCESS);
            let ended = RmShutdown(session, 0, None);
            let _ = RmEndSession(session);
            (count, found.ApplicationType, ended)
        }
    }

    #[test]
    fn a_second_launch_reaches_the_first_one() {
        let name = format!("noCUE.Tests.Listener.{}", std::process::id());
        let heard = Rc::new(Cell::new(None));
        let listener = Listener::new(&name, {
            let heard = heard.clone();
            move |news| {
                if news == News::ShowWindow {
                    heard.set(Some(news));
                }
            }
        });
        assert!(listener.is_some());
        let second = std::thread::spawn({
            let name = name.clone();
            move || show_first(&name)
        });
        for _ in 0..200 {
            handle_messages();
            if heard.get().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        second.join().expect("the second launch doesn't fail");
        assert_eq!(heard.get(), Some(News::ShowWindow));
        drop(listener);
        // SAFETY: the name ends in zero and outlives the call.
        assert!(unsafe { FindWindowW(&HSTRING::from(&name), PCWSTR::null()) }.is_err(), "the window is gone");
    }

    #[test]
    fn a_click_finds_its_way_back() {
        const ACTIVATOR: GUID = GUID::from_u128(0x8c1f4f3e_7b52_4e0a_b0a4_3f1d2f7d9c66);
        static CLICKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        fn listener(page: &str) {
            CLICKED.lock().expect("nobody panics here").push(page.into());
            assert_ne!(page, "panic");
        }
        // The thread that says something in the app doesn't live on either.
        std::thread::spawn(|| listen_for_clicks(&ACTIVATOR, listener)).join().expect("no panic").expect("Windows agrees");
        let click = |argument: PCWSTR| {
            // SAFETY: COM is set up and stays so. The string is a constant or null, which stands for a click without any argument.
            unsafe {
                let callback: INotificationActivationCallback = CoCreateInstance(&ACTIVATOR, None, CLSCTX_LOCAL_SERVER)?;
                callback.Activate(w!("noCUE.Tests"), argument, &[])
            }
        };
        assert!(click(w!("cooling")).is_ok() && click(PCWSTR::null()).is_ok());
        assert!(click(w!("panic")).is_ok(), "Windows never notices");
        assert_eq!(*CLICKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner), ["cooling", "", "panic"]);
    }

    #[test]
    fn windows_knows_its_apps_and_services() {
        assert!(is_in_start_menu(&"Microsoft.Windows.Explorer".into()));
        assert!(!is_in_start_menu(&"noCUE.Tests.nothing".into()));
        assert!(is_switched_off("noCUE.Tests.nothing"), "nobody misses what isn't installed");
        assert!(!is_switched_off("RpcSs"), "Windows can't run without this one");
    }

    // The next two would disturb whoever is working on this PC, so they only run on request (`--ignored`), and out of sight. For the
    // clipboard, start them in a window station of their own (`CreateWindowStation`), which has a clipboard of its own. For the dialog,
    // a desktop of its own is enough (`CreateDesktop`): it needs the shell, which other window stations don't have.

    #[test]
    #[ignore = "uses the clipboard"]
    fn text_reaches_the_clipboard() {
        let text = "One line\nand another: 32 °C, 日本";
        assert!(copy(text) && copy(text), "and again, over what is there");
        // SAFETY: the memory belongs to the clipboard, which stays open until the text has been copied out of it. It ends in zero.
        let read = unsafe {
            OpenClipboard(None).expect("nobody else is here");
            let memory = GetClipboardData(u32::from(CF_UNICODETEXT.0)).expect("there is text");
            let read = PCWSTR(memory.0.cast()).to_string();
            CloseClipboard().expect("it was open");
            read
        };
        assert_eq!(read.expect("it is text"), text.replace('\n', "\r\n"));
    }

    #[test]
    #[ignore = "opens a dialog"]
    fn pictures_can_be_chosen() {
        let picture = std::env::temp_dir().join(format!("noCUE.Tests.{}.png", std::process::id()));
        std::fs::write(&picture, "only its name matters").expect("a file for the test");
        let name = HSTRING::from(picture.as_os_str());
        let asking = std::thread::spawn(|| choose_pictures(None));
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(50));
            // SAFETY: the strings end in zero and outlive the calls. Windows checks that the windows still exist.
            unsafe {
                let Ok(dialog) = FindWindowW(w!("#32770"), w!("Add pictures for the pump screen")) else { continue };
                // The box for the file name sits inside a combo box inside another one.
                let field = [w!("ComboBoxEx32"), w!("ComboBox"), w!("Edit")]
                    .into_iter()
                    .try_fold(dialog, |window, class| FindWindowExW(Some(window), None, class, PCWSTR::null()));
                if let Ok(field) = field {
                    // It is there before the folder has been read, and only then takes an answer.
                    std::thread::sleep(Duration::from_secs(2));
                    SendMessageW(field, WM_SETTEXT, None, Some(LPARAM(name.as_ptr() as isize)));
                    PostMessageW(Some(dialog), WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0)).expect("the dialog is there");
                    break;
                }
            }
        }
        assert_eq!(asking.join().expect("the dialog doesn't fail"), Ok(vec![picture.clone()]));
        let _ = std::fs::remove_file(picture);
    }

    #[test]
    fn windows_answers_what_it_is_asked() {
        assert!(windows_build() > 10_000);
        assert!((16..=64).contains(&tray_icon_size()));
        let separators = separators();
        assert!(!separators.decimal.is_empty() && separators.decimal != separators.thousands);
        let now = local_time();
        assert!((1..=12).contains(&now.month) && (1..=31).contains(&now.day) && now.hour < 24 && now.weekday < 7);
        // It can't be longer than Windows can count.
        assert!(idle_time() < Duration::from_secs(50 * 24 * 3600));
        looks();
        assert_eq!(read_text(HKEY_CURRENT_USER, r"Software\noCUE.Tests.nothing", "here"), None);
    }
}
