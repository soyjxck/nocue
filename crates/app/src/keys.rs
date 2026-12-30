// SPDX-License-Identifier: GPL-3.0-or-later
//! Keys that a device reports to noCUE instead of typing them itself. The service only hears them. Whatever has to be pressed for them is
//! pressed here, because only a program of the user who sits in front of the PC can do that.

use nocue_core::key::KeyNews;

/// Something happened to a key that the app has to do something about. In the order in which it happened, and on the window's thread.
///
/// Nothing is pressed yet, and the service isn't told that anybody would (`Request::Hands`), so it doesn't send any.
pub fn reported(_news: &KeyNews) {}
