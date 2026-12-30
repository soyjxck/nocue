// SPDX-License-Identifier: GPL-3.0-or-later
//! The programs that have a window, for the user to choose one.
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, SIZE},
        Graphics::{
            Dwm::{DWM_CLOAKED_APP, DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{
                BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits,
                GetObjectW, HBITMAP,
            },
        },
        Storage::{
            FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
            Packaging::Appx::GetApplicationUserModelId,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            Threading::PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::{
            Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY},
            WindowsAndMessaging::{
                EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, GetWindowTextW, IsWindowVisible, WINDOW_EX_STYLE,
                WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            },
        },
    },
    core::{BOOL, HSTRING, PWSTR},
};

use super::{FRAME, class_of, handle, open, path_of, process_in_frame, process_of, text};
use crate::programs::{Icon, Program};

/// Every program once, the one that was in front last first. noCUE itself isn't one of them. `icon`: its width in pixels. Takes a moment.
pub(crate) fn windows(icon: u32) -> Vec<Program> {
    // On a thread of its own, because the shell wants to be set up in one way only.
    std::thread::scope(|scope| scope.spawn(|| find(icon)).join()).unwrap_or_default()
}

fn find(icon: u32) -> Vec<Program> {
    let _shell = Shell::new();
    let mut found: Vec<Program> = Vec::new();
    for window in top_windows() {
        let Some((process, title)) = shown(window) else { continue };
        let Some(path) = path_of(process) else { continue };
        if found.iter().any(|program| program.path == path) {
            continue;
        }
        let app = store_app(process);
        // The files of store apps have neither a name nor a picture that anybody should see.
        let name = if app.is_some() { None } else { description(&path) };
        let icon = picture(&app.map_or_else(|| path.clone(), |id| format!(r"shell:AppsFolder\{id}")), icon);
        found.push(Program { name: name.unwrap_or_else(|| title.clone()), title, path, icon });
    }
    found
}

/// COM on this thread, as the shell needs it.
struct Shell(bool);

impl Shell {
    fn new() -> Self {
        // SAFETY: on a new thread that nobody else has set up.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: follows one successful CoInitializeEx on the same thread, and everything from COM is gone by now.
            unsafe { CoUninitialize() };
        }
    }
}

fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn note(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: the list below, which nobody else uses until EnumWindows returns.
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
        BOOL::from(true)
    }
    let mut list: Vec<HWND> = Vec::new();
    // SAFETY: `note` is only called before this returns, with the list as it is given here.
    let _ = unsafe { EnumWindows(Some(note), LPARAM(&raw mut list as isize)) };
    list
}

/// The process and the title of a window that Alt+Tab would show. Also of one that is put away, or on another virtual desktop.
fn shown(window: HWND) -> Option<(u32, String)> {
    let (mut wide, mut cloaked) = ([0; 256], 0u32);
    // SAFETY: only questions about a window that may be gone, and each answer fits where it is to go.
    let (is_visible, is_owned, style) = unsafe {
        GetWindowTextW(window, &mut wide);
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        (IsWindowVisible(window).as_bool(), GetWindow(window, GW_OWNER).is_ok(), GetWindowLongPtrW(window, GWL_EXSTYLE))
    };
    let has = |bit: WINDOW_EX_STYLE| style as u32 & bit.0 != 0;
    let title = text(&wide);
    if !is_visible || title.trim().is_empty() || cloaked & DWM_CLOAKED_APP != 0 {
        return None;
    }
    if !has(WS_EX_APPWINDOW) && (is_owned || has(WS_EX_TOOLWINDOW) || has(WS_EX_NOACTIVATE)) {
        return None;
    }
    let process = match class_of(window).as_str() {
        FRAME => process_in_frame(window)?,
        // The desktop itself, and parts of Windows that are always there and never seen.
        "Progman" | "WorkerW" | "Shell_TrayWnd" => return None,
        "Windows.UI.Core.CoreWindow" if cloaked != 0 => return None,
        _ => process_of(window),
    };
    (process != 0 && process != std::process::id()).then_some((process, title))
}

/// The id of a store app. `None` for every other program.
fn store_app(process: u32) -> Option<String> {
    let process = open(process, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut wide = [0; 256];
    let mut length = wide.len() as u32;
    // SAFETY: `length` says how much the buffer takes.
    let answer = unsafe { GetApplicationUserModelId(handle(&process), &mut length, Some(PWSTR(wide.as_mut_ptr()))) };
    answer.is_ok().then(|| text(&wide)).filter(|id| !id.is_empty())
}

/// What a program calls itself, as in the Task Manager.
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the block is as large as Windows wants it. Whatever VerQueryValueW finds lies inside of it, with the length that it gives: that is
    // checked for the first, and the second is text whose length counts characters. The block is there until both have been copied.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 || size > 1 << 20 {
            return None;
        }
        // Of u32, so that everything in it lies as it has to.
        let mut block = vec![0u32; (size as usize).div_ceil(4)];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;
        let find = |what: &str| {
            let (mut place, mut length) = (std::ptr::null_mut(), 0);
            let is_there = VerQueryValueW(block.as_ptr().cast(), &HSTRING::from(what), &mut place, &mut length).as_bool();
            (is_there && !place.is_null() && length > 0).then_some((place, length as usize))
        };
        let (place, length) = find(r"\VarFileInfo\Translation")?;
        let [language, page] = (length >= 4).then(|| place.cast::<[u16; 2]>().read_unaligned())?;
        let (place, length) = find(&format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription"))?;
        let name = text(std::slice::from_raw_parts(place.cast::<u16>(), length));
        Some(name.trim().to_owned()).filter(|name| !name.is_empty())
    }
}

/// `name`: a path, or how the shell calls an app.
fn picture(name: &str, size: u32) -> Option<Icon> {
    let size = i32::try_from(size.clamp(16, 256)).ok()?;
    // SAFETY: COM is set up on this thread. The bitmap is ours, and is given back once.
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(name), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
        let icon = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        icon
    }
}

fn pixels(bitmap: HBITMAP) -> Option<Icon> {
    let mut about = BITMAP::default();
    // SAFETY: the structure is as large as it says.
    let known = unsafe { GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut about).cast())) };
    let (width, height) = (u32::try_from(about.bmWidth).ok()?, u32::try_from(about.bmHeight).ok()?);
    if known == 0 || !(1..=512).contains(&width) || !(1..=512).contains(&height) {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: about.bmWidth,
            // From the top to the bottom.
            biHeight: -about.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: the buffer takes as many lines of 32 bits as are asked for. The context is ours, and is given back once.
    let lines = unsafe {
        let context = CreateCompatibleDC(None);
        let lines = GetDIBits(context, bitmap, 0, height, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(context);
        lines
    };
    if lines != about.bmHeight {
        return None;
    }
    // Old pictures know nothing of transparency.
    let is_opaque = pixels.as_chunks().0.iter().all(|[_, _, _, alpha]| *alpha == 0);
    for [first, _, third, alpha] in pixels.as_chunks_mut().0 {
        std::mem::swap(first, third);
        if is_opaque {
            *alpha = 255;
        }
    }
    Some(Icon { width, height, pixels })
}
