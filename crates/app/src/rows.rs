// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_window::{Choice, Choices, ModelRc};

/// A list on show. Only rows that differ are touched, so that the focus and the mouse stay where they are, and nothing is drawn again
/// that looks the same.
pub struct Rows<T: Clone + PartialEq + 'static>(ModelRc<T>);

impl<T: Clone + PartialEq + 'static> Default for Rows<T> {
    fn default() -> Self {
        Self(ModelRc::default())
    }
}

impl<T: Clone + PartialEq + 'static> Rows<T> {
    pub fn show(&self, rows: impl IntoIterator<Item = T>) -> ModelRc<T> {
        self.0.update(rows);
        self.0.clone()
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

pub fn choice(id: impl Into<String>, name: impl Into<String>, detail: impl Into<String>) -> Choice {
    Choice { id: id.into(), name: name.into(), detail: detail.into() }
}

/// List positions use -1 for no selection.
pub fn index(place: Option<usize>) -> i32 {
    place.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1)
}

/// The way back.
pub fn place(index: i32) -> Option<usize> {
    usize::try_from(index).ok()
}
