// SPDX-License-Identifier: GPL-3.0-or-later
//! Only the interactive desktop can approve an MCP write. An argument from the
//! model is never evidence of approval. The negative choice is the default.
use crate::mcp::Cancellation;
use std::cell::RefCell;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            EnumThreadWindows, IDNO, IDYES, KillTimer, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MessageBoxW, PostMessageW, SetTimer,
            WM_COMMAND,
        },
    },
    core::{BOOL, HSTRING, w},
};

thread_local! {
    static REQUEST: RefCell<Option<Cancellation>> = const { RefCell::new(None) };
}

unsafe extern "system" fn decline(window: HWND, _: LPARAM) -> BOOL {
    // SAFETY: only windows on this dedicated approval thread are enumerated.
    // A Yes/No message box ignores WM_CLOSE. Choose No instead.
    let _ = unsafe { PostMessageW(Some(window), WM_COMMAND, WPARAM(IDNO.0 as usize), LPARAM(0)) };
    BOOL(1)
}

unsafe extern "system" fn check(_: HWND, _: u32, _: usize, _: u32) {
    if REQUEST.with_borrow(|request| request.as_ref().is_some_and(Cancellation::cancelled)) {
        // SAFETY: synchronous enumeration of this thread, no data pointers.
        let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(decline), LPARAM(0)) };
    }
}

pub fn ask(action: &str, cancel: &Cancellation) -> bool {
    if cancel.cancelled() {
        return false;
    }
    let safe =
        action.chars().filter(|c| !c.is_control() && !matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).collect::<String>();
    let message = HSTRING::from(format!("An MCP client wants to change noCUE.\n\n{safe}\n\nAllow this change once?"));
    REQUEST.set(Some(cancel.clone()));
    // SAFETY: the timer and its callback run on the message box thread only.
    // No pointer outlives this call and both strings live until it returns.
    let allowed = unsafe {
        let timer = SetTimer(None, 0, 100, Some(check));
        if timer == 0 {
            false
        } else {
            let answer = MessageBoxW(None, &message, w!("noCUE · Confirm change"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2);
            let _ = KillTimer(None, timer);
            answer == IDYES
        }
    };
    REQUEST.set(None);
    allowed && !cancel.cancelled()
}
