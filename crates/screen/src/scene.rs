// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Weak;

use nocue_core::{color::Rgb, screen::ScreenMedia};

use crate::{
    clock::Clock,
    design::{Ground, Part},
    dial::Dial,
    palette::Palette,
};

/// Everything that decides how the picture looks, and nothing else: equal scenes give equal pictures.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub palette: Palette,
    pub face: Face,
    /// For a face with something on it that moves by itself: the frame it is in, out of `design::LOOP`.
    pub phase: Option<u16>,
}

impl Scene {
    pub fn picture(&self) -> Option<&Picture> {
        match &self.face {
            Face::Image { picture, .. } | Face::Design { picture, .. } => picture.as_ref(),
            _ => None,
        }
    }

    /// The same for every frame of an animation or a movement.
    pub fn standing_still(&self) -> Self {
        let mut scene = Self { phase: self.phase.map(|_| 0), ..self.clone() };
        if let Face::Image { picture: Some(picture), .. } | Face::Design { picture: Some(picture), .. } = &mut scene.face {
            picture.frame = 0;
        }
        scene
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Face {
    Gauge(Dial),
    Dual(Dial, Dial),
    Clock(Clock),
    Image {
        /// What is behind a picture that does not cover everything.
        backdrop: Rgb,
        /// The user has not chosen one yet. Not while one is only being loaded.
        is_missing: bool,
        picture: Option<Picture>,
        reading: Option<Dial>,
        overlay: Vec<Part>,
    },
    Design {
        ground: Ground,
        picture: Option<Picture>,
        parts: Vec<Part>,
    },
    /// Instead of a dark screen, which would look broken: what is missing, and what to do about it.
    Message([&'static str; 2]),
}

/// One frame of the user's media, which it does not keep alive.
#[derive(Clone)]
pub struct Picture {
    pub media: Weak<dyn ScreenMedia>,
    pub frame: usize,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.frame == other.frame && self.media.ptr_eq(&other.media)
    }
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "frame {}", self.frame)
    }
}
