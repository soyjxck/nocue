// SPDX-License-Identifier: GPL-3.0-or-later
use std::rc::Rc;

use nocue_window::{Choice, Choices};
use slint::{Model, ModelRc, VecModel};

/// A list on show. Only rows that differ are touched, so that the focus and the mouse stay where they are, and nothing is drawn again
/// that looks the same.
pub struct Rows<T: Clone + PartialEq + 'static>(Rc<VecModel<T>>);

impl<T: Clone + PartialEq + 'static> Default for Rows<T> {
    fn default() -> Self {
        Self(Rc::default())
    }
}

impl<T: Clone + PartialEq + 'static> Rows<T> {
    pub fn show(&self, rows: impl IntoIterator<Item = T>) -> ModelRc<T> {
        let mut count = 0;
        for row in rows {
            match self.0.row_data(count) {
                Some(old) if old == row => {}
                Some(_) => self.0.set_row_data(count, row),
                None => self.0.push(row),
            }
            count += 1;
        }
        while self.0.row_count() > count {
            self.0.remove(self.0.row_count() - 1);
        }
        self.0.clone().into()
    }
}

impl Rows<Choice> {
    pub fn choices(&self, items: impl IntoIterator<Item = Choice>, chosen: &str) -> Choices {
        let mut current = -1;
        let items = self.show(items.into_iter().enumerate().map(|(i, item)| {
            if item.id == chosen {
                current = index(Some(i));
            }
            item
        }));
        Choices { items, current }
    }
}

pub fn choice(id: impl Into<slint::SharedString>, name: impl Into<slint::SharedString>, detail: impl Into<slint::SharedString>) -> Choice {
    Choice { id: id.into(), name: name.into(), detail: detail.into() }
}

/// A place in a list the way Slint wants it: -1 for none.
pub fn index(place: Option<usize>) -> i32 {
    place.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1)
}

/// The way back.
pub fn place(index: i32) -> Option<usize> {
    usize::try_from(index).ok()
}
