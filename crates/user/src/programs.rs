// SPDX-License-Identifier: GPL-3.0-or-later
//! The programs that have a window, from which the user chooses the one that a scene is for.
use crate::{cues::cue_for, native};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// As it calls itself, for example "Hollow Knight".
    pub name: String,
    /// Of its window.
    pub title: String,
    /// Of its file.
    pub path: String,
    pub icon: Option<Icon>,
}

/// Premultiplied RGBA, line by line from the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The one that was in front last comes first. noCUE itself isn't one of them. `icon`: how wide their icons are to be, in pixels.
/// Takes a moment, so never call it on the UI thread.
pub fn programs(icon: u32) -> Vec<Program> {
    native::program_windows(icon)
}

impl Program {
    /// The shortest cue that means it and none of the others.
    pub fn cue<'a>(&self, others: impl IntoIterator<Item = &'a Program>) -> String {
        cue_for(&self.path, others.into_iter().map(|other| other.path.as_str()))
    }
}
