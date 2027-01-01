// SPDX-License-Identifier: GPL-3.0-or-later
//! Only the interactive desktop can approve an MCP write. An argument from the
//! model is never evidence of approval. The negative choice is the default.
use windows::{
    Win32::UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MessageBoxW},
    core::{HSTRING, w},
};

pub fn ask(action: &str) -> bool {
    let safe =
        action.chars().filter(|c| !c.is_control() && !matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).collect::<String>();
    let message = HSTRING::from(format!("An MCP client wants to change noCUE.\n\n{safe}\n\nAllow this change once?"));
    // SAFETY: Windows only reads both strings during the synchronous call.
    unsafe { MessageBoxW(None, &message, w!("noCUE · Confirm change"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES }
}
