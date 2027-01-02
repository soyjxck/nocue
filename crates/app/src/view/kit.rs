// SPDX-License-Identifier: GPL-3.0-or-later

//! GPUI controls shared by the device pages and dialogs. Builders keep the page
//! code independent of a particular frame. Persistent editing state belongs to
//! the window and disappears when its control leaves the page.

use std::{collections::HashMap, rc::Rc};

use super::{glass::Glass, symbol_for};
use crate::{Choices, Color, Image, MainWindow, Mood, Number, Numbers, System};
use gpui::{
    AccessibleAction, AnyElement, App, Div, ElementId, FontWeight, MouseButton, Rgba, Role, Stateful, Toggled, Window, div, img,
    prelude::*, px, relative, rgb,
};

mod edit;
mod focus;
mod select;
pub(super) use edit::{inline_number, input, number};
pub(super) use focus::{preserve_focus, render, render_dialog, render_scrollable};
pub(super) use select::{add_choices, choices, inline_choices, inline_slider, selected_choices, slider};

type Draw = Box<dyn FnOnce(&mut Page, &mut Window, &mut App) -> AnyElement>;
pub(super) struct Node(Draw);

struct Page {
    main: MainWindow,
    colors: Colors,
    occurrences: HashMap<String, usize>,
    first_input: Option<gpui::FocusHandle>,
    previous: focus::Order,
    next: focus::Order,
    reveal: Option<gpui::ScrollHandle>,
}

impl Page {
    // Inserting a status message or an optional section above the active field
    // must not redirect a keystroke to a different control.
    fn id(&mut self, kind: &str, name: &str) -> ElementId {
        let key = format!("{kind}/{name}");
        let n = self.occurrences.entry(key.clone()).or_default();
        *n += 1;
        (gpui::SharedString::from(key), *n).into()
    }

    fn draw(&mut self, nodes: Vec<Node>, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        nodes.into_iter().map(|node| (node.0)(self, window, cx)).collect()
    }
}

fn color(value: Color) -> Rgba {
    rgb((u32::from(value.red()) << 16) | (u32::from(value.green()) << 8) | u32::from(value.blue()))
}

#[derive(Copy, Clone)]
pub(super) struct Colors {
    pub(super) glass: Option<Glass>,
    pub(super) contrast: bool,
    pub(super) panel: Rgba,
    pub(super) text: Rgba,
    pub(super) soft: Rgba,
    pub(super) faint: Rgba,
    pub(super) edge: Rgba,
    pub(super) button: Rgba,
    pub(super) ink: Rgba,
    pub(super) hover: Rgba,
    pub(super) pressed: Rgba,
    pub(super) off: Rgba,
    pub(super) field: Rgba,
    pub(super) disabled: Rgba,
    pub(super) accent: Rgba,
    pub(super) chosen_hover: Rgba,
    pub(super) good: Rgba,
    pub(super) on_accent: Rgba,
    pub(super) focus: Rgba,
    pub(super) warning: Rgba,
    pub(super) critical: Rgba,
    pub(super) rule: Rgba,
}

impl Colors {
    pub(super) fn new(s: &System) -> Self {
        if s.get_contrast() {
            return Self {
                glass: None,
                contrast: true,
                panel: color(s.get_window()),
                text: color(s.get_window_text()),
                soft: color(s.get_window_text()),
                faint: color(s.get_window_text()),
                edge: color(s.get_button_text()),
                rule: color(s.get_window_text()),
                button: color(s.get_button()),
                ink: color(s.get_button_text()),
                hover: color(s.get_button()),
                pressed: color(s.get_button()),
                off: color(s.get_button()),
                field: color(s.get_button()),
                disabled: color(s.get_gray_text()),
                accent: color(s.get_highlight()),
                chosen_hover: color(s.get_highlight()),
                good: color(s.get_window_text()),
                on_accent: color(s.get_highlight_text()),
                focus: color(s.get_highlight()),
                warning: color(s.get_window_text()),
                critical: color(s.get_window_text()),
            };
        }
        let pick = |dark, light| rgb(if s.get_dark() { dark } else { light });
        let glass = Glass::new(s);
        Self {
            glass,
            contrast: false,
            panel: pick(0x17191c, 0xffffff),
            text: pick(0xffffff, 0x101114),
            soft: if glass.is_some() { pick(0xd3d3dd, 0x454552) } else { pick(0xb6babf, 0x4a4e54) },
            faint: pick(0x969ba2, 0x5b6067),
            edge: pick(0x33373d, 0xd3d6da),
            rule: glass.map_or_else(|| pick(0x2a2d32, 0xe1e3e6), |g| g.tint(0xffffff2b, 0x15132823)),
            button: glass.map_or_else(|| pick(0x24272c, 0xeceef0), |g| g.tint(0xffffff19, 0xffffff9e)),
            ink: pick(0xffffff, 0x101114),
            hover: pick(0x2f3339, 0xe1e4e7),
            pressed: pick(0x1f2226, 0xd8dbdf),
            off: pick(0x1d1f23, 0xf3f4f5),
            field: glass.map_or_else(|| pick(0x0f1113, 0xf4f5f6), |g| g.tint(0x0c0b1875, 0xffffffaf)),
            disabled: pick(0x666b73, 0x9a9ea4),
            accent: pick(0xffffff, 0x101114),
            chosen_hover: pick(0xe6e7e9, 0x2a2c31),
            on_accent: pick(0x101114, 0xffffff),
            good: pick(0x7be0a2, 0x09703b),
            focus: pick(0xffffff, 0x101114),
            warning: pick(0xffc253, 0x8a5500),
            critical: pick(0xff7f72, 0xb42e20),
        }
    }

    fn mood(self, mood: Mood) -> Rgba {
        match mood {
            Mood::Busy => self.soft,
            Mood::Good => self.good,
            Mood::Notice => self.text,
            Mood::Warning => self.warning,
            Mood::Critical => self.critical,
        }
    }
}

pub(super) fn custom(draw: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Node {
    Node(Box::new(move |_, window, cx| draw(window, cx)))
}

pub(super) fn col(nodes: Vec<Node>) -> Node {
    col_gap(nodes, 12.)
}

pub(super) fn col_gap(nodes: Vec<Node>, gap: f32) -> Node {
    Node(Box::new(move |page, window, cx| {
        div().flex().flex_col().w_full().min_w_0().flex_shrink_0().gap(px(gap)).children(page.draw(nodes, window, cx)).into_any_element()
    }))
}

pub(super) fn row(nodes: Vec<Node>) -> Node {
    row_gap(nodes, 6.)
}

pub(super) fn row_gap(nodes: Vec<Node>, gap: f32) -> Node {
    Node(Box::new(move |page, window, cx| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(gap))
            .children(page.draw(nodes, window, cx))
            .into_any_element()
    }))
}

pub(super) fn card(title: impl Into<String>, body: Vec<Node>) -> Node {
    let title = title.into();
    Node(Box::new(move |page, window, cx| {
        let c = page.colors;
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(12.))
            .when_some(c.glass, |el, g| g.pane(el))
            .when(c.glass.is_none(), |el| el.bg(c.panel).when(!c.contrast, |el| el.shadow_md()))
            .when(c.contrast, |el| el.border_1().border_color(c.text))
            .rounded(px(24.))
            .px(px(20.))
            .py(px(16.))
            .when(!title.is_empty(), |el| el.child((heading(title).0)(page, window, cx)))
            .children(page.draw(body, window, cx))
            .into_any_element()
    }))
}

pub(super) fn heading(text: impl Into<String>) -> Node {
    let text = text.into();
    Node(Box::new(move |page, _, _| {
        div()
            .id(page.id("heading", &text))
            .role(Role::Heading)
            .aria_level(2)
            .aria_label(text.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(17.))
            .line_height(px(24.))
            .text_color(page.colors.text)
            .child(text)
            .into_any_element()
    }))
}

fn caption(text: String, color: Rgba) -> Div {
    div().min_w_0().text_size(px(13.)).line_height(px(18.)).text_color(color).child(text)
}

pub(super) fn note(text: impl Into<String>) -> Node {
    let text = text.into();
    Node(Box::new(move |page, _, _| {
        let id = page.id("note", &text);
        caption(text.clone(), page.colors.soft).id(id).role(Role::Label).aria_label(text).into_any_element()
    }))
}

pub(super) fn label(text: impl Into<String>) -> Node {
    let text = text.into();
    Node(Box::new(move |page, _, _| {
        div()
            .id(page.id("label", &text))
            .role(Role::Label)
            .aria_label(text.clone())
            .min_w_0()
            .text_color(page.colors.text)
            .text_size(px(14.))
            .line_height(px(20.))
            .child(text)
            .into_any_element()
    }))
}

pub(super) fn badge(text: impl Into<String>, mood: Mood) -> Node {
    let text = text.into();
    Node(Box::new(move |page, _, _| {
        let c = page.colors;
        let tone = c.mood(mood);
        div()
            .id(page.id("badge", &text))
            .role(Role::Label)
            .aria_label(text.clone())
            .flex()
            .items_center()
            .gap(px(7.))
            .bg(c.panel)
            .when(c.contrast, |el| el.border_1().border_color(c.text))
            .rounded(px(14.))
            .px(px(10.))
            .py(px(4.))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(tone))
            .child(caption(text, tone).font_weight(FontWeight::MEDIUM))
            .into_any_element()
    }))
}

pub(super) fn metric(name: impl Into<String>, value: impl Into<String>, mood: Mood) -> Node {
    let (name, value) = (name.into(), value.into());
    Node(Box::new(move |page, _, _| {
        let c = page.colors;
        div()
            .id(page.id("metric", &name))
            .role(Role::Label)
            .aria_label(format!("{name} {value}"))
            .flex()
            .flex_col()
            .gap(px(3.))
            .min_w(px(112.))
            .flex_grow(1.)
            .bg(c.panel)
            .rounded(px(16.))
            .when(c.contrast, |el| el.border_1().border_color(c.text))
            .px(px(15.))
            .py(px(12.))
            .child(caption(name, c.soft))
            .child(div().text_size(px(24.)).line_height(px(30.)).font_weight(FontWeight::SEMIBOLD).text_color(c.mood(mood)).child(value))
            .into_any_element()
    }))
}

pub(super) fn spacer() -> Node {
    custom(|_, _| div().flex_1().into_any_element())
}

pub(super) fn empty() -> Node {
    custom(|_, _| div().hidden().into_any_element())
}

pub(super) fn picture(image: Image, width: f32, height: f32) -> Node {
    custom(move |_, _| {
        let mut frame = div().w(px(width)).h(px(height)).max_w(relative(1.)).rounded(px(14.)).overflow_hidden();
        if let Some(bitmap) = image.render_image() {
            frame = frame.child(img(bitmap).size_full().object_fit(gpui::ObjectFit::Contain));
        }
        frame.into_any_element()
    })
}

fn surface(control: Stateful<Div>, name: String, c: Colors, enabled: bool, chosen: bool) -> Stateful<Div> {
    let active = chosen && enabled;
    control
        .role(Role::Button)
        .aria_label(name)
        .aria_disabled(!enabled)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .min_h(px(34.))
        .max_w(relative(1.))
        .px(px(16.))
        .py(px(6.))
        .when(c.contrast, |el| el.border_1().border_color(if enabled { c.ink } else { c.disabled }))
        .rounded(px(17.))
        .text_size(px(14.))
        .line_height(px(19.))
        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
        .bg(if active {
            c.accent
        } else if enabled {
            c.button
        } else {
            c.off
        })
        .text_color(if !enabled {
            c.disabled
        } else if active {
            c.on_accent
        } else {
            c.ink
        })
        .when_some(c.glass.filter(|_| !active && enabled), |el, g| {
            el.shadow(vec![gpui::BoxShadow::new(px(0.), px(1.), g.tint(0xffffff28, 0xffffffbc).into()).inset()])
        })
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(move |style| style.bg(if active { c.chosen_hover } else { c.hover }))
                .active(move |style| style.bg(if active { c.chosen_hover } else { c.pressed }))
                .focus_visible(move |style| style.border_2().border_color(if active { c.on_accent } else { c.focus }))
        })
}

fn action(text: String, enabled: bool, chosen: bool, is_tab: bool, callback: impl Fn() + 'static) -> Node {
    Node(Box::new(move |page, _, cx| {
        let id = page.id("button", &text);
        surface(page.control(id, enabled, None, cx), text.clone(), page.colors, enabled, chosen)
            .when(is_tab, |el| el.role(Role::Tab).aria_selected(chosen))
            .when(enabled, |el| el.on_click(move |_, _, _| callback()))
            .child(text)
            .into_any_element()
    }))
}

pub(super) fn button(text: impl Into<String>, enabled: bool, callback: impl Fn() + 'static) -> Node {
    action(text.into(), enabled, false, false, callback)
}

pub(super) fn primary(text: impl Into<String>, enabled: bool, callback: impl Fn() + 'static) -> Node {
    action(text.into(), enabled, true, false, callback)
}

pub(super) fn tab(text: impl Into<String>, selected: bool, enabled: bool, callback: impl Fn() + 'static) -> Node {
    action(text.into(), enabled, selected, true, callback)
}

pub(super) fn icon_button(name: impl Into<String>, icon: &'static str, enabled: bool, callback: impl Fn() + 'static) -> Node {
    icon_action(name.into(), icon, None, enabled, callback)
}

pub(super) fn icon_toggle(
    name: impl Into<String>,
    icon: &'static str,
    checked: bool,
    enabled: bool,
    callback: impl Fn(bool) + 'static,
) -> Node {
    icon_action(name.into(), icon, Some(checked), enabled, move || callback(!checked))
}

fn icon_action(name: String, icon: &'static str, checked: Option<bool>, enabled: bool, callback: impl Fn() + 'static) -> Node {
    Node(Box::new(move |page, _, cx| {
        let mut c = page.colors;
        let id = page.id("icon", &name);
        let selected = checked == Some(true);
        let ink = if !enabled {
            c.disabled
        } else if selected {
            c.on_accent
        } else {
            c.ink
        };
        if !c.contrast && matches!(icon, "plus" | "copy" | "pen" | "rename" | "bin" | "delete" | "undo") {
            c.button = c.panel;
            c.off.a = 0.6;
        }
        surface(page.control(id, enabled, None, cx), name.clone(), c, enabled, selected)
            .flex_none()
            .h(px(34.))
            .py(px(0.))
            .gap(px(7.))
            .when(icon != "undo", |el| el.w(px(34.)).px(px(0.)))
            .when(icon == "undo", |el| el.pl(px(13.)))
            .when(checked.is_some(), |el| el.aria_toggled(if selected { Toggled::True } else { Toggled::False }))
            .child(symbol_for(icon, ink, 16.))
            .when(icon == "undo", |el| el.child(name))
            .when(enabled, |el| el.on_click(move |_, _, _| callback()))
            .into_any_element()
    }))
}

pub(super) fn mini_switch(name: impl Into<String>, checked: bool, enabled: bool, callback: impl Fn(bool) + 'static) -> Node {
    switch(name.into(), checked, enabled, true, callback)
}

pub(super) fn toggle(text: impl Into<String>, checked: bool, enabled: bool, callback: impl Fn(bool) + 'static) -> Node {
    switch(text.into(), checked, enabled, false, callback)
}

fn switch(text: String, checked: bool, enabled: bool, compact: bool, callback: impl Fn(bool) + 'static) -> Node {
    Node(Box::new(move |page, _, cx| {
        let c = page.colors;
        let id = page.id("switch", &text);
        page.control(id, enabled, None, cx)
            .role(Role::Switch)
            .aria_label(text.clone())
            .aria_disabled(!enabled)
            .aria_toggled(if checked { Toggled::True } else { Toggled::False })
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(34.))
            .px(px(4.))
            .rounded(px(17.))
            .text_color(if enabled { c.text } else { c.disabled })
            .text_size(px(14.))
            .when(compact, |el| {
                el.child(div().min_w(px(22.)).text_right().font_weight(FontWeight::SEMIBOLD).child(if checked { "On" } else { "Off" }))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .rounded_full()
                    .w(px(46.))
                    .h(px(26.))
                    .px(px(3.))
                    .bg(if !enabled {
                        c.off
                    } else if checked {
                        c.accent
                    } else {
                        c.button
                    })
                    .when(!checked, |el| el.border_1().border_color(if enabled { c.faint } else { c.disabled }))
                    .when(checked, |el| el.justify_end())
                    .child(div().size(px(20.)).rounded_full().bg(if !enabled {
                        c.disabled
                    } else if checked {
                        c.on_accent
                    } else {
                        c.ink
                    })),
            )
            .when(!compact, |el| el.child(text))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(c.hover))
                    .focus_visible(move |s| s.border_2().border_color(c.focus))
                    .on_click(move |_, _, _| callback(!checked))
            })
            .into_any_element()
    }))
}

pub(super) fn swatch(text: impl Into<String>, value: Color, selected: bool, enabled: bool, callback: impl Fn() + 'static) -> Node {
    let text = text.into();
    Node(Box::new(move |page, _, cx| {
        let c = page.colors;
        let id = page.id("swatch", &text);
        page.control(id, enabled, None, cx)
            .role(Role::Button)
            .aria_label(text.clone())
            .aria_disabled(!enabled)
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(14.))
            .text_color(if enabled { c.text } else { c.disabled })
            .aria_toggled(if selected { Toggled::True } else { Toggled::False })
            .p(px(3.))
            .rounded(px(17.))
            .when(selected, |el| el.border_color(c.accent).border_2())
            .child(div().size(px(28.)).rounded_full().bg(color(value)).border_1().border_color(c.faint))
            .when(!text.is_empty(), |el| el.child(div().pr(px(8.)).child(text)))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(c.hover))
                    .focus_visible(move |s| s.border_2().border_color(c.focus))
                    .on_click(move |_, _, _| callback())
            })
            .into_any_element()
    }))
}

/// A label and its explanation share the space left of the control. Group
/// related settings without drawing a separate panel around every line.
pub(super) fn setting(name: &'static str, description: &'static str, control: Node, first: bool) -> Node {
    Node(Box::new(move |page, window, cx| {
        let c = page.colors;
        div()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(14.))
            .when(!first, |el| el.border_t_1().border_color(c.rule).pt(px(12.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child((label(name).0)(page, window, cx))
                    .child((note(description).0)(page, window, cx)),
            )
            .child((control.0)(page, window, cx))
            .into_any_element()
    }))
}
