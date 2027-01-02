// SPDX-License-Identifier: GPL-3.0-or-later
// Native input follows soyjxck/gpui, crates/gpui/examples/input.rs (Apache-2.0).

use super::*;
use gpui::{
    Bounds, ClipboardItem, ClipboardKind, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Keystroke, Pixels, Point,
    ShapedLine, Subscription, TextAlign, TextRun, UTF16Selection, UnderlineStyle, canvas, fill, point, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

mod menu;
mod native;

#[derive(Clone)]
enum Binding {
    Text(Rc<dyn Fn(String)>),
    Numeric { numbers: Numbers, number: Number, send: Rc<dyn Fn(i32)>, inline: bool },
}

impl Binding {
    fn numeric(&self) -> Option<&Number> {
        if let Self::Numeric { number, .. } = self { Some(number) } else { None }
    }

    fn apply(&self, text: Option<String>, by: i32) -> Option<String> {
        let Self::Numeric { numbers, number, send, .. } = self else { return None };
        let parsed = text.map_or(number.value, |text| numbers.invoke_read(text, number.clone()));
        let value = parsed.saturating_add(number.step.max(1).saturating_mul(by)).clamp(number.least, number.most.max(number.least));
        if value != number.value {
            send(value);
        }
        Some(if number.is_clock { numbers.invoke_clock(value) } else { value.to_string() })
    }
}

struct Editor {
    main: crate::WeakWindow,
    focus: FocusHandle,
    _blur: Subscription,
    binding: Binding,
    enabled: bool,
    model: String,
    text: String,
    committed: bool,
    // Selection endpoints are byte offsets on UTF-8 character boundaries.
    // Only the platform input interface uses UTF-16.
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    menu: Option<menu::Menu>,
    selecting: bool,
    layout: Option<ShapedLine>,
    origin: Point<Pixels>,
    scroll: Pixels,
}

impl Editor {
    fn new(
        main: crate::WeakWindow,
        binding: Binding,
        model: String,
        focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let blur = cx.on_blur(&focus, window, |editor, window, cx| {
            editor.selecting = false;
            editor.menu = None;
            if editor.pending() {
                editor.step(0, window, cx);
            }
            cx.notify();
        });
        Self {
            main,
            focus,
            _blur: blur,
            binding,
            enabled: true,
            anchor: 0,
            caret: model.len(),
            text: model.clone(),
            model,
            committed: false,
            marked: None,
            menu: None,
            selecting: false,
            layout: None,
            scroll: px(0.),
            origin: Point::default(),
        }
    }

    fn sync(&mut self, binding: Binding, value: String, enabled: bool) {
        self.binding = binding;
        self.enabled = enabled;
        if !enabled {
            self.menu = None;
        }
        // After Enter or blur, accept the page's answer even if it rejected the
        // edit. While stepping, allow crossing e.g. the other end of a time range.
        let committed = std::mem::take(&mut self.committed);
        if committed || self.model != value || !enabled {
            if self.text != value {
                self.caret = value.len();
                self.anchor = if committed { 0 } else { self.caret };
                self.marked = None;
                self.layout = None;
                self.text.clone_from(&value);
            }
            self.model = value;
        }
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn move_to(&mut self, pos: usize, extend: bool, window: &Window, cx: &mut Context<Self>) {
        self.caret = pos;
        if !extend {
            self.anchor = pos;
        }
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn all(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.anchor = 0;
        self.move_to(self.text.len(), true, window, cx);
    }

    fn pending(&self) -> bool {
        self.enabled && !self.committed && self.binding.numeric().is_some() && self.text != self.model
    }

    // The native close handler has no GPUI context. Keep just the text and
    // binding, never a reference to the editor or its focus handle.
    fn remember(&self, window: &Window) {
        if !self.focus.is_focused(window) || self.binding.numeric().is_none() {
            return;
        }
        if let Some(main) = self.main.upgrade() {
            let commit = self.pending().then(|| {
                let binding = self.binding.clone();
                let text = self.text.clone();
                Box::new(move || {
                    let _ = binding.apply(Some(text), 0);
                }) as Box<dyn FnOnce()>
            });
            main.set_pending_number(commit);
        }
    }

    fn step(&mut self, by: i32, window: &Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let text = (self.text != self.model).then(|| self.text.clone());
        let Some(value) = self.binding.apply(text, by) else { return };
        self.text = value;
        self.committed = by == 0;
        self.remember(window);
        self.marked = None;
        self.all(window, cx);
        window.notify_text_input_changed(&self.focus);
    }

    fn adjacent(&self, forward: bool, word: bool) -> usize {
        if word {
            let mut words = self.text.unicode_word_indices();
            if forward {
                words.find_map(|(i, _)| (i > self.caret).then_some(i)).unwrap_or(self.text.len())
            } else {
                words.rev().find_map(|(i, _)| (i < self.caret).then_some(i)).unwrap_or(0)
            }
        } else if forward {
            self.text.grapheme_indices(true).find_map(|(i, _)| (i > self.caret).then_some(i)).unwrap_or(self.text.len())
        } else {
            self.text.grapheme_indices(true).rev().find_map(|(i, _)| (i < self.caret).then_some(i)).unwrap_or(0)
        }
    }

    fn key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled || self.marked.is_some() || stroke.modifiers.alt {
            return;
        }
        let ctrl = stroke.modifiers.control || stroke.modifiers.platform;
        let shift = stroke.modifiers.shift;
        let numeric = self.binding.numeric().is_some();
        if self.menu_key(&stroke.key, window, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let selection = self.selection();
        match stroke.key.as_str() {
            "a" if ctrl => self.action(menu::Action::All, window, cx),
            "x" if ctrl => self.action(menu::Action::Cut, window, cx),
            "c" | "insert" if ctrl => self.action(menu::Action::Copy, window, cx),
            "v" if ctrl => self.action(menu::Action::Paste, window, cx),
            "insert" if shift => self.action(menu::Action::Paste, window, cx),
            "delete" if shift && !selection.is_empty() => self.action(menu::Action::Cut, window, cx),
            "menu" | "f10" if stroke.key == "menu" || shift => {
                let x = self.layout.as_ref().map(|line| line.x_for_index(self.caret)).unwrap_or_default();
                self.open_menu(point(self.origin.x + x, self.origin.y + px(22.)), cx);
            }
            "home" => self.move_to(0, shift, window, cx),
            "end" => self.move_to(self.text.len(), shift, window, cx),
            "left" | "right" => {
                let forward = stroke.key == "right";
                let pos = if shift || selection.is_empty() {
                    self.adjacent(forward, ctrl)
                } else if forward {
                    selection.end
                } else {
                    selection.start
                };
                self.move_to(pos, shift, window, cx);
            }
            "backspace" | "delete" => {
                if selection.is_empty() {
                    self.anchor = self.adjacent(stroke.key == "delete", ctrl);
                }
                self.replace_text_in_range(None, "", window, cx);
            }
            "up" | "down" if numeric => {
                let steps = if shift { 5 } else { 1 };
                self.step(if stroke.key == "up" { steps } else { -steps }, window, cx);
            }
            "enter" if numeric => self.step(0, window, cx),
            "escape" | "z" if (stroke.key == "escape" || (ctrl && !shift)) && self.pending() => {
                self.text.clone_from(&self.model);
                self.remember(window);
                self.all(window, cx);
                window.notify_text_input_changed(&self.focus);
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn hit(&self, pos: Point<Pixels>) -> usize {
        self.layout
            .as_ref()
            .filter(|line| line.text.as_ref() == self.text)
            .map(|line| line.closest_index_for_x(pos.x - self.origin.x))
            .unwrap_or(self.caret)
    }
}

fn field(name: String, value: String, binding: Binding, enabled: bool, page: &mut Page, window: &mut Window, cx: &mut App) -> AnyElement {
    let c = page.colors;
    let number = binding.numeric().cloned();
    let inline = matches!(&binding, Binding::Numeric { inline: true, .. });
    let id = page.id(if number.is_some() { "number" } else { "input" }, &name);
    let state = window.use_keyed_state(id.clone(), cx, |window, cx| {
        let focus = page.previous.handles.remove(&id).unwrap_or_else(|| cx.focus_handle().tab_stop(true));
        Editor::new(page.main.as_weak(), binding.clone(), value.clone(), focus, window, cx)
    });
    state.update(cx, |editor, _| editor.sync(binding, value, enabled));
    if !enabled && state.read(cx).focus.is_focused(window) {
        window.blur(cx);
    }
    let editor = state.read(cx);
    editor.remember(window);
    if enabled && number.is_none() && page.first_input.is_none() {
        page.first_input = Some(editor.focus.clone());
    }
    let mut input = page
        .control(id, enabled, Some(&editor.focus), cx)
        .role(Role::TextInput)
        .aria_label(name.clone())
        .aria_value(editor.text.clone())
        .aria_disabled(!enabled)
        .flex()
        .items_center()
        .min_w_0()
        .flex_1()
        .h(px(32.))
        .overflow_hidden()
        .pl(px(if number.is_some() { 12. } else { 15. }))
        .when(number.is_none(), |el| el.pr(px(15.)))
        .when(number.is_some(), |el| el.font_weight(FontWeight::SEMIBOLD))
        .text_color(if enabled { c.ink } else { c.disabled });
    if let Some(spec) = &number {
        input = input
            .role(Role::SpinButton)
            .when(!spec.unit.is_empty(), |el| el.aria_value(format!("{} {}", editor.text, spec.unit)))
            .aria_numeric_value(spec.value.into())
            .aria_min_numeric_value(spec.least.into())
            .aria_max_numeric_value(spec.most.into())
            .aria_numeric_value_step(spec.step.max(1).into());
        if enabled {
            let increment = state.clone();
            let decrement = state.clone();
            let wheel = state.clone();
            input = input
                .on_a11y_action(AccessibleAction::Increment, move |_, window, cx| {
                    increment.update(cx, |editor, cx| editor.step(1, window, cx));
                })
                .on_a11y_action(AccessibleAction::Decrement, move |_, window, cx| {
                    decrement.update(cx, |editor, cx| editor.step(-1, window, cx));
                })
                .on_scroll(move |event, window, cx| {
                    if !wheel.read(cx).focus.is_focused(window) {
                        return;
                    }
                    let delta = event.delta.pixel_delta(px(20.), window.viewport_size()).y;
                    if delta != px(0.) {
                        wheel.update(cx, |editor, cx| editor.step(if delta > px(0.) { 1 } else { -1 }, window, cx));
                        cx.stop_propagation();
                    }
                });
        }
    }
    if enabled {
        let keys = state.clone();
        let entering = !editor.focus.is_focused(window);
        let context_menu = state.clone();
        let press = state.clone();
        let drag = state.clone();
        let release = state.clone();
        let outside = state.clone();
        input = input
            .cursor_text()
            .on_key_down(move |event, window, cx| keys.update(cx, |editor, cx| editor.key(&event.keystroke, window, cx)))
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                window.focus(&context_menu.read(cx).focus.clone(), cx);
                context_menu.update(cx, |editor, cx| editor.open_menu(event.position, cx));
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let focus = press.read(cx).focus.clone();
                window.focus(&focus, cx);
                press.update(cx, |editor, cx| {
                    editor.selecting = true;
                    if event.click_count >= 2 || (entering && editor.binding.numeric().is_some()) {
                        editor.all(window, cx);
                    } else {
                        editor.move_to(editor.hit(event.position), event.modifiers.shift, window, cx);
                    }
                });
            })
            .on_mouse_move(move |event, window, cx| {
                if event.dragging() && drag.read(cx).selecting {
                    drag.update(cx, |editor, cx| editor.move_to(editor.hit(event.position), true, window, cx));
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| release.update(cx, |editor, _| editor.selecting = false))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| outside.update(cx, |editor, _| editor.selecting = false));
    }
    let paint = state.clone();
    input = input.child(
        div()
            .flex_1()
            .min_w_0()
            .h(px(22.))
            .overflow_hidden()
            .child(canvas(|_, _, _| (), move |bounds, _, window, cx| native::paint(&paint, bounds, c, window, cx)).size_full()),
    );
    let focused = enabled && editor.focus.is_focused(window);
    let mut line = div()
        .flex()
        .items_center()
        .h(px(34.))
        .max_w(relative(1.))
        .rounded(px(17.))
        .bg(if enabled { c.field } else { c.off })
        .border_1()
        .border_color(if focused {
            c.focus
        } else if enabled {
            c.edge
        } else {
            c.off
        })
        .when(enabled && !focused, |el| el.hover(move |s| s.border_color(c.faint)));
    let width = if let Some(spec) = number {
        // Capture before a graph press changes the point these fields edit.
        // Blur arrives after the next frame. The stepper is part of the field.
        if enabled {
            let outside = state.clone();
            line = line.on_mouse_down_out(move |_, window, cx| {
                let editor = outside.read(cx);
                if editor.menu.is_none() && editor.pending() {
                    outside.update(cx, |editor, cx| editor.step(0, window, cx));
                }
            });
        }
        let mut adjust = |by: i32, title: &str, mark: &'static str| {
            let key = format!("{title} {name}");
            let state = state.clone();
            let id = page.id("step", &key);
            page.control(id, enabled, None, cx)
                .role(Role::Button)
                .aria_label(key)
                .aria_disabled(!enabled)
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .w(px(19.))
                .h(px(14.))
                .rounded(px(6.))
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(c.hover))
                        .focus_visible(move |s| s.border_1().border_color(c.focus))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(move |_, window, cx| state.update(cx, |editor, cx| editor.step(by, window, cx)))
                })
                .child(symbol_for(mark, if enabled { c.soft } else { c.disabled }, 13.))
        };
        // Reserve the stepper, padding and caret as well as the digits and
        // unit. In particular, the inline RPM field needs all four digits.
        let size = if spec.is_clock {
            116.
        } else {
            let digits = spec.least.to_string().len().max(spec.most.to_string().len());
            (50. + digits as f32 * 11. + spec.unit.chars().count() as f32 * 10.).clamp(94., 188.)
        };
        if !spec.unit.is_empty() {
            input = input.child(
                caption(spec.unit, if enabled { c.soft } else { c.disabled }).text_size(px(14.)).font_weight(FontWeight::NORMAL).ml(px(3.)),
            );
        }
        line = line
            .w(px(size))
            .pr(px(7.))
            .gap(px(3.))
            .child(input)
            .child(div().flex().flex_col().flex_none().child(adjust(1, "Increase", "up")).child(adjust(-1, "Decrease", "down")));
        if inline { size } else { 188. }
    } else {
        line = line.w_full().child(input);
        270.
    };
    if let Some(popup) = menu::popup(&state, c, cx) {
        line = line.child(popup);
    }
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .when_else(page.main.global::<crate::QuestionData>().get_open() && !inline, |el| el.w_full(), |el| el.w(px(width)))
        .max_w(relative(1.))
        .gap(px(5.))
        .when(!inline && !name.is_empty(), |el| el.child(caption(name, c.soft)))
        .child(line)
        .into_any_element()
}

pub(in crate::view) fn input(
    name: impl Into<String>,
    value: impl Into<String>,
    enabled: bool,
    callback: impl Fn(String) + 'static,
) -> Node {
    let (name, value) = (name.into(), value.into());
    Node(Box::new(move |page, window, cx| field(name, value, Binding::Text(Rc::new(callback)), enabled, page, window, cx)))
}

pub(in crate::view) fn number(name: impl Into<String>, number: Number, enabled: bool, callback: impl Fn(i32) + 'static) -> Node {
    numeric(name, number, false, enabled, callback)
}

pub(in crate::view) fn inline_number(name: impl Into<String>, number: Number, enabled: bool, callback: impl Fn(i32) + 'static) -> Node {
    numeric(name, number, true, enabled, callback)
}

fn numeric(name: impl Into<String>, number: Number, inline: bool, enabled: bool, callback: impl Fn(i32) + 'static) -> Node {
    let name = name.into();
    Node(Box::new(move |page, window, cx| {
        let numbers = page.main.global::<Numbers>();
        let value = if number.is_clock { numbers.invoke_clock(number.value) } else { number.value.to_string() };
        field(name, value, Binding::Numeric { numbers, number, send: Rc::new(callback), inline }, enabled, page, window, cx)
    }))
}
