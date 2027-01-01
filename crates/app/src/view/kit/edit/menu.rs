// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use gpui::{Anchor, anchored, deferred};

#[derive(Clone, Copy)]
pub(super) struct Menu {
    position: Point<Pixels>,
    active: usize,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Cut,
    Copy,
    Paste,
    All,
}

const ITEMS: [(Action, &str, &str); 4] = [
    (Action::Cut, "Cut", "Ctrl+X"),
    (Action::Copy, "Copy", "Ctrl+C"),
    (Action::Paste, "Paste", "Ctrl+V"),
    (Action::All, "Select all", "Ctrl+A"),
];

impl Action {
    fn enabled(self, editor: &Editor) -> bool {
        match self {
            Self::Cut | Self::Copy => !editor.selection().is_empty(),
            Self::All => !editor.text.is_empty(),
            Self::Paste => true,
        }
    }
}

impl Editor {
    pub(super) fn open_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let active = ITEMS.iter().position(|(item, _, _)| item.enabled(self)).unwrap_or(0);
        self.menu = Some(Menu { position, active });
        cx.notify();
    }

    pub(super) fn action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if !self.enabled {
            return;
        }
        match action {
            Action::Cut | Action::Copy => {
                let selection = self.selection();
                if !selection.is_empty()
                    && let Some(text) = self.text.get(selection)
                {
                    cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_string(text.to_owned()));
                    if matches!(action, Action::Cut) {
                        self.replace_text_in_range(None, "", window, cx);
                    }
                }
            }
            Action::Paste => {
                if let Some(item) = cx.read_clipboard(ClipboardKind::Standard) {
                    self.paste(item, window, cx);
                }
            }
            Action::All => self.all(window, cx),
        }
        cx.notify();
    }

    pub(super) fn menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut menu) = self.menu else {
            return false;
        };
        match key {
            "enter" | "space" => {
                if let Some((action, _, _)) = ITEMS.get(menu.active) {
                    self.action(*action, window, cx);
                }
            }
            "up" | "down" => {
                let by = if key == "up" { ITEMS.len() - 1 } else { 1 };
                for _ in 0..ITEMS.len() {
                    menu.active = (menu.active + by) % ITEMS.len();
                    if ITEMS.get(menu.active).is_some_and(|(item, _, _)| item.enabled(self)) {
                        break;
                    }
                }
                self.menu = Some(menu);
            }
            _ => self.menu = None,
        }
        cx.notify();
        matches!(key, "up" | "down" | "enter" | "space" | "escape")
    }
}

pub(super) fn popup(state: &Entity<Editor>, c: Colors, cx: &App) -> Option<AnyElement> {
    let editor = state.read(cx);
    let menu = editor.menu?;
    let rows = ITEMS.into_iter().enumerate().map(|(index, (command, title, shortcut))| {
        let enabled = command.enabled(editor);
        let state = state.clone();
        div()
            .id(("edit-command", index))
            .role(Role::MenuItem)
            .aria_label(title)
            .aria_keyshortcuts(shortcut)
            .aria_disabled(!enabled)
            .flex()
            .items_center()
            .justify_between()
            .rounded(px(8.))
            .px(px(10.))
            .py(px(7.))
            .text_color(if enabled { c.text } else { c.disabled })
            .when(menu.active == index, |el| el.aria_active_descendant().bg(c.button))
            .child(title)
            .child(caption(shortcut.to_owned(), if enabled { c.soft } else { c.disabled }))
            .when(enabled, |el| {
                el.cursor_pointer().hover(move |s| s.bg(c.hover)).on_click(move |_, window, cx| {
                    state.update(cx, |editor, cx| editor.action(command, window, cx));
                    cx.stop_propagation();
                })
            })
    });
    let dismiss = state.clone();
    let list = div()
        .id("edit-menu")
        .role(Role::Menu)
        .aria_label("Edit")
        .w(px(188.))
        .flex()
        .flex_col()
        .p(px(5.))
        .rounded(px(12.))
        .shadow_lg()
        .bg(c.panel)
        .border_1()
        .border_color(c.edge)
        .occlude()
        .children(rows)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_mouse_down_out(move |_, _, cx| {
            dismiss.update(cx, |editor, cx| {
                editor.menu = None;
                cx.notify();
            })
        });
    Some(
        deferred(anchored().anchor(Anchor::TopLeft).position(menu.position).snap_to_window_with_margin(px(8.)).child(list))
            .priority(4)
            .into_any_element(),
    )
}
