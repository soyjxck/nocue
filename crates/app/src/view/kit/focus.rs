// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use gpui::{FocusHandle, ScrollHandle, WeakFocusHandle};

#[derive(Default)]
pub(super) struct Order {
    pub(super) handles: HashMap<ElementId, FocusHandle>,
    // A snapshot must not keep a removed or disabled control focused.
    focused: Option<WeakFocusHandle>,
}

impl Page {
    pub(super) fn control(&mut self, id: ElementId, enabled: bool, editor: Option<&FocusHandle>, cx: &App) -> Stateful<Div> {
        if !enabled {
            return div().id(id);
        }
        let handle = editor.cloned().or_else(|| self.previous.handles.remove(&id)).unwrap_or_else(|| cx.focus_handle().tab_stop(true));
        let mut el = div().id(id.clone()).track_focus(&handle);
        if let Some(scroll) = &self.reveal
            && self.next.focused.as_ref().is_some_and(|focused| *focused == handle)
        {
            // Only reveal a newly focused control. A later wheel scroll must
            // not snap back to the control that still owns keyboard focus.
            let scroll = scroll.clone();
            let active = handle.clone();
            el = el.child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        window.defer(cx, move |window, _| {
                            if !active.is_focused(window) {
                                return;
                            }
                            let viewport = scroll.bounds();
                            let dy = if bounds.top() < viewport.top() + px(10.) {
                                viewport.top() + px(10.) - bounds.top()
                            } else if bounds.bottom() > viewport.bottom() - px(10.) {
                                viewport.bottom() - px(10.) - bounds.bottom()
                            } else {
                                return;
                            };
                            let mut offset = scroll.offset();
                            offset.y = (offset.y + dy).max(-scroll.max_offset().y).min(px(0.));
                            if offset != scroll.offset() {
                                scroll.set_offset(offset);
                                window.refresh();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        self.next.handles.insert(id, handle);
        el
    }
}

fn order(window: &mut Window, cx: &mut App) -> gpui::Entity<Order> {
    window.use_keyed_state("kit-focus", cx, |_, _| Order::default())
}

/// Keep the hidden page's tab stops alive for focus restoration. They are
/// intentionally absent from both the rendered tree and the dialog tab order.
pub(in crate::view) fn preserve_focus(window: &mut Window, cx: &mut App) {
    let _ = order(window, cx);
}

pub(in crate::view) fn render(node: Node, main: &MainWindow, window: &mut Window, cx: &mut App) -> AnyElement {
    render_dialog(node, main, window, cx, None).0
}

pub(in crate::view) fn render_scrollable(
    node: Node,
    main: &MainWindow,
    window: &mut Window,
    cx: &mut App,
    scroll: &ScrollHandle,
) -> AnyElement {
    render_dialog(node, main, window, cx, Some(scroll)).0
}

/// The shell gives the entry focus once on opening, never on later redraws.
pub(in crate::view) fn render_dialog(
    node: Node,
    main: &MainWindow,
    window: &mut Window,
    cx: &mut App,
    scroll: Option<&ScrollHandle>,
) -> (AnyElement, Option<FocusHandle>) {
    let order = order(window, cx);
    let previous = order.update(cx, |order, _| std::mem::take(order));
    let focused = window.focused(cx).map(|handle| handle.downgrade());
    let reveal = scroll.filter(|_| window.last_input_was_keyboard() && previous.focused != focused).cloned();
    let mut page = Page {
        main: main.clone(),
        colors: Colors::new(&main.global::<System>()),
        occurrences: HashMap::new(),
        first_input: None,
        previous,
        next: Order { handles: HashMap::new(), focused },
        reveal,
    };
    let body = (node.0)(&mut page, window, cx);
    order.update(cx, |order, _| *order = page.next);
    (body, page.first_input)
}
