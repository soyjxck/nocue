// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use gpui::{Anchor, Bounds, Entity, MouseMoveEvent, Pixels, ScrollHandle, anchored, canvas, deferred, point};
use std::cell::Cell;

#[derive(Default)]
struct Menu {
    cursor: Option<usize>,
    scroll: ScrollHandle,
    button: Rc<Cell<Bounds<Pixels>>>,
}

fn highlight(menu: &Entity<Menu>, index: Option<usize>, cx: &mut App) {
    menu.update(cx, |menu, cx| {
        menu.cursor = index;
        if let Some(index) = index {
            menu.scroll.scroll_to_item(index);
        }
        cx.notify();
    });
}

type Select = Rc<dyn Fn(String)>;

fn popup(menu: Entity<Menu>, options: Choices, name: String, choose: Select, c: Colors, window: &Window, cx: &App) -> AnyElement {
    let state = menu.read(cx);
    let cursor = state.cursor;
    let target = state.button.clone();
    let outside = menu.clone();
    let rows = options.items.iter().enumerate().map(|(index, item)| {
        let selected = options.current == index as i32;
        let hovered = cursor == Some(index);
        let select = choose.clone();
        let close = menu.clone();
        div()
            .id(("option", index))
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .aria_label(item.name.clone())
            .aria_description(item.detail.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .rounded(px(10.))
            .px(px(10.))
            .py(px(8.))
            .text_color(c.text)
            .when(hovered, |el| el.aria_active_descendant().bg(c.button))
            .hover(move |style| style.bg(c.hover))
            .child(div().w(px(12.)).text_color(c.accent).child(if selected { "✓" } else { "" }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(item.name)
                    .when(!item.detail.is_empty(), |el| el.child(caption(item.detail, c.soft))),
            )
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                highlight(&close, None, cx);
                select(item.id.clone());
            })
    });
    let width = target.get().size.width.max(px(285.)).min(window.viewport_size().width - px(24.));
    let list = div()
        .id("options")
        .role(Role::ListBox)
        .aria_label(name)
        .flex()
        .flex_col()
        .w(width)
        .max_h(px(300.).min(window.viewport_size().height * 0.6))
        .p(px(5.))
        .bg(c.panel)
        .border_1()
        .border_color(c.edge)
        .rounded(px(14.))
        .shadow_lg()
        .occlude()
        .overflow_y_scroll()
        .track_scroll(&state.scroll)
        .children(rows)
        .on_mouse_down_out({
            let button = target.clone();
            move |event, _, cx| {
                if !button.get().contains(&event.position) {
                    highlight(&outside, None, cx);
                }
            }
        });
    deferred(anchored().anchor(Anchor::TopLeft).attach(target.get(), Anchor::BottomLeft).offset(point(px(0.), px(4.))).child(list))
        .priority(3)
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceStyle {
    Labelled,
    Inline,
    Selected,
    Add,
}

pub(in crate::view) fn choices(name: impl Into<String>, options: Choices, enabled: bool, callback: impl Fn(String) + 'static) -> Node {
    chooser(name, options, ChoiceStyle::Labelled, 240., enabled, callback)
}

pub(in crate::view) fn inline_choices(
    name: impl Into<String>,
    options: Choices,
    width: f32,
    enabled: bool,
    callback: impl Fn(String) + 'static,
) -> Node {
    chooser(name, options, ChoiceStyle::Inline, width, enabled, callback)
}

pub(in crate::view) fn selected_choices(
    name: impl Into<String>,
    options: Choices,
    width: f32,
    enabled: bool,
    callback: impl Fn(String) + 'static,
) -> Node {
    chooser(name, options, ChoiceStyle::Selected, width, enabled, callback)
}

pub(in crate::view) fn add_choices(
    name: impl Into<String>,
    options: Choices,
    width: f32,
    enabled: bool,
    callback: impl Fn(String) + 'static,
) -> Node {
    chooser(name, options, ChoiceStyle::Add, width, enabled, callback)
}

fn chooser(
    name: impl Into<String>,
    options: Choices,
    style: ChoiceStyle,
    width: f32,
    enabled: bool,
    callback: impl Fn(String) + 'static,
) -> Node {
    let name = name.into();
    let choose: Select = Rc::new(callback);
    Node(Box::new(move |page, window, cx| {
        let c = page.colors;
        let count = options.items.row_count();
        let enabled = enabled && count > 0;
        let id = page.id("choices", &name);
        let menu = window.use_keyed_state(id.clone(), cx, |_, _| Menu::default());
        let button = menu.read(cx).button.clone();
        let current = usize::try_from(options.current).ok().filter(|&i| i < count);
        let cursor = menu.read(cx).cursor.filter(|&i| i < count && enabled);
        if cursor != menu.read(cx).cursor {
            menu.update(cx, |menu, _| menu.cursor = None);
        }
        let (shown, detail) = cursor
            .or(current)
            .and_then(|i| options.items.row_data(i))
            .map(|item| (item.name, item.detail))
            .unwrap_or_else(|| (if count == 0 { "None".into() } else { "Choose…".into() }, String::new()));
        let selected = style == ChoiceStyle::Selected;
        let add = style == ChoiceStyle::Add;
        let value = if detail.is_empty() { shown.clone() } else { format!("{shown}, {detail}") };
        let trigger = surface(page.control(id, enabled, None, cx), name.clone(), c, enabled, selected)
            .role(Role::ComboBox)
            .aria_expanded(cursor.is_some())
            .aria_value(value)
            .w_full()
            .when(selected, |el| el.px(px(8.)).child(div().min_w_0().truncate().child(shown.clone())))
            .when(add, |el| {
                el.p(px(0.))
                    .justify_start()
                    .gap(px(10.))
                    .bg(gpui::rgba(0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .size(px(34.))
                            .rounded_full()
                            .bg(c.panel)
                            .child(symbol_for("plus", if enabled { c.text } else { c.disabled }, 16.)),
                    )
                    .when(width >= 120., |el| {
                        el.child(caption(name.clone(), if enabled { c.soft } else { c.disabled }).font_weight(FontWeight::NORMAL).flex_1())
                    })
            })
            .when(!selected && !add, |el| {
                el.pl(px(16.))
                    .pr(px(12.))
                    .gap(px(9.))
                    .child(div().flex_1().min_w_0().truncate().child(shown))
                    .when(!detail.is_empty() && width >= 176., |el| {
                        el.child(
                            div()
                                .max_w(relative(0.47))
                                .truncate()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(if enabled { c.soft } else { c.disabled })
                                .child(detail),
                        )
                    })
                    .child(symbol_for(if cursor.is_some() { "up" } else { "down" }, if enabled { c.soft } else { c.disabled }, 14.))
            })
            .when(enabled, |el| {
                let click = menu.clone();
                let list = options.items.clone();
                let pick = choose.clone();
                let keys = menu.clone();
                let keys_list = options.items.clone();
                let keys_pick = choose.clone();
                el.on_click(move |event, _, cx| {
                    if let Some(i) = cursor {
                        highlight(&click, None, cx);
                        if matches!(event, gpui::ClickEvent::Keyboard(_))
                            && let Some(item) = list.row_data(i)
                        {
                            pick(item.id);
                        }
                    } else {
                        highlight(&click, Some(current.unwrap_or(0)), cx);
                    }
                })
                .on_key_down(move |event, _, cx| {
                    let pos = cursor.or(current).unwrap_or(0);
                    let target = match event.keystroke.key.as_str() {
                        "up" => pos.saturating_sub(1),
                        "down" => {
                            if current.is_none() && cursor.is_none() {
                                0
                            } else {
                                (pos + 1).min(count - 1)
                            }
                        }
                        "home" => 0,
                        "end" => count - 1,
                        "escape" | "tab" if cursor.is_some() => {
                            highlight(&keys, None, cx);
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                            }
                            return;
                        }
                        _ => return,
                    };
                    cx.stop_propagation();
                    // Browsing an action list must not add anything until confirmed.
                    if cursor.is_some() || add {
                        highlight(&keys, Some(target), cx);
                    } else if let Some(item) = keys_list.row_data(target) {
                        keys_pick(item.id);
                    }
                })
            });
        let id = page.id("menu", &name);
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .w(px(width))
            .max_w(relative(1.))
            .flex_shrink_0()
            .when(style == ChoiceStyle::Labelled && !name.is_empty(), |el| el.child(caption(name.clone(), c.soft)))
            .child(
                div()
                    .on_children_prepainted(move |children, _, _| {
                        if let Some(bounds) = children.first() {
                            button.set(*bounds);
                        }
                    })
                    .id(id)
                    .child(trigger)
                    .when(cursor.is_some(), |el| el.child(popup(menu, options, name, choose, c, window, cx))),
            )
            .into_any_element()
    }))
}

#[derive(Default, Clone)]
struct Drag {
    last: Rc<Cell<Option<i32>>>,
    track: Rc<Cell<Bounds<Pixels>>>,
}

fn at_pointer(bounds: Bounds<Pixels>, x: Pixels, low: i32, high: i32) -> i32 {
    let fraction = ((x - bounds.left()) / bounds.size.width.max(px(1.))).clamp(0., 1.);
    (f64::from(low) + f64::from(fraction) * (f64::from(high) - f64::from(low))).round() as i32
}

pub(in crate::view) fn slider(
    name: impl Into<String>,
    value: i32,
    min: i32,
    max: i32,
    enabled: bool,
    callback: impl Fn(i32) + 'static,
) -> Node {
    range(name.into(), value, min..=max, None, enabled, callback)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::view) fn inline_slider(
    name: impl Into<String>,
    value: i32,
    min: i32,
    max: i32,
    rail_width: f32,
    show_percent: bool,
    enabled: bool,
    callback: impl Fn(i32) + 'static,
) -> Node {
    range(name.into(), value, min..=max, Some((rail_width, show_percent)), enabled, callback)
}

fn range(
    name: String,
    value: i32,
    bounds: std::ops::RangeInclusive<i32>,
    inline: Option<(f32, bool)>,
    enabled: bool,
    callback: impl Fn(i32) + 'static,
) -> Node {
    let (min, max) = bounds.into_inner();
    let max = max.max(min);
    let enabled = enabled && max > min;
    let value = value.clamp(min, max);
    let fraction = ((value as f64 - min as f64) / (max as f64 - min as f64).max(1.)) as f32;
    let callback = Rc::new(callback);
    let step = callback.clone();
    let change = Rc::new(move |next: i32| {
        let next = next.clamp(min, max);
        if next != value {
            step(next);
        }
    });
    Node(Box::new(move |page, window, cx| {
        let c = page.colors;
        let id = page.id("slider", &name);
        let drag = window.use_keyed_state(id.clone(), cx, |_, _| Drag::default()).read(cx).clone();
        let press = drag.clone();
        if !enabled {
            drag.last.set(None);
        }
        let release = drag.last.clone();
        let outside = drag.last.clone();
        let on_down = change.clone();
        let up = change.clone();
        let down = change.clone();
        let tone = if enabled { c.accent } else { c.disabled };
        let rail = div()
            .relative()
            .w_full()
            .h(px(6.))
            .rounded_full()
            .bg(if c.contrast {
                c.rule
            } else if enabled {
                c.hover
            } else {
                c.off
            })
            .child(div().w(relative(fraction)).h_full().rounded_full().bg(tone))
            .child(
                div()
                    .absolute()
                    .top(px(-7.))
                    .left(relative(fraction))
                    .ml(px(-20. * fraction))
                    .size(px(20.))
                    .rounded_full()
                    .bg(c.panel)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(14.)).rounded_full().bg(tone)),
            )
            .when(enabled, |el| {
                el.child(
                    canvas(
                        move |bounds, _, _| drag.track.set(bounds),
                        move |bounds, _, window, _| {
                            // Keep tracking outside the rail until release. No global listener survives the frame.
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, _| {
                                if phase.capture() && drag.last.get().is_some() {
                                    if event.dragging() {
                                        // Several moves can arrive before the next frame is drawn.
                                        let next = at_pointer(bounds, event.position.x, min, max);
                                        if drag.last.replace(Some(next)) != Some(next) {
                                            callback(next);
                                        }
                                    } else {
                                        drag.last.set(None);
                                    }
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0()
                    .left(px(10.))
                    .right(px(10.)),
                )
            });
        let control = page
            .control(id, enabled, None, cx)
            .role(Role::Slider)
            .aria_label(name.clone())
            .aria_disabled(!enabled)
            .aria_numeric_value(value.into())
            .aria_min_numeric_value(min.into())
            .aria_max_numeric_value(max.into())
            .aria_numeric_value_step(1.)
            .flex()
            .items_center()
            .w(px(inline.map_or(230., |v| v.0)))
            .h(px(34.))
            .px(px(if inline.is_some() { 0. } else { 10. }))
            .rounded(px(17.))
            .child(rail)
            .when(enabled, |el| {
                el.focus_visible(move |style| style.border_1().border_color(c.focus))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |event, _, _| {
                        let next = at_pointer(press.track.get(), event.position.x, min, max);
                        press.last.set(Some(next));
                        on_down(next);
                    })
                    .on_mouse_up(MouseButton::Left, move |_, _, _| release.set(None))
                    .on_mouse_up_out(MouseButton::Left, move |_, _, _| outside.set(None))
                    .on_a11y_action(AccessibleAction::Increment, move |_, _, _| up(value.saturating_add(1)))
                    .on_a11y_action(AccessibleAction::Decrement, move |_, _, _| down(value.saturating_sub(1)))
                    .on_key_down(move |event, _, cx| {
                        let next = match event.keystroke.key.as_str() {
                            "right" | "up" => value.saturating_add(1),
                            "left" | "down" => value.saturating_sub(1),
                            "pageup" => value.saturating_add(10),
                            "pagedown" => value.saturating_sub(10),
                            "home" => min,
                            "end" => max,
                            _ => return,
                        };
                        change(next);
                        cx.stop_propagation();
                    })
            });
        if let Some((_, show_percent)) = inline {
            return div()
                .flex()
                .items_center()
                .gap(px(8.))
                .flex_none()
                .child(control)
                .when(show_percent, |el| {
                    el.child(div().text_size(px(14.)).text_color(if enabled { c.text } else { c.disabled }).child(format!("{value}%")))
                })
                .into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .w(px(230.))
            .max_w(relative(1.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(8.))
                    .child(caption(name, c.soft))
                    .child(caption(value.to_string(), c.text).font_weight(FontWeight::SEMIBOLD)),
            )
            .child(control)
            .into_any_element()
    }))
}
