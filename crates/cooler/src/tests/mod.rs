// SPDX-License-Identifier: GPL-3.0-or-later
macro_rules! cases {
    ($case:ident; $( $name:ident($($arg:expr),*) ),+ $(,)?) => {
        $(#[test] fn $name(){ $case($($arg),*); })+
    };
}

use crate::fake;

mod behavior;
mod failures;
mod guard;
mod lighting;
mod safety;
