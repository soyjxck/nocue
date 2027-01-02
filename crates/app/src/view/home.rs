// SPDX-License-Identifier: GPL-3.0-or-later
//! Home shows the hardware first, then what it measures and what controls its speed.

#[path = "dashboard.rs"]
mod dashboard;
#[path = "stage.rs"]
mod hardware;
#[path = "trace.rs"]
pub(super) mod trace;

use std::{cell::Cell, rc::Rc};

use gpui::{App, Div, FocusHandle, FontWeight, Rgba, Role, ScrollHandle, Stateful, Toggled, Window, div, prelude::*, px, rgb};

use super::{glass::Glass, kit::*};
use crate::*;

pub(super) fn page(w: &MainWindow) -> Node {
    let home = w.global::<HomeData>();
    let radiator = w.global::<RadiatorData>();
    let bare = w.global::<StageData>().get_groups().row_count() == 0;
    let status = home.get_status();
    let calm = status.fix.is_empty() && status.or.is_empty() && !matches!(status.mood, Mood::Warning | Mood::Critical);
    let mut body = Vec::new();
    if !bare {
        body.push(if calm { summary(w, status) } else { message(w, status, None, false) });
    }
    for (i, other) in (0_i32..).zip(home.get_others().iter()) {
        body.push(message(w, other, Some(i), false));
    }
    if bare {
        body.push(message(w, home.get_status(), None, true));
    } else if radiator.get_asks() {
        body.push(super::devices::radiator(w));
    } else {
        body.push(stage(w));
    }
    if home.get_chips().row_count() > 0 {
        body.push(hardware::chips(w));
    }
    if home.get_temperatures().row_count() > 0 || home.get_profiles().items.row_count() > 0 {
        let p = Palette::new(w);
        body.push(match p.glass {
            Some(glass) => dashboard::dock(w, p, glass),
            None => dock(w),
        });
    }
    col_gap(body, 9.)
}

pub(super) fn stage(w: &MainWindow) -> Node {
    hardware::stage(w)
}

fn summary(w: &MainWindow, status: MessageCard) -> Node {
    let p = Palette::new(w);
    let good = status.mood == Mood::Good;
    let sign = if good {
        let positive = if p.contrast {
            p.ink
        } else if let Some(glass) = p.glass {
            glass.tint(0x7be0a2ff, 0x189951ff)
        } else if p.dark {
            rgb(0x7be0a2)
        } else {
            rgb(0x09703b)
        };
        custom(move |_, _| {
            div()
                .id("all-good")
                .role(Role::Label)
                .aria_label(status.word.clone())
                .ml(px(4.))
                .size(px(24.))
                .rounded_full()
                .bg(positive)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            if let Some(check) = trace::path(trace::stroke(2.3), "M2 7 L5.5 10.5 L12 3.5", bounds.origin, (1., 1.)) {
                                window.paint_path(check, p.on_accent);
                            }
                        },
                    )
                    .size(px(14.)),
                )
                .into_any_element()
        })
    } else {
        badge(status.word, status.mood)
    };
    let density = w.global::<Density>();
    let size = if p.glass.is_some() && !density.get_compact() {
        if w.get_size().0 >= 1150. { 31. } else { 26. }
    } else if density.get_wide() {
        30.
    } else if density.get_compact() {
        21.
    } else {
        25.
    };
    let title = custom(move |_, _| {
        div()
            .id("status")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(status.title.clone())
            .font_weight(if p.glass.is_some() { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
            .text_size(px(size))
            .line_height(px(size + 8.))
            .child(status.title.clone())
            .into_any_element()
    });
    let mut line = vec![sign, title];
    if status.mood != Mood::Good && !status.text.is_empty() {
        line.push(note(status.text));
    }
    let scenes = w.global::<SceneData>();
    if scenes.get_has_any() {
        let enabled = w.global::<ShellData>().get_can_change();
        let compact = w.global::<Density>().get_compact();
        line.push(spacer());
        if !compact && !scenes.get_why().is_empty() {
            line.push(note(scenes.get_why()));
        }
        if compact || scenes.get_scenes().row_count() > 5 {
            line.push(choices("Scene", scenes.get_brief(), enabled, move |id| scenes.invoke_choose(id)));
        } else {
            line.push(scene_switch(scenes, enabled, p));
        }
    }
    row_gap(line, 11.)
}

fn scene_switch(scenes: SceneData, enabled: bool, p: Palette) -> Node {
    custom(move |window, cx| {
        let rows = scenes.get_scenes();
        let keys = Options::new("home-scene-focus", rows.row_count(), scenes.get_brief().current, window, cx);
        let mut group = div().id("home-scenes").role(Role::RadioGroup).aria_label("Scene").flex().flex_wrap().gap(px(6.)).max_w_full();
        for (i, scene) in rows.iter().enumerate() {
            let active = scene.is_on;
            let color = if active { p.on_accent } else { p.ink };
            let mut item = div()
                .id(("home-scene", i))
                .role(Role::RadioButton)
                .aria_label(scene.spoken)
                .aria_toggled(toggled(active))
                .aria_disabled(!enabled)
                .bg(if active { p.accent } else { p.dock })
                .text_color(color)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(14.))
                .line_height(px(30.))
                .px(px(14.))
                .max_w(px(175.))
                .truncate()
                .rounded_full()
                .border_2()
                .border_color(if active { p.accent } else { p.rule })
                .when(!enabled && !p.contrast, |el| el.opacity(0.6))
                .child(scene.name);
            if enabled {
                let data = scenes.clone();
                item = keys
                    .bind(item, i, None)
                    .hover(move |s| s.border_color(p.accent))
                    .focus_visible(move |s| s.border_color(color))
                    .on_click(move |_, _, _| data.invoke_choose(scene.id.clone()));
            }
            group = group.child(item);
        }
        group.into_any_element()
    })
}

fn message(w: &MainWindow, m: MessageCard, other: Option<i32>, bare: bool) -> Node {
    let w = w.clone();
    let p = Palette::new(&w);
    custom(move |window, cx| {
        let question = !m.or.is_empty();
        let important = m.mood == Mood::Critical;
        let ink = if important { p.on_plate } else { p.ink };
        let background = match m.mood {
            Mood::Critical => p.plate,
            Mood::Warning if !p.contrast => {
                if p.dark {
                    rgb(0x352a1c)
                } else {
                    rgb(0xfff2da)
                }
            }
            _ => p.dock,
        };
        let index = other.map_or(0, |i| i as usize + 1);
        let mut frame = div()
            .id(("home-message", index))
            .role(Role::Group)
            .aria_label(format!("{}. {}. {}", m.word, m.title, m.text))
            .flex()
            .flex_col()
            .gap(px(7.))
            .w_full()
            .flex_none()
            .bg(background)
            .border_1()
            .border_color(if p.contrast { ink } else { p.rule })
            .rounded(px(21.))
            .px(px(22.))
            .py(px(16.))
            .when(bare, |el| el.min_h(px(230.)).items_center().justify_center().text_center().gap(px(12.)));
        let title = div()
            .text_size(px(if other.is_some() { 17. } else { 22. }))
            .line_height(px(27.))
            .text_color(ink)
            .font_weight(FontWeight::SEMIBOLD)
            .child(m.title.clone());
        let detail = div()
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(if important { ink } else { p.soft })
            .when(bare, |el| el.max_w(px(600.)))
            .child(m.text.clone());
        if important && !bare {
            let sign = gpui::canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let octagon = "M10 0 L22 0 L32 10 L32 22 L22 32 L10 32 L0 22 L0 10 Z";
                    if let Some(path) = trace::path(gpui::PathBuilder::default(), octagon, bounds.origin, (1., 1.)) {
                        window.paint_path(path, ink);
                    }
                    if let Some(path) = trace::path(trace::stroke(4.), "M16 8 L16 18 M16 24 L16 24.2", bounds.origin, (1., 1.)) {
                        window.paint_path(path, background);
                    }
                },
            )
            .size(px(32.))
            .flex_none();
            let words = div().flex().flex_col().min_w_0().flex_1().gap(px(6.)).child(title).when(!m.text.is_empty(), |el| el.child(detail));
            frame = frame.child(div().flex().items_center().gap(px(22.)).pl(px(5.)).child(sign).child(words));
        } else {
            let sign = window.with_id(("message-sign", index), |window| render(badge(m.word.clone(), m.mood), &w, window, cx));
            frame = frame
                .child(div().flex().items_center().gap(px(12.)).when(bare, |el| el.flex_col()).child(sign).child(title))
                .when(!m.text.is_empty(), |el| el.child(detail));
        }
        if !m.fix.is_empty() {
            let fix = |answer| {
                let home = w.global::<HomeData>();
                move || match other {
                    None => home.invoke_fix_status(answer),
                    Some(index) => home.invoke_fix_other(index, answer),
                }
            };
            // Closing a conflicting program, for instance, works even when the service is unavailable.
            let enabled = !question || w.global::<ShellData>().get_can_change();
            let mut buttons = vec![primary(m.fix.clone(), enabled, fix(false))];
            if question {
                buttons.push(button(m.or.clone(), enabled, fix(true)));
            }
            frame = frame.child(window.with_id(("message-actions", index), |window| render(row(buttons), &w, window, cx)));
        }
        frame.into_any_element()
    })
}

// The profile list and the lighting stage each get one tab stop. Arrows move focus without committing an edit.
struct Options(Rc<[FocusHandle]>);

impl Options {
    fn new(key: &'static str, count: usize, selected: i32, window: &mut Window, cx: &mut App) -> Self {
        let current = usize::try_from(selected).ok().filter(|i| *i < count).unwrap_or_default();
        let handles = (0..count)
            .map(|i| {
                let state = window.use_keyed_state((key, i), cx, |_, cx| cx.focus_handle());
                state.read(cx).clone().tab_stop(i == current)
            })
            .collect();
        Self(handles)
    }

    fn bind(&self, el: Stateful<Div>, index: usize, scroll: Option<ScrollHandle>) -> Stateful<Div> {
        let Some(handle) = self.0.get(index) else { return el };
        let handles = self.0.clone();
        el.track_focus(handle).aria_position_in_set(index.saturating_add(1)).aria_size_of_set(handles.len()).cursor_pointer().on_key_down(
            move |event, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let next = match event.keystroke.key.as_str() {
                    "left" | "up" => index.saturating_sub(1),
                    "right" | "down" => index.saturating_add(1),
                    "home" => 0,
                    "end" => handles.len().saturating_sub(1),
                    _ => return,
                };
                if let Some(target) = handles.get(next) {
                    target.focus(window, cx);
                    if let Some(scroll) = &scroll {
                        scroll.scroll_to_item(next);
                    }
                    window.refresh();
                }
                cx.stop_propagation();
            },
        )
    }
}

fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

fn compact_dock(width: f32, height: f32) -> bool {
    width < 930. || height < 600.
}

fn dock(w: &MainWindow) -> Node {
    let p = Palette::new(w);
    let home = w.global::<HomeData>();
    let enabled = w.global::<ShellData>().get_can_change();
    let readings: Vec<_> = home.get_temperatures().iter().collect();
    let choices = home.get_profiles();
    let scene = home.get_profile_of();
    custom(move |window, cx| {
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let compact = compact_dock(width, f32::from(viewport.height));
        let wide = width >= 1560. && !compact;
        let stacked = width < 700.;
        let pad = if compact { 14. } else { 20. };
        let mut panel = div()
            .flex()
            .flex_none()
            .min_w_0()
            .w_full()
            .gap(px(pad))
            .p(px(pad))
            .rounded(px(24.))
            .bg(p.dock)
            .when(p.contrast, |el| el.border_1().border_color(p.ink))
            .when(stacked, |el| el.flex_col());
        if let Some(first) = readings.first() {
            let mut plots = div().flex().min_w_0().gap(px(pad)).when(!stacked, |el| el.flex_1()).when(!wide, |el| el.flex_col());
            let has_coolant = first.limit >= 0.;
            let height = if compact {
                103.
            } else if wide {
                214.
            } else {
                134.
            };
            if has_coolant {
                plots = plots.child(coolant(first, height, compact, p).when(wide, |el| el.flex_1().flex_grow(1.3)));
            }
            let mut processors = readings.iter().skip(usize::from(has_coolant)).peekable();
            if processors.peek().is_some() {
                if has_coolant {
                    plots = plots.child(rule(wide, p));
                }
                let high = if wide {
                    height
                } else if !has_coolant {
                    height + 24.
                } else if compact {
                    66.
                } else {
                    95.
                };
                let mut chips = div().flex().min_w_0().h(px(high)).gap(px(pad)).when(wide, |el| el.flex_1());
                for tile in processors {
                    chips = chips.child(processor(tile, high, compact, p));
                }
                plots = plots.child(chips);
            }
            panel = panel.child(plots);
        }

        let count = choices.items.row_count();
        if count > 0 {
            let full = readings.is_empty() || stacked;
            let narrow = compact && !full;
            if !readings.is_empty() {
                panel = panel.child(rule(!stacked, p));
            }
            let mut profiles = div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(7.))
                .when(!full, |el| {
                    el.w(px(if narrow {
                        176.
                    } else if wide {
                        320.
                    } else {
                        280.
                    }))
                })
                .when(full, |el| el.w_full());
            if !scene.is_empty() {
                let label = format!("Cooling in {scene}");
                profiles =
                    profiles.child(div().pl(px(13.)).text_size(px(13.)).line_height(px(18.)).text_color(p.soft).truncate().child(label));
            }
            let keys = Options::new("home-profile-focus", count, choices.current, window, cx);
            let state = window.use_keyed_state("profile-scroll", cx, |_, _| (ScrollHandle::new(), Cell::new(None)));
            let (scroll, shown) = state.read(cx);
            let selected = usize::try_from(choices.current).ok().filter(|i| *i < count);
            if shown.replace(selected) != selected
                && let Some(i) = selected
            {
                scroll.scroll_to_item(i);
            }
            // Make the four built-ins and one personal profile visible together.
            let pitch = if compact {
                40.
            } else if wide {
                44.
            } else {
                55.
            } - if scene.is_empty() { 0. } else { 5. };
            let mut list = div()
                .id("home-profiles")
                .role(Role::RadioGroup)
                .aria_label("Cooling profile")
                .flex()
                .flex_col()
                .gap(px(4.))
                .max_h(px(pitch * 5. - 4.))
                .overflow_y_scroll()
                .track_scroll(scroll);
            for (i, choice) in choices.items.iter().enumerate() {
                let selected = selected == Some(i);
                let color = if selected { p.on_accent } else { p.ink };
                let mut option = div()
                    .id(("home-profile", i))
                    .role(Role::RadioButton)
                    .aria_toggled(toggled(selected))
                    .aria_disabled(!enabled)
                    .aria_label(choice.name.clone())
                    .aria_description(choice.detail.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .h(px(pitch - 4.))
                    .px(px(12.))
                    .rounded_full()
                    .border_2()
                    .border_color(if selected { p.accent } else { p.dock })
                    .bg(if selected { p.accent } else { p.dock })
                    .text_color(color)
                    .text_size(px(14.))
                    .when(!enabled && !p.contrast, |el| el.opacity(0.6))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .child(choice.name),
                    );
                if !narrow {
                    option = option.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(if selected { color } else { p.soft })
                            .child(choice.detail),
                    );
                }
                if enabled {
                    let data = home.clone();
                    option = keys
                        .bind(option, i, Some(scroll.clone()))
                        .when(!selected, |el| el.hover(move |s| s.bg(p.hover)))
                        .focus_visible(move |s| s.border_color(color))
                        .on_click(move |_, _, _| data.invoke_choose_profile(choice.id.clone()));
                }
                list = list.child(option);
            }
            panel = panel.child(profiles.child(list));
        }
        panel.into_any_element()
    })
}

fn rule(vertical: bool, p: Palette) -> Div {
    div().flex_none().bg(p.rule).when(vertical, |d| d.w(px(1.))).when(!vertical, |d| d.h(px(1.)))
}

fn coolant(tile: &Temperature, height: f32, compact: bool, p: Palette) -> Div {
    let ink = match tile.mood {
        Mood::Critical => p.hot,
        Mood::Warning => p.warm,
        _ => p.ink,
    };
    let size = if compact {
        48.
    } else if height > 160. {
        72.
    } else {
        66.
    };
    let caption = |text: String| div().text_size(px(13.)).line_height(px(18.)).text_color(p.soft).truncate().child(text);
    let mut graph = div().flex().flex_col().flex_1().min_w_0().h_full().pt(px(4.)).pr(px(6.)).gap(px(6.));
    if tile.has_line {
        graph = graph
            .child(div().flex_1().min_h_0().child(trace::main(tile, ink, p)))
            .child(div().flex().justify_between().child(caption("5 minutes ago".into())).child(caption("Now".into())));
    } else if !tile.detail.is_empty() && tile.detail != tile.spare {
        graph = graph.justify_center().items_end().child(caption(tile.detail.clone()));
    }
    let value = div()
        .flex()
        .items_start()
        .gap(px(5.))
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .child(div().text_size(px(size)).line_height(px(size * 1.12)).child(tile.value.clone()))
        .child(div().pt(px(size * 0.18)).text_color(p.soft).text_size(px(18.)).child(tile.unit.clone()));
    let words = div()
        .flex()
        .flex_col()
        .justify_start()
        .min_w_0()
        .child(caption(tile.name.clone()))
        .child(value)
        .child(caption(tile.spare.clone()).when(tile.mood != Mood::Good, |el| el.text_color(ink).font_weight(FontWeight::SEMIBOLD)));
    div()
        .flex()
        .min_w_0()
        .h(px(height))
        .gap(px(if compact { 12. } else { 23. }))
        .child(
            div().id("coolant").role(Role::Group).aria_label(tile.spoken.clone()).flex().min_w_0().max_w(gpui::relative(0.55)).child(words),
        )
        .child(graph)
}

fn processor(tile: &Temperature, height: f32, compact: bool, p: Palette) -> impl IntoElement {
    let size = if compact { 26. } else { 32. };
    let unit = if tile.unit.is_empty() { "" } else { "°" };
    let value = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(9.))
        .text_color(p.ink)
        .child(div().text_size(px(size)).line_height(px(37.)).font_weight(FontWeight::MEDIUM).child(format!("{}{unit}", tile.value)))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().text_size(px(14.)).line_height(px(18.)).font_weight(FontWeight::SEMIBOLD).child(tile.name.clone()))
                .child(div().text_size(px(12.)).line_height(px(16.)).text_color(p.soft).truncate().child(tile.detail.clone())),
        );
    div()
        .id(format!("processor-{}", tile.name))
        .role(Role::Group)
        .aria_label(tile.spoken.clone())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h(px(height))
        .gap(px(5.))
        .pr(px(4.))
        .pb(px(4.))
        .child(value)
        .child(div().flex_1().min_h_0().child(trace::small(tile.line.clone(), tile.dot, p)))
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    dark: bool,
    pub(super) glass: Option<Glass>,
    pub(super) contrast: bool,
    pub(super) dock: Rgba,
    pub(super) ink: Rgba,
    pub(super) soft: Rgba,
    pub(super) rule: Rgba,
    pub(super) accent: Rgba,
    pub(super) on_accent: Rgba,
    hover: Rgba,
    warm: Rgba,
    hot: Rgba,
    plate: Rgba,
    on_plate: Rgba,
}

impl Palette {
    pub(super) fn new(w: &MainWindow) -> Self {
        let system = w.global::<System>();
        let (dark, contrast) = (system.get_dark(), system.get_contrast());
        let color = |c: Color| rgb(u32::from_be_bytes([0, c.red(), c.green(), c.blue()]));
        let pick = |night, day, high: Color| if contrast { color(high) } else { rgb(if dark { night } else { day }) };
        let glass = Glass::new(&system);
        Self {
            glass,
            dark,
            contrast,
            dock: pick(0x17191c, 0xffffff, system.get_window()),
            ink: pick(0xffffff, 0x101114, system.get_window_text()),
            soft: glass.map_or_else(|| pick(0xb6babf, 0x4a4e54, system.get_window_text()), |g| g.tint(0xd3d3ddff, 0x454552ff)),
            rule: glass.map_or_else(|| pick(0x2a2d32, 0xe1e3e6, system.get_window_text()), |g| g.tint(0xffffff40, 0x2526363d)),
            accent: pick(0xffffff, 0x101114, system.get_highlight()),
            on_accent: pick(0x101114, 0xffffff, system.get_highlight_text()),
            hover: pick(0x2f3339, 0xe1e4e7, system.get_button()),
            warm: pick(0xffc253, 0x8a5500, system.get_window_text()),
            hot: pick(0xff7f72, 0xb42e20, system.get_window_text()),
            plate: pick(0xc8382b, 0xbd2f22, system.get_window()),
            on_plate: pick(0xffffff, 0xffffff, system.get_window_text()),
        }
    }
}
