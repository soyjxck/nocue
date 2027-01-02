// SPDX-License-Identifier: GPL-3.0-or-later
//! The active profile and the rule for one pump, fan, controller or group.

#[path = "curve.rs"]
mod curve;

use super::kit::*;
use crate::*;
use gpui::{FontWeight, ObjectFit, Rgba, Role, ScrollHandle, div, img, prelude::*, px, rgb};

#[derive(Clone, Copy)]
struct Colors {
    contrast: bool,
    panel: Rgba,
    ink: Rgba,
    soft: Rgba,
    faint: Rgba,
    other: Rgba,
    rule: Rgba,
    live: Rgba,
    danger: Rgba,
    focus: Rgba,
}

impl Colors {
    fn new(system: &System, enabled: bool) -> Self {
        let color = |c: Color| rgb(u32::from_be_bytes([0, c.red(), c.green(), c.blue()]));
        if system.get_contrast() {
            let ink = color(if enabled { system.get_window_text() } else { system.get_gray_text() });
            return Self {
                contrast: true,
                panel: color(system.get_window()),
                ink,
                soft: ink,
                faint: ink,
                other: ink,
                rule: ink,
                live: if enabled { color(system.get_highlight()) } else { ink },
                danger: ink,
                focus: color(system.get_highlight()),
            };
        }
        let pick = |dark, light| rgb(if system.get_dark() { dark } else { light });
        let active = |dark, light| if enabled { pick(dark, light) } else { pick(0x666b73, 0x9a9ea4) };
        Self {
            contrast: false,
            panel: pick(0x17191c, 0xffffff),
            ink: active(0xffffff, 0x101114),
            soft: active(0xb6babf, 0x4a4e54),
            faint: active(0x969ba2, 0x5b6067),
            other: pick(0x666b73, 0x9a9ea4),
            rule: pick(0x2a2d32, 0xe1e3e6),
            live: active(0x7be0a2, 0x09703b),
            danger: active(0xff7f72, 0xb42e20),
            focus: pick(0xffffff, 0x101114),
        }
    }
}

pub(super) fn page(w: &MainWindow) -> Node {
    let d = w.global::<CoolingData>();
    let enabled = w.global::<ShellData>().get_can_change();
    let mut body = vec![profiles(w, &d, enabled)];
    // The last channel and rule can linger until the first profile arrives.
    if d.get_name().is_empty() {
        body.push(note("Waiting for cooling profiles."));
        return col(body);
    }
    if d.get_is_many() {
        body.push(controllers(w, &d, enabled));
    } else {
        if d.get_groups().row_count() > 0 {
            body.push(groups(w, &d, enabled));
        }
        body.push(rule(w, &d, enabled));
    }
    if !d.get_absent().is_empty() {
        body.push(row(vec![note(d.get_absent()), button("Forget it", enabled, command(&d, CoolingData::invoke_forget_absent))]));
    }
    if d.get_fan_responses().row_count() > 0 || !d.get_calibrating_fan().is_empty() {
        body.push(calibration(w, &d, enabled));
    }
    col(body)
}

fn command(d: &CoolingData, run: fn(&CoolingData)) -> impl Fn() + use<> {
    let d = d.clone();
    move || run(&d)
}

/// The active profile is also the full picker. It keeps keyboard and screen reader access to
/// profiles which don't fit on the strip, including long user-defined names.
fn profiles(w: &MainWindow, d: &CoolingData, enabled: bool) -> Node {
    let has_profile = !d.get_name().is_empty();
    let own = has_profile && !d.get_is_built_in();
    let mut actions = vec![
        icon_button("New profile", "plus", enabled, command(d, CoolingData::invoke_new)),
        icon_button("Copy", "copy", enabled && has_profile, command(d, CoolingData::invoke_copy)),
    ];
    if own {
        actions.push(icon_button("Rename", "pen", enabled, command(d, CoolingData::invoke_rename)));
        actions.push(icon_button("Delete", "bin", enabled, command(d, CoolingData::invoke_delete)));
    }
    actions.push(icon_button("Undo", "undo", d.get_can_undo(), command(d, CoolingData::invoke_undo)));
    let options = d.get_profiles();
    let current = usize::try_from(options.current).ok();
    let available = page_width(w) - (if own { 160. } else { 80. }) - 100.;
    let pill_width = |name: &str| 32. + name.chars().count() as f32 * 7.5;
    let total: f32 = options.items.iter().map(|p| pill_width(&p.name) + 6.).sum();
    let mut profiles = Vec::new();
    if current.is_some_and(|i| i < options.items.row_count()) && total <= available {
        for (index, profile) in options.items.iter().enumerate() {
            let data = d.clone();
            profiles.push(if current == Some(index) {
                selected_choices("Cooling profile", options.clone(), pill_width(&profile.name), enabled, move |id| {
                    data.invoke_choose_profile(id)
                })
            } else {
                tab(profile.name, false, enabled, move || data.invoke_choose_profile(profile.id.clone()))
            });
        }
    } else {
        let data = d.clone();
        profiles.push(inline_choices("Cooling profile", options, available.clamp(136., 250.), enabled, move |id| {
            data.invoke_choose_profile(id)
        }));
    }
    row(vec![row(profiles), spacer(), row(actions)])
}

fn page_width(w: &MainWindow) -> f32 {
    let (width, _) = w.get_size();
    let density = w.global::<Density>();
    width
        - if density.get_wide() {
            156.
        } else if density.get_compact() {
            106.
        } else {
            126.
        }
}

fn groups(w: &MainWindow, d: &CoolingData, enabled: bool) -> Node {
    let compact = w.global::<Density>().get_compact();
    let colors = Colors::new(&w.global::<System>(), enabled);
    let candidates = d.get_single_fans();
    let add = if candidates.row_count() == 0 {
        0.
    } else if compact {
        34.
    } else {
        152.
    };
    let room = page_width(w) - if add > 0. { add + 6. } else { 0. };
    let count = d.get_groups().row_count() as f32;
    let pictures: usize = d.get_groups().iter().map(|g| g.parts.row_count()).sum();
    let empty = d.get_groups().iter().filter(|g| g.parts.row_count() == 0).count() as f32;
    let space = (room - 8. * (count - 1.) - 18. * (count - empty) - 72. * empty) / pictures.max(1) as f32 - 6.;
    let size = space.clamp(36., if compact { 44. } else { 66. }).floor();
    let height = if compact { 80. } else { 106. };
    let choose = d.clone();
    let pictures = custom(move |_, _| {
        let mut groups = div()
            .id("cooling-groups")
            .role(Role::ListBox)
            .aria_label("Part of the cooler")
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .max_w(px(room.max(100.)))
            .rounded(px(20.))
            .when(enabled, |el| {
                let keys = choose.clone();
                el.focusable().tab_stop(true).focus_visible(move |s| s.border_1().border_color(colors.focus)).on_key_down(
                    move |e, _, cx| {
                        if navigate(&keys, e) {
                            cx.stop_propagation();
                        }
                    },
                )
            });
        for (i, group) in choose.get_groups().iter().enumerate() {
            let selected = usize::try_from(choose.get_group()).ok() == Some(i);
            let items = group.parts.row_count();
            let width = if items == 0 { 72. } else { items as f32 * (size + 6.) + 18. };
            let mut parts = div().flex().items_center().justify_center().gap(px(6.)).h(px(size)).flex_none();
            if items == 0 {
                let ink = if selected { colors.ink } else { colors.soft };
                parts = parts.child(super::symbol_for("fan", ink, size * 0.62));
            }
            let mut spoken = group.spoken;
            for part in group.parts.iter() {
                let mut portrait = div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(size))
                    .rounded(px(if part.is_pump { size / 2. } else { size * 0.085 }))
                    .when(part.is_stuck, |el| el.border_2().border_color(colors.danger));
                if let Some(bitmap) = part.picture.render_image() {
                    let opacity = if colors.contrast {
                        1.
                    } else if part.is_stuck {
                        0.45
                    } else if selected {
                        1.
                    } else {
                        0.62
                    };
                    portrait = portrait.child(img(bitmap).absolute().inset_0().size_full().object_fit(ObjectFit::Contain).opacity(opacity));
                }
                if part.is_stuck {
                    spoken.push_str(", not turning");
                } else if !part.speed.is_empty() {
                    spoken.push_str(&format!(", {} RPM", part.speed));
                }
                if !part.is_pump && (!part.speed.is_empty() || part.is_stuck) {
                    let (face, text) = if colors.contrast {
                        (colors.panel, colors.ink)
                    } else if part.is_stuck {
                        (rgb(0xc8382b), rgb(0xffffff))
                    } else {
                        // The badge stays dark even in the light theme.
                        (rgb(0x101215).opacity(0.84), if selected { rgb(0xffffff) } else { rgb(0xb6babf) })
                    };
                    portrait = portrait.child(
                        div()
                            .px(px(4.5))
                            .line_height(px(17.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .rounded_full()
                            .bg(face)
                            .text_color(text)
                            .child(if part.is_stuck { "0".into() } else { part.speed }),
                    );
                }
                parts = parts.child(portrait);
            }
            let data = choose.clone();
            groups =
                groups.child(
                    div()
                        .id(("cooling-group", i))
                        .role(Role::ListBoxOption)
                        .aria_label(spoken)
                        .aria_selected(selected)
                        .aria_disabled(!enabled)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .flex_none()
                        .w(px(width))
                        .h(px(height))
                        .gap(px(5.))
                        .rounded(px(if compact { 16. } else { 22. }))
                        .border_2()
                        .border_color(colors.panel.opacity(0.))
                        .when(selected, |el| el.aria_active_descendant().bg(colors.panel).border_color(colors.focus))
                        .when(enabled, |el| {
                            el.cursor_pointer()
                                .hover(move |s| {
                                    if selected || colors.contrast { s.border_color(colors.focus) } else { s.bg(colors.panel.opacity(0.5)) }
                                })
                                .on_click(move |_, _, _| data.invoke_choose_part(group.id.clone()))
                        })
                        .child(parts)
                        .child(
                            div()
                                .max_w_full()
                                .px(px(4.))
                                .truncate()
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                .text_color(if selected { colors.ink } else { colors.soft })
                                .child(group.name),
                        ),
                );
        }
        groups.into_any_element()
    });
    let mut controls = vec![pictures];
    if add > 0. {
        let d = d.clone();
        controls.push(add_choices("Set a speed for a fan or group", Choices { items: candidates, current: -1 }, add, enabled, move |id| {
            d.invoke_add_single_fan(id)
        }));
    }
    row(controls)
}

/// Skip non-selectable controller headings when moving between channels.
fn navigate(d: &CoolingData, e: &gpui::KeyDownEvent) -> bool {
    if e.keystroke.modifiers.modified() {
        return false;
    }
    let (current, parts): (i32, Vec<(i32, String)>) = if d.get_is_many() {
        (d.get_row(), (0_i32..).zip(d.get_rows().iter()).filter(|(_, r)| r.can_choose).map(|(i, r)| (i, r.id)).collect())
    } else {
        (d.get_group(), (0_i32..).zip(d.get_groups().iter()).map(|(i, g)| (i, g.id)).collect())
    };
    let next = match e.keystroke.key.as_str() {
        "up" | "left" => parts.iter().rfind(|(i, _)| *i < current),
        "down" | "right" => parts.iter().find(|(i, _)| *i > current),
        "home" => parts.first(),
        "end" => parts.last(),
        _ => return false,
    };
    if let Some((index, id)) = next
        && *index != current
    {
        d.invoke_choose_part(id.clone());
    }
    true
}

/// Keep each controller with its channels. Scroll only the list so the curve stays in reach.
fn controllers(w: &MainWindow, d: &CoolingData, enabled: bool) -> Node {
    let w = w.clone();
    let d = d.clone();
    let c = Colors::new(&w.global::<System>(), enabled);
    let density = w.global::<Density>();
    let list_width = (page_width(&w) - 610.).clamp(184., 268.);
    let list_height = (w.get_size().1 - 2. * super::edge(&density) - 46.).max(215.);
    let chosen_face = if c.contrast { c.focus } else { c.ink };
    let chosen_ink = if c.contrast { super::ink(w.global::<System>().get_highlight_text()) } else { c.panel };
    custom(move |window, cx| {
        let selected = usize::try_from(d.get_row()).ok();
        let scroll = window.use_keyed_state("cooling-channel-scroll", cx, |_, _| (ScrollHandle::new(), std::cell::Cell::new(None)));
        let (scroll, previous) = scroll.read(cx);
        if previous.replace(selected) != selected
            && let Some(index) = selected
        {
            scroll.scroll_to_item(index);
        }
        let keys = d.clone();
        let mut list = div()
            .id("cooling-channels")
            .role(Role::ListBox)
            .aria_label("Fans and pumps")
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(3.))
            .p(px(9.))
            .rounded(px(24.))
            .bg(c.panel)
            .when(c.contrast, |el| el.border_1().border_color(c.rule))
            .w(px(list_width))
            .max_h(px(list_height))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .when(enabled, |el| {
                el.focusable().tab_stop(true).focus_visible(move |s| s.border_1().border_color(c.focus)).on_key_down(move |e, _, cx| {
                    if navigate(&keys, e) {
                        cx.stop_propagation();
                    }
                })
            });
        for (i, part) in d.get_rows().iter().enumerate() {
            let chosen = selected == Some(i);
            let choose = d.clone();
            let stacked = list_width < 230. && (!part.speed.is_empty() || !part.percent.is_empty());
            let name = div()
                .max_w_full()
                .when(!stacked, |el| el.flex_1())
                .min_w_0()
                .truncate()
                .text_color(if chosen { chosen_ink } else { c.ink })
                .when(chosen || part.is_head, |el| el.font_weight(FontWeight::SEMIBOLD))
                .child(part.name);
            let selectable = enabled && part.can_choose;
            let values = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(part.has_own, |el| el.child(div().size(px(7.)).rounded_full().bg(if chosen { chosen_ink } else { c.soft })))
                .child(div().when(part.is_stuck && !chosen, |el| el.text_color(c.danger)).child(part.speed))
                .when(!part.percent.is_empty(), |el| el.child(div().w(px(34.)).text_right().child(part.percent.clone())));
            list = list.child(
                div()
                    .id(("cooling-channel", i))
                    .role(Role::ListBoxOption)
                    .aria_label(part.spoken)
                    .aria_selected(chosen)
                    .aria_disabled(!selectable)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(if stacked { 0. } else { 6. }))
                    .px(px(8.))
                    .h(px(if stacked { 44. } else { 33. }))
                    .rounded(px(16.))
                    .when(stacked, |el| el.flex_col().items_start().justify_center().line_height(px(17.)))
                    .text_size(px(13.))
                    .text_color(if chosen { chosen_ink } else { c.soft })
                    .border_1()
                    .border_color(if chosen { chosen_face } else { c.panel })
                    .when(part.is_head, |el| el.mt(px(7.)))
                    .when(!part.is_head && !part.percent.is_empty(), |el| el.pl(px(15.)))
                    .when(chosen, |el| el.aria_active_descendant().bg(chosen_face))
                    .when(selectable, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.border_color(c.focus))
                            .on_click(move |_, _, _| choose.invoke_choose_part(part.id.clone()))
                    })
                    .child(name)
                    .child(values),
            );
        }
        // Each nested kit render owns its focus order and editable fields.
        let editor = window.with_id("controller-rule", |window| render(rule(&w, &d, enabled), &w, window, cx));
        div()
            .flex()
            .flex_none()
            .w_full()
            .items_start()
            .gap(px(12.))
            .child(list)
            .child(div().flex().flex_col().min_w_0().flex_1().child(editor))
            .into_any_element()
    })
}

fn rule(w: &MainWindow, d: &CoolingData, enabled: bool) -> Node {
    let mut body = Vec::new();
    let many = d.get_is_many();
    let width = page_width(w);
    let narrow = width < 820. || many || d.get_can_follow();
    let limit = d.get_has_coolant().then(|| {
        let limit = d.clone();
        let label =
            if narrow || (width < 905. && d.get_kinds().items.row_count() > 2) { "Coolant limit" } else { "Coolant limit for full speed" };
        row(vec![
            note(label),
            inline_number("Coolant limit for full speed", d.get_limit(), enabled, move |value| limit.invoke_set_limit(value)),
        ])
    });

    let kinds = d.get_kinds();
    let mut controls = Vec::new();
    if narrow {
        let kind = d.clone();
        controls.push(inline_choices(d.get_part_name(), kinds, 190., enabled, move |id| kind.invoke_choose_kind(id)));
    } else {
        for (index, option) in kinds.items.iter().enumerate() {
            let kind = d.clone();
            let selected = Some(index) == usize::try_from(kinds.current).ok();
            controls.push(tab(option.name, selected, enabled, move || kind.invoke_choose_kind(option.id.clone())));
        }
    }
    if d.get_is_curve() {
        let d = d.clone();
        let room = if many {
            (width - 440.).clamp(150., 240.)
        } else if narrow && limit.is_some() {
            // Keep the toolbar on one line. Reserve the card padding (40),
            // rule (190), gaps (18) and coolant limit including °F (200).
            (width - 448.).clamp(140., 180.)
        } else if narrow {
            180.
        } else {
            194.
        };
        controls.push(inline_choices("Temperature to follow", d.get_sensors(), room, enabled, move |id| d.invoke_choose_sensor(id)));
    }
    if d.get_can_follow() {
        controls.push(button(d.get_follow_label(), enabled, command(d, CoolingData::invoke_follow_others)));
    }
    if many {
        let mut title = if width < 700. {
            let title = d.get_title();
            vec![custom(move |_, _| {
                div()
                    .id("cooling-title")
                    .role(Role::Heading)
                    .aria_level(2)
                    .aria_label(title.clone())
                    .flex_1()
                    .min_w_0()
                    .text_size(px(15.))
                    .line_height(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone())
                    .into_any_element()
            })]
        } else {
            vec![heading(d.get_title()), spacer()]
        };
        title.extend(limit);
        body.push(row(title));
        if !d.get_source().is_empty() {
            body.push(note(d.get_source()));
        }
    } else if let Some(limit) = limit {
        controls.push(spacer());
        controls.push(limit);
    }
    body.push(row(controls));
    if !d.get_has_coolant() {
        body.push(note(if d.get_is_curve() {
            "No coolant sensor. The coolant limit cannot force full speed. Set the last point of the curve to 100%."
        } else {
            "No coolant sensor. The coolant limit cannot force full speed."
        }));
    }
    if !d.get_decides().is_empty() {
        body.push(note(d.get_decides()));
    }
    if d.get_is_curve() {
        let data = w.global::<CurveData>();
        body.push(curve::graph(w, enabled, graph_height(w, d)));
        body.push(point_controls(d, &data, enabled));
    } else {
        let fixed = d.get_fixed();
        let rpm = fixed.unit == "RPM";
        let caption = if rpm { "Target RPM" } else { "Fixed speed (%)" };
        let value = format!("{}{}", fixed.value, if rpm { " RPM" } else { "%" });
        let colors = Colors::new(&w.global::<System>(), enabled);
        body.push(custom(move |_, _| {
            div()
                .text_center()
                .text_color(colors.ink)
                .text_size(px(48.))
                .line_height(px(62.))
                .font_weight(FontWeight::MEDIUM)
                .mt(px(20.))
                .child(value.clone())
                .into_any_element()
        }));
        let change = d.clone();
        let mut speed =
            vec![spacer(), slider(caption, fixed.value, fixed.least, fixed.most, enabled, move |value| change.invoke_set_fixed(value))];
        if rpm {
            let d = d.clone();
            speed.push(inline_number("Exact target", fixed, enabled, move |value| d.invoke_set_fixed(value)));
        }
        speed.push(spacer());
        body.push(row(speed));
        body.push(note(d.get_fixed_note()));
    }
    card("", body)
}

/// Reserve one line for each toolbar and the point editor. Extra notices can scroll,
/// but the single-controller graph fills the rest of the page at every window size.
fn graph_height(w: &MainWindow, d: &CoolingData) -> f32 {
    let density = w.global::<Density>();
    let mut height = w.get_size().1 - 2. * super::edge(&density);
    let toolbar = 34. + 12.;
    let dock = 2. * 16. + 2. * toolbar;
    height -= toolbar + dock;
    if d.get_is_many() {
        height -= toolbar;
        if !d.get_source().is_empty() {
            height -= 30.;
        }
        if page_width(w) < 790. {
            height -= toolbar;
        }
    } else if d.get_groups().row_count() > 0 {
        height -= if density.get_compact() { 80. + 12. } else { 106. + 12. };
    }
    if !d.get_decides().is_empty() {
        height -= 30.;
    }
    if !d.get_has_coolant() {
        height -= 30.;
    }
    if w.global::<WhoseData>().get_is_needed() {
        height -= toolbar;
    }
    if w.global::<System>().get_contrast() {
        height -= 2.;
    }
    height.max(if density.get_compact() { 170. } else { 210. })
}

fn point_controls(d: &CoolingData, curve: &CurveData, enabled: bool) -> Node {
    if curve.get_read_only() || d.get_is_built_in() {
        return row(vec![
            note("This profile is built in. Make a copy to change it."),
            spacer(),
            button("Make a copy", enabled, command(d, CoolingData::invoke_copy)),
        ]);
    }
    if !curve.get_has_point() {
        let hint = curve.get_hint();
        return custom(move |_, _| {
            div()
                .id("point-hint")
                .role(Role::Label)
                .aria_label(hint.clone())
                .h(px(34.))
                .flex()
                .items_center()
                .child(hint.clone())
                .into_any_element()
        });
    }
    let degrees = curve.clone();
    let speed = curve.clone();
    let remove = curve.clone();
    row_gap(
        vec![
            label("At"),
            inline_number("At this temperature", curve.get_point_degrees(), enabled, move |v| degrees.invoke_set_degrees(v)),
            label(d.get_runs_at()),
            inline_number(d.get_runs_at(), curve.get_point_percent(), enabled, move |v| speed.invoke_set_percent(v)),
            button("Remove point", enabled && curve.get_can_remove(), move || remove.invoke_remove()),
            spacer(),
            note(curve.get_point_title()),
        ],
        9.,
    )
}

fn calibration(w: &MainWindow, d: &CoolingData, enabled: bool) -> Node {
    let w = w.clone();
    let d = d.clone();
    let c = Colors::new(&w.global::<System>(), true);
    custom(move |window, cx| {
        let running = d.get_calibrating_fan();
        let state = window.use_keyed_state("cooling-calibration", cx, |_, _| !running.is_empty());
        let expanded = *state.read(cx);
        let mut header = vec![heading("Fan calibration")];
        if running.is_empty() {
            header.push(note(d.get_calibration_note()));
        } else {
            let d = d.clone();
            header.push(note("Measuring fan speeds. Your cooling profile stays active."));
            header.push(button("Stop test", true, move || d.invoke_calibrate_fan(String::new())));
        }
        header.push(spacer());
        header.push(custom(move |_, _| {
            let state = state.clone();
            div()
                .id("cooling-calibration-details")
                .role(Role::Button)
                .aria_label("Fan calibration details")
                .aria_expanded(expanded)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .rounded(px(17.))
                .text_size(px(14.))
                .text_color(c.ink)
                .px(px(13.))
                .py(px(6.))
                .border_1()
                .border_color(c.rule)
                .hover(move |s| s.border_color(c.live))
                .focus_visible(move |s| s.border_color(c.focus))
                .on_click(move |_, _, cx| {
                    state.update(cx, |open, cx| {
                        *open = !*open;
                        cx.notify();
                    })
                })
                .child(if expanded { "Hide details" } else { "Details" })
                .into_any_element()
        }));
        let mut body = vec![row(header)];
        if expanded {
            for fan in d.get_fan_responses().iter() {
                let d = d.clone();
                let caption = if fan.id == running { "Measuring" } else { "Measure" };
                let can_measure = enabled && fan.can_measure && running.is_empty();
                let mut detail = vec![label(fan.name), label(fan.measured)];
                if !fan.estimate.is_empty() {
                    detail.push(note(fan.estimate));
                }
                detail.push(spacer());
                detail.push(button(caption, can_measure, move || d.invoke_calibrate_fan(fan.id.clone())));
                body.push(row(detail));
            }
            body.push(note("Use a curve or fixed percentage to measure one fan at a time. Readings expire after 30 minutes. The lowest measured speed may be above the stall point."));
            body.push(row(vec![button("Clear readings", true, command(&d, CoolingData::invoke_reset_calibration))]));
        }
        window.with_id("fan-calibration", |window| render(card("", body), &w, window, cx))
    })
}
