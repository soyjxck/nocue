// SPDX-License-Identifier: GPL-3.0-or-later
//! The lights on the stage, their effects, and the colour picker shared with Screen and Devices.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, CursorStyle, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Role, canvas, div, fill,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, size,
};

use super::kit::*;
use crate::*;

/// Keep the preview and the effect grid on the same page, even as the
/// number of columns changes. The sidebar and the page share an outer edge.
pub(super) fn room(w: &MainWindow) -> (f32, f32) {
    let (width, height) = w.get_size();
    let density = w.global::<Density>();
    let inset = if density.get_wide() {
        156.
    } else if density.get_compact() {
        106.
    } else {
        126.
    };
    let mut height = height - 2. * super::edge(&density);
    if w.global::<WhoseData>().get_is_needed() {
        height -= 46.;
    }
    if !w.global::<ShellData>().get_notice().is_empty() {
        height -= 42.;
    }
    (width - inset, height)
}

struct EffectGrid {
    columns: u16,
    pill: f32,
    gap: f32,
    split_toolbar: bool,
}

impl EffectGrid {
    fn new(w: &MainWindow) -> Self {
        let density = w.global::<Density>();
        let d = w.global::<LightingData>();
        let inner = room(w).0 - 40.;
        // The device picker and follow/identify actions can take up most of
        // the first line. Keep the palette, speed and direction together.
        let actions = d.get_can_follow() || d.get_has_light();
        let devices = d.get_devices().items.row_count() > 0;
        let settings = d.get_has_colors() || d.get_has_speed() || d.get_has_direction() || d.get_is_temperature();
        let split_toolbar = settings
            && ((actions && inner < if devices { 910. } else { 720. })
                || (devices && inner < 675.)
                || (d.get_is_temperature() && inner < 690.));
        let (pitch, pill, gap) = if density.get_compact() {
            if split_toolbar { (134., 22., 2.) } else { (134., 24., 3.) }
        } else if density.get_wide() {
            (178., 38., 8.)
        } else {
            (154., 33., 6.)
        };
        let columns = ((inner + gap) / pitch).floor().max(1.) as u16;
        Self { columns, pill, gap, split_toolbar }
    }
}

pub(super) fn stage_height(w: &MainWindow) -> f32 {
    let d = w.global::<LightingData>();
    let compact = w.global::<Density>().get_compact();
    let grid = EffectGrid::new(w);
    let rows = d.get_effects().row_count().div_ceil(usize::from(grid.columns));
    let tiles = rows as f32 * (grid.pill + grid.gap) - grid.gap;
    // Header, dock padding, toolbar, then the gap above the grid. Only
    // full-size windows have a caption between the picture and the dock.
    let chrome = 34. + 32. + 34. + 12. + if compact { 2. * 6. } else { 3. * 9. + 16. };
    let color_limit_note = if d.get_colors_note().is_empty() { 0. } else { 30. };
    let second_row = if grid.split_toolbar { 34. + 8. } else { 0. };
    (room(w).1 - chrome - tiles - color_limit_note - second_row - 1.).max(if compact { 100. } else { 150. })
}

pub(super) fn page_title(w: &MainWindow, title: &'static str) -> Node {
    let ink = tint(w.global::<Theme>().get_ink());
    let compact = w.global::<Density>().get_compact();
    custom(move |_, _| {
        div()
            .id("page-title")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(title)
            .pl(px(4.))
            .text_size(px(if compact { 20. } else { 24. }))
            .line_height(px(34.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(title)
            .into_any_element()
    })
}

pub(super) fn header(w: &MainWindow, title: &'static str, usable: bool, brightness: Node, undo: Node, power: Node) -> Node {
    let colors = Colors::new(&w.global::<System>());
    let sun = custom(move |_, _| super::symbol_for("sun", if usable { colors.soft } else { colors.disabled }, 18.).into_any_element());
    row_gap(
        vec![page_title(w, title), spacer(), row_gap(vec![sun, brightness], 10.), undo, power],
        if w.global::<Density>().get_compact() { 10. } else { 16. },
    )
}

pub(super) fn page(w: &MainWindow) -> Node {
    let d = w.global::<LightingData>();
    let enabled = w.global::<ShellData>().get_can_change();
    let usable = enabled && d.get_is_on();
    let power = d.clone();
    let brightness = d.clone();
    let undo = d.clone();
    let compact = w.global::<Density>().get_compact();
    let mut body = vec![header(
        w,
        "Lighting",
        usable,
        inline_slider(
            "Brightness of all lights (%)",
            d.get_brightness(),
            0,
            100,
            if compact { 104. } else { 144. },
            true,
            usable,
            move |value| brightness.invoke_set_brightness(value),
        ),
        icon_button("Undo", "undo", d.get_can_undo(), move || undo.invoke_undo()),
        mini_switch("Lights", d.get_is_on(), enabled, move |on| power.invoke_set_on(on)),
    )];
    if !d.get_has_lights() {
        body.push(note(d.get_no_lights()));
        return col(body);
    }

    body.push(super::home::stage(w));
    if !compact {
        let text = d.get_note();
        let soft = Colors::new(&w.global::<System>()).soft;
        body.push(custom(move |_, _| {
            div()
                .id("lighting-note")
                .role(Role::Label)
                .aria_label(text.clone())
                .w_full()
                .truncate()
                .text_center()
                .text_size(px(13.))
                .line_height(px(16.))
                .text_color(soft)
                .child(text.clone())
                .into_any_element()
        }));
    }
    let mut controls = Vec::new();
    if d.get_is_temperature() {
        let sensor = d.clone();
        let cold = d.clone();
        let hot = d.clone();
        controls.push(inline_choices("Temperature to show", d.get_sensors(), 176., usable, move |id| sensor.invoke_choose_sensor(id)));
        controls.push(note("from"));
        controls.push(inline_number("Cold, first colour", d.get_cold(), usable, move |value| cold.invoke_set_cold(value)));
        controls.push(note("to"));
        controls.push(inline_number("Hot, last colour", d.get_hot(), usable, move |value| hot.invoke_set_hot(value)));
    }
    if d.get_has_colors() {
        effect_colors(w, &d, usable, &mut controls);
    }
    if d.get_has_speed() {
        let speed = d.clone();
        controls.push(row_gap(
            vec![
                note("Speed"),
                inline_slider("Speed", d.get_speed(), 0, 100, if compact { 84. } else { 104. }, false, usable, move |value| {
                    speed.invoke_set_speed(value)
                }),
            ],
            9.,
        ));
    }
    if d.get_has_direction() {
        let direction = d.clone();
        controls.push(icon_toggle("Run backwards", "reverse", d.get_is_backwards(), usable, move |on| direction.invoke_set_backwards(on)));
    }
    let target = target(&d, usable, compact);
    let toolbar = if EffectGrid::new(w).split_toolbar {
        col_gap(vec![target, row_gap(controls, 8.)], 8.)
    } else {
        let mut fields = vec![target, spacer()];
        fields.extend(controls);
        row_gap(fields, 8.)
    };
    let mut dock = vec![toolbar, effects(w, &d, usable)];
    if !d.get_colors_note().is_empty() {
        dock.push(note(d.get_colors_note()));
    }
    body.push(card("", dock));
    col_gap(body, if compact { 6. } else { 9. })
}

pub(super) fn pills(options: Choices, enabled: bool, choose: impl Fn(String) + 'static) -> Vec<Node> {
    let current = usize::try_from(options.current).ok();
    let choose = Rc::new(choose);
    options
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let choose = choose.clone();
            tab(item.name, current == Some(i), enabled, move || choose(item.id.clone()))
        })
        .collect()
}

fn target(d: &LightingData, enabled: bool, compact: bool) -> Node {
    let select = d.clone();
    let mut parts = pills(d.get_targets(), enabled, move |id| select.invoke_choose_part(id));
    let devices = d.get_devices();
    if devices.items.row_count() > 0 {
        let d = d.clone();
        parts.push(inline_choices("Device", devices, if compact { 150. } else { 190. }, enabled, move |id| d.invoke_choose_part(id)));
    }
    if d.get_can_follow() {
        let d = d.clone();
        parts.push(button(d.get_follow_label(), enabled, move || d.invoke_follow_others()));
    }
    if d.get_has_light() {
        let d = d.clone();
        parts.push(button(d.get_identify_label(), enabled && d.get_can_identify(), move || d.invoke_identify()));
    }
    row(parts)
}

fn effects(w: &MainWindow, d: &LightingData, enabled: bool) -> Node {
    let items = d.get_effects().iter().map(|effect| Sample { id: effect.id, name: effect.name, image: effect.sample }).collect();
    let d = d.clone();
    samples(w, Gallery::Effects, items, d.get_effect(), enabled, move |id| d.invoke_choose_effect(id))
}

pub(super) struct Sample {
    pub id: String,
    pub name: String,
    pub image: Image,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Gallery {
    Effects,
    Faces,
    Pictures,
}

fn tint(c: Color) -> gpui::Rgba {
    rgb(u32::from_be_bytes([0, c.red(), c.green(), c.blue()]))
}

/// One tab stop per group. Move the focus without changing the device until the user clicks or presses Enter or Space.
pub(super) fn samples(
    w: &MainWindow,
    group: Gallery,
    items: Vec<Sample>,
    current: i32,
    enabled: bool,
    choose: impl Fn(String) + 'static,
) -> Node {
    let compact = w.global::<Density>().get_compact();
    let effects = group == Gallery::Effects;
    let (name, image_size) = match group {
        Gallery::Effects => ("Effect", if compact { 18. } else { 20. }),
        Gallery::Faces => ("What the screen shows", if compact { 48. } else { 64. }),
        Gallery::Pictures => ("Pictures", if compact { 66. } else { 78. }),
    };
    let grid = EffectGrid::new(w);
    let colors = Colors::new(&w.global::<System>());
    let hover = w.global::<LightingData>();
    let choose = Rc::new(choose);
    let selected = usize::try_from(current).ok().filter(|i| *i < items.len());
    custom(move |window, cx| {
        let columns = Rc::new(Cell::new(1));
        let layout = columns.clone();
        let mut group_view = div()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(first) = bounds.first() {
                    layout.set(bounds.iter().take_while(|b| b.origin.y == first.origin.y).count());
                }
            })
            .id(name)
            .role(Role::RadioGroup)
            .aria_label(name)
            .when(effects && compact, |el| el.aria_description(hover.get_note()))
            .w_full()
            .min_w_0()
            .flex_none()
            .when(effects, |el| el.grid().grid_cols(grid.columns).gap(px(grid.gap)))
            .when(!effects, |el| el.flex().flex_wrap().gap(px(if compact { 4. } else { 10. })));
        let focus = Rc::new(
            (0..items.len())
                .map(|i| {
                    let handle = window.use_keyed_state((name, i), cx, |_, cx| cx.focus_handle());
                    handle.read(cx).clone().tab_stop(enabled && i == selected.unwrap_or(0))
                })
                .collect::<Vec<_>>(),
        );
        for (i, item) in items.iter().enumerate() {
            let active = selected == Some(i);
            let mut tile = div()
                .id((name, i))
                .role(Role::RadioButton)
                .aria_label(item.name.clone())
                .aria_toggled(if active { gpui::Toggled::True } else { gpui::Toggled::False })
                .aria_position_in_set(i.saturating_add(1))
                .aria_size_of_set(items.len())
                .aria_disabled(!enabled)
                .flex()
                .items_center()
                .min_w_0()
                .max_w(gpui::relative(1.0))
                .gap(px(if effects { 8. } else { 4. }))
                .text_size(px(if compact {
                    12.
                } else if effects {
                    14.
                } else {
                    13.
                }))
                .line_height(px(18.))
                .font_weight(if active { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::NORMAL })
                .when(effects, |el| {
                    el.h(px(grid.pill))
                        .rounded_full()
                        .px(px((grid.pill - image_size) / 2.))
                        .bg(if active { colors.accent } else { colors.button })
                        .text_color(if active { colors.on_accent } else { colors.ink })
                        .when(colors.contrast, |el| el.border_1().border_color(colors.ink))
                })
                .when(!effects, |el| {
                    el.flex_col()
                        .justify_center()
                        .rounded(px(10.))
                        .min_w(px(image_size + 16.))
                        .px(px(if compact { 2. } else { 5. }))
                        .text_color(if active { colors.text } else { colors.soft })
                        .when(group == Gallery::Pictures, |el| el.w(px(image_size + 26.)))
                })
                .when(!enabled, |el| el.opacity(0.5));
            if enabled && let Some(handle) = focus.get(i) {
                let id = item.id.clone();
                let choose = choose.clone();
                let columns = columns.clone();
                let focus = focus.clone();
                tile = tile
                    .track_focus(handle)
                    .cursor_pointer()
                    .hover(move |s| s.bg(if effects && active { colors.chosen_hover } else { colors.hover }))
                    .focus_visible(move |s| s.border_2().border_color(if effects && active { colors.on_accent } else { colors.focus }))
                    .on_click(move |_, _, _| choose(id.clone()))
                    .on_key_down(move |e, window, cx| {
                        if e.keystroke.modifiers.control || e.keystroke.modifiers.alt {
                            return;
                        }
                        let step = if group == Gallery::Faces { 1 } else { columns.get() };
                        let next = match e.keystroke.key.as_str() {
                            "left" => i.checked_sub(1),
                            "right" => i.checked_add(1),
                            "up" => i.checked_sub(step),
                            "down" => i.checked_add(step),
                            "home" => Some(0),
                            "end" => focus.len().checked_sub(1),
                            _ => return,
                        };
                        if let Some(next) = next.and_then(|j| focus.get(j)) {
                            window.focus(next, cx);
                            window.refresh();
                        }
                        cx.stop_propagation();
                    });
            }
            if group == Gallery::Effects
                && let Ok(index) = i32::try_from(i)
            {
                let hover = hover.clone();
                tile = tile.on_hover(move |over, _, _| {
                    // The next enter can arrive before the previous leave.
                    hover.invoke_hover_effect(if enabled && *over { index } else { -1 - index });
                });
            }
            let mut picture = div().size(px(image_size)).flex_none().rounded_full().overflow_hidden();
            if let Some(image) = item.image.render_image() {
                picture = picture.child(gpui::img(image).size_full().object_fit(gpui::ObjectFit::Contain));
            } else {
                picture = picture.bg(colors.button).flex().items_center().justify_center().child(super::symbol_for(
                    "picture",
                    colors.soft,
                    image_size * 0.4,
                ));
            }
            if !effects {
                picture = div()
                    .size(px(image_size + 10.))
                    .rounded_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |el| el.border(px(2.5)).border_color(colors.accent))
                    .child(picture);
            }
            group_view =
                group_view.child(tile.child(picture).child(div().min_w_0().max_w(gpui::relative(1.)).truncate().child(item.name.clone())));
        }
        group_view.into_any_element()
    })
}

fn effect_colors(w: &MainWindow, d: &LightingData, enabled: bool, controls: &mut Vec<Node>) {
    let list = d.get_colors();
    let selected = d.get_color();
    let mut fields = vec![];
    for (i, item) in list.iter().enumerate() {
        let Ok(i) = i32::try_from(i) else { break };
        let choose = d.clone();
        fields.push(well(w, item, i, selected, enabled, move |index| choose.invoke_choose_color(index), Some(d.clone())));
    }
    if d.get_can_add_color() {
        let d = d.clone();
        fields.push(icon_button("Add a colour", "add", enabled, move || d.invoke_add_color()));
    }
    controls.push(row_gap(fields, 3.));
}

/// The words for screen readers include the place, everyday name and code. Only screen colours need a visible label.
fn dot(
    id: impl Into<gpui::ElementId>,
    item: &Swatch,
    selected: bool,
    enabled: bool,
    ink: gpui::Rgba,
    dense: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(item.spoken.clone())
        .aria_disabled(!enabled)
        .aria_toggled(if selected { gpui::Toggled::True } else { gpui::Toggled::False })
        .flex()
        .flex_none()
        .items_center()
        .gap(px(if dense { 5. } else { 9. }))
        .p(px(1.))
        .rounded_full()
        .border_2()
        .border_color(if selected { ink } else { gpui::transparent_black().to_rgb() })
        .text_size(px(if dense { 13. } else { 14. }))
        .text_color(ink)
        .child(
            div()
                .size(px(if dense { 22. } else { 28. }))
                .rounded_full()
                .bg(tint(item.color))
                .border_1()
                .border_color(gpui::Rgba { a: 0.34, ..ink }),
        )
        .when(!item.label.is_empty(), |el| el.pr(px(3.)).child(item.label.clone()))
        .when(!enabled, |el| el.opacity(0.45))
        .when(enabled, |el| {
            el.focusable().tab_stop(true).cursor_pointer().hover(move |s| s.border_color(ink)).focus_visible(move |s| s.border_color(ink))
        })
}

/// Keep the picker beside its swatch without moving the live preview or the other controls.
pub(super) fn well(
    w: &MainWindow,
    item: Swatch,
    index: i32,
    current: i32,
    enabled: bool,
    choose: impl Fn(i32) + 'static,
    lighting: Option<LightingData>,
) -> Node {
    let w = w.clone();
    let ink = tint(w.global::<Theme>().get_ink());
    let selected = current == index;
    let dense = w.global::<Density>().get_compact() || w.get_size().0 < 930.;
    let choose = Rc::new(choose);
    custom(move |window, cx| {
        let pick = choose.clone();
        let chip = dot(format!("colour-{index}"), &item, selected, enabled, ink, dense)
            .aria_expanded(selected && enabled)
            .when_some(lighting.as_ref(), |el, d| el.aria_description(d.get_colors_title()))
            .when(enabled, |el| el.on_click(move |_, _, _| pick(if selected { -1 } else { index })));
        if !selected || !enabled {
            return chip.into_any_element();
        }

        let done = choose.clone();
        let mut actions = vec![button("Done", true, move || done(-1))];
        if let Some(d) = lighting.clone().filter(|d| d.get_can_add_color() || d.get_colors().row_count() > 1) {
            actions.push(button("Remove this colour", d.get_can_remove_color(), move || d.invoke_remove_color(index)));
        }
        let content = window
            .with_element_namespace(format!("picker-{index}"), |window| render(card("", vec![colors(&w), row(actions)]), &w, window, cx));
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let anchor = bounds.clone();
        let outside = choose.clone();
        // The input menu can extend beyond the picker. Listen below both
        // occluding layers, leaving ordinary page controls clickable.
        let viewport = window.viewport_size();
        let background = gpui::anchored().position(point(px(0.), px(0.))).child(
            div().w(viewport.width).h(viewport.height).on_any_mouse_down(move |event, _, _| {
                if !anchor.get().contains(&event.position) {
                    outside(-1);
                }
            }),
        );
        let popup = div()
            .id("colour-picker")
            .role(Role::Dialog)
            .aria_label("Choose a colour")
            .w(px(394.))
            .max_h(window.viewport_size().height - px(16.))
            .overflow_y_scroll()
            .occlude()
            .rounded(px(21.))
            .shadow_lg()
            .child(content);
        let (from, to) = if lighting.is_some() {
            (gpui::Anchor::TopRight, gpui::Anchor::BottomRight)
        } else {
            (gpui::Anchor::TopLeft, gpui::Anchor::BottomLeft)
        };
        let panel = gpui::anchored()
            .anchor(from)
            .attach(Bounds::new(point(px(0.), px(0.)), size(px(32.), px(32.))), to)
            .position_mode(gpui::AnchoredPositionMode::Local)
            .offset(point(px(0.), px(6.)))
            .snap_to_window_with_margin(px(8.))
            .child(popup);
        let escape = choose.clone();
        div()
            .relative()
            .on_children_prepainted(move |children, _, _| {
                if let Some(chip) = children.first() {
                    bounds.set(*chip);
                }
            })
            .on_key_down(move |e, _, cx| {
                if e.keystroke.key == "escape" {
                    escape(-1);
                    cx.stop_propagation();
                }
            })
            .child(chip)
            .child(gpui::deferred(background).priority(1))
            .child(gpui::deferred(panel).priority(2))
            .into_any_element()
    })
}

pub(super) fn colors(w: &MainWindow) -> Node {
    let d = w.global::<ColorData>();
    let enabled = w.global::<ShellData>().get_can_change();
    let ink = tint(w.global::<Theme>().get_ink());
    let now = d.get_now();
    let presets = d
        .get_presets()
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let index = i32::try_from(i).ok()?;
            let d = d.clone();
            let selected = p.color == now;
            Some(custom(move |_, _| {
                let d = d.clone();
                dot(("preset", i), &p, selected, enabled, ink, true)
                    .when(enabled, |el| el.on_click(move |_, _, _| d.invoke_preset(index)))
                    .into_any_element()
            }))
        })
        .collect();
    col(vec![
        row(presets),
        picker_track(&d, Track::Square, enabled, ink),
        picker_track(&d, Track::Hue, enabled, ink),
        row(vec![
            input("Colour code (#RRGGBB)", d.get_code(), enabled, {
                let d = d.clone();
                move |code| d.invoke_set_code(code)
            }),
            note(format!("Hue {:.0}° · {}", hue_degrees(&d), d.get_spoken())),
        ]),
    ])
}

#[derive(Clone, Copy)]
enum Track {
    Square,
    Hue,
}

fn hue_degrees(d: &ColorData) -> f32 {
    (d.get_hue() * 360.0).round().clamp(0.0, 359.0)
}

fn set_hue(d: &ColorData, degrees: f32) {
    let next = ((degrees * 0.5).round() * 2.0).clamp(0.0, 359.0);
    if next != hue_degrees(d) {
        d.invoke_set_hue(next / 360.0);
    }
}

impl Track {
    fn follow(self, d: &ColorData, bounds: Bounds<Pixels>, at: Point<Pixels>) {
        let x = ((at.x - bounds.origin.x) / bounds.size.width.max(px(1.0))).clamp(0.0, 1.0);
        match self {
            Self::Square => {
                let y = ((at.y - bounds.origin.y) / bounds.size.height.max(px(1.0))).clamp(0.0, 1.0);
                d.invoke_set_square(x, 1.0 - y);
            }
            Self::Hue => set_hue(d, x * 359.0),
        }
    }

    fn key(self, d: &ColorData, key: &str, shift: bool) -> bool {
        match self {
            Self::Square => {
                let step = if shift { 0.1 } else { 0.02 };
                let (dx, dy) = match key {
                    "left" => (-step, 0.0),
                    "right" => (step, 0.0),
                    "down" => (0.0, -step),
                    "up" => (0.0, step),
                    _ => return false,
                };
                d.invoke_set_square((d.get_strength() + dx).clamp(0.0, 1.0), (d.get_brightness() + dy).clamp(0.0, 1.0));
            }
            Self::Hue => {
                let hue = hue_degrees(d);
                let next = match key {
                    "left" | "down" => hue - 2.0,
                    "right" | "up" => hue + 2.0,
                    "pagedown" => hue - 20.0,
                    "pageup" => hue + 20.0,
                    "home" => 0.0,
                    "end" => 359.0,
                    _ => return false,
                };
                set_hue(d, next);
            }
        }
        true
    }

    fn paint(self, d: &ColorData, b: Bounds<Pixels>, window: &mut gpui::Window) {
        let pure = tint(d.get_pure_hue());
        let gradient = |angle, from, to| linear_gradient(angle, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0));
        let (x, y, color) = match self {
            Self::Square => {
                let white = gradient(90.0, rgb(0xffffff), pure);
                let black = gradient(180.0, gpui::rgba(0), rgb(0));
                window.paint_quad(fill(b, white).corner_radii(px(9.0)));
                window.paint_quad(fill(b, black).corner_radii(px(9.0)));
                (d.get_strength(), 1.0 - d.get_brightness(), tint(d.get_now()))
            }
            Self::Hue => {
                // GPUI gradients have two stops. Each sixth of the spectrum is linear in sRGB.
                let stops = [0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000];
                let width = b.size.width * (1.0 / 6.0);
                for (i, &[from, to]) in stops.array_windows::<2>().enumerate() {
                    let band = Bounds::new(point(b.origin.x + width * i, b.origin.y), size(width, b.size.height));
                    window.paint_quad(fill(band, gradient(90.0, rgb(from), rgb(to))));
                }
                (hue_degrees(d) / 359.0, 0.5, pure)
            }
        };
        let center = b.origin + point(b.size.width * x, b.size.height * y);
        let dot = Bounds::new(center - point(px(10.0), px(10.0)), size(px(20.0), px(20.0)));
        window.paint_quad(fill(dot, rgb(0)).corner_radii(px(10.0)));
        window.paint_quad(fill(dot.inset(px(1.0)), color).corner_radii(px(9.0)).border_widths(px(3.0)).border_color(rgb(0xffffff)));
    }
}

fn picker_track(d: &ColorData, track: Track, enabled: bool, ink: gpui::Rgba) -> Node {
    let d = d.clone();
    custom(move |window, cx| {
        let (id, name, value, height) = match track {
            Track::Square => ("colour-square", "Strength and brightness", d.get_spoken(), 132.0),
            Track::Hue => ("colour-hue", "Hue", format!("{:.0}°", hue_degrees(&d)), 14.0),
        };
        let held = window.use_keyed_state((id, 0_usize), cx, |_, _| Cell::new(false));
        let focus = window.use_keyed_state((id, 1_usize), cx, |window, cx| {
            let handle = cx.focus_handle().tab_stop(true);
            if enabled && matches!(track, Track::Square) {
                let square = handle.clone();
                window.defer(cx, move |window, cx| window.focus(&square, cx));
            }
            handle
        });
        let data = d.clone();
        let area = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds, hit, window, cx| {
                track.paint(&data, bounds, window);
                if !enabled {
                    held.read(cx).set(false);
                    return;
                }
                // Keep following a drag past the edge, but only if it started on this control.
                let down = held.clone();
                let pick = data.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase.bubble() && e.button == MouseButton::Left && hit.is_hovered(window) {
                        down.read(cx).set(true);
                        track.follow(&pick, bounds, e.position);
                    }
                });
                let moving = held.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() && moving.read(cx).get() {
                        if e.dragging() {
                            track.follow(&data, bounds, e.position);
                        } else {
                            moving.read(cx).set(false);
                        }
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && e.button == MouseButton::Left {
                        held.read(cx).set(false);
                    }
                });
            },
        )
        .w_full()
        .h(px(height));
        let keys = d.clone();
        div()
            .id(id)
            .role(Role::Slider)
            .aria_label(name)
            .aria_value(value)
            .aria_disabled(!enabled)
            .when(matches!(track, Track::Hue), |el| {
                el.aria_numeric_value(f64::from(hue_degrees(&d)))
                    .aria_min_numeric_value(0.)
                    .aria_max_numeric_value(359.)
                    .aria_numeric_value_step(2.)
                    .when(enabled, |el| {
                        let up = d.clone();
                        let down = d.clone();
                        el.on_a11y_action(gpui::AccessibleAction::Increment, move |_, _, _| set_hue(&up, hue_degrees(&up) + 2.))
                            .on_a11y_action(gpui::AccessibleAction::Decrement, move |_, _, _| set_hue(&down, hue_degrees(&down) - 2.))
                    })
            })
            .w_full()
            .max_w(px(460.0))
            .flex_none()
            .p(px(10.0))
            .rounded_lg()
            .border_2()
            .border_color(gpui::transparent_black())
            .when(enabled, |el| {
                el.track_focus(focus.read(cx)).focus_visible(|s| s.border_color(ink)).cursor(CursorStyle::Crosshair).on_key_down(
                    move |e, _, cx| {
                        if track.key(&keys, e.keystroke.key.as_str(), e.keystroke.modifiers.shift) {
                            cx.stop_propagation();
                        }
                    },
                )
            })
            .child(area)
            .into_any_element()
    })
}
