// SPDX-License-Identifier: GPL-3.0-or-later
//! Home in Liquid Glass. Size the hardware against exactly the space needed by
//! the measurements and the profile bar, including scenes and custom profiles.

use gpui::{Div, FontWeight, Role, ScrollHandle, div, prelude::*, px, relative};
use std::cell::Cell;

use super::{Glass, Options, Palette, rule, toggled, trace};
use crate::{
    HomeData, MainWindow, Mood, ShellData, Temperature,
    view::{
        kit::{Node, custom},
        page_width,
        symbols::stroke,
    },
};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    width: f32,
    compact: bool,
    pane: f32,
    gap: f32,
    pad: f32,
    pitch: f32,
}

impl Layout {
    pub(super) fn new(w: &MainWindow) -> Self {
        let width = page_width(w);
        let height = w.get_size().1;
        let compact = width < 700. || height < 580.;
        Self {
            width,
            compact,
            pane: if compact { 148. } else { (height * 0.32).clamp(185., 300.) },
            gap: if compact { 12. } else { 22. },
            pad: if compact { 8. } else { (height * 0.02).clamp(12., 20.) },
            pitch: if compact { 40. } else { (height * 0.065).clamp(44., 60.) },
        }
    }

    fn columns(self, count: usize) -> usize {
        // Keep the four factory profiles and one custom profile together.
        if count <= 5 { count.max(1) } else { ((self.width / 164.) as usize).clamp(2, 6) }
    }

    fn rows(self, count: usize) -> usize {
        count.div_ceil(self.columns(count)).min(2)
    }

    pub(super) fn height(self, home: &HomeData) -> f32 {
        let readings = home.get_temperatures().row_count() > 0;
        let count = home.get_profiles().items.row_count();
        let mut height = if readings { self.pane } else { 0. };
        if count > 0 {
            if readings {
                height += self.gap;
            }
            height += self.pitch * self.rows(count) as f32 + self.pad * 2.;
            if self.compact && !home.get_profile_of().is_empty() {
                height += 24.;
            }
        }
        height
    }
}

pub(super) fn dock(w: &MainWindow, p: Palette, glass: Glass) -> Node {
    let layout = Layout::new(w);
    let home = w.global::<HomeData>();
    let enabled = w.global::<ShellData>().get_can_change();
    let readings: Vec<_> = home.get_temperatures().iter().collect();
    let choices = home.get_profiles();
    let scene = home.get_profile_of();
    custom(move |window, cx| {
        let mut dock = div().flex().flex_col().w_full().min_w_0().flex_none().gap(px(layout.gap));
        if !readings.is_empty() {
            dock = dock.child(measurements(layout, &readings, p, glass));
        }
        let count = choices.items.row_count();
        if count == 0 {
            return dock.into_any_element();
        }
        let keys = Options::new("home-profile-focus", count, choices.current, window, cx);
        let state = window.use_keyed_state("glass-profile-scroll", cx, |_, _| (ScrollHandle::new(), Cell::new(None)));
        let (scroll, shown) = state.read(cx);
        let selected = usize::try_from(choices.current).ok().filter(|i| *i < count);
        let columns = layout.columns(count);
        if shown.replace(Some((selected, columns))) != Some((selected, columns))
            && let Some(i) = selected
        {
            scroll.scroll_to_item(i);
        }
        let mut list = div()
            .id("home-profiles")
            .role(Role::RadioGroup)
            .aria_label("Cooling profile")
            .flex()
            .min_w_0()
            .when(count > columns, |el| el.flex_wrap())
            .when(layout.compact, |el| el.w_full())
            .when(!layout.compact, |el| el.flex_1())
            .max_h(px(layout.pitch * layout.rows(count) as f32))
            .overflow_y_scroll()
            .track_scroll(scroll);
        for (i, choice) in choices.items.iter().enumerate() {
            let active = Some(i) == selected;
            let mut option = div()
                .id(("home-profile", i))
                .role(Role::RadioButton)
                .aria_toggled(toggled(active))
                .aria_disabled(!enabled)
                .aria_label(choice.name.clone())
                .aria_description(choice.detail.clone())
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .min_w_0()
                // A single strip uses equal flex shares. On a grid leave a fraction
                // of a pixel for rounding so a full row never loses its last cell.
                .when(count == columns, |el| el.flex_1())
                .when(count > columns, |el| el.flex_none().w(relative(0.999 / columns as f32)))
                .h(px(layout.pitch))
                .px(px(4.))
                .rounded_full()
                .border_2()
                .border_color(gpui::transparent_black())
                .text_size(px(if layout.compact {
                    13.
                } else if layout.width < 980. {
                    14.
                } else {
                    16.
                }))
                .text_color(p.ink)
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .when(active, |el| glass.selection(el).child(stroke("tick", glass.accent(), if layout.compact { 15. } else { 19. }, 2.5)))
                .when(!enabled, |el| el.opacity(0.62))
                .child(div().min_w_0().truncate().child(choice.name));
            if enabled {
                let data = home.clone();
                option = keys
                    .bind(option, i, Some(scroll.clone()))
                    .when(!active, |el| el.hover(move |s| s.bg(p.ink.opacity(0.08))))
                    .focus_visible(move |s| s.border_color(p.ink))
                    .on_click(move |_, _, _| data.invoke_choose_profile(choice.id.clone()));
            }
            list = list.child(option);
        }
        let mut strip = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_none()
            .items_center()
            .when(layout.compact, |el| el.flex_col())
            .rounded(px(if layout.compact { 18. } else { 24. }))
            .p(px(layout.pad));
        if !layout.compact || !scene.is_empty() {
            let label = if scene.is_empty() { "Cooling profile".into() } else { format!("Cooling in {scene}") };
            strip = strip.child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .gap(px(7.))
                    .when(!layout.compact, |el| {
                        el.px(px(10.)).mr(px(8.)).border_r_1().border_color(p.rule).max_w(relative(0.24)).h(px(layout.pitch * 0.7))
                    })
                    .when(layout.compact, |el| el.h(px(24.)).max_w_full())
                    .child(stroke("fan", p.soft, 21., 1.5))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(if layout.width > 980. { 16. } else { 14. }))
                            .child(label),
                    ),
            );
        }
        dock.child(glass.bar(strip.child(list))).into_any_element()
    })
}

fn measurements(layout: Layout, readings: &[Temperature], p: Palette, glass: Glass) -> Div {
    let compact = layout.compact;
    let pad = if compact { 14. } else { (layout.width * 0.03).clamp(19., 36.) };
    let mut panel =
        div().flex().flex_none().w_full().min_w_0().gap(px(pad)).h(px(layout.pane)).p(px(pad)).rounded(px(if compact { 19. } else { 26. }));
    for (i, tile) in readings.iter().enumerate() {
        if i > 0 {
            panel = panel.child(rule(true, p));
        }
        let coolant = tile.limit >= 0.;
        let large = layout.width >= 970. && !compact;
        let size = if compact {
            if coolant { 37. } else { 29. }
        } else if coolant {
            if large { 68. } else { 49. }
        } else if large {
            50.
        } else {
            39.
        };
        let size = if tile.value.len() > 4 { size * 0.82 } else { size };
        let tone = match tile.mood {
            Mood::Warning => p.warm,
            Mood::Critical => p.hot,
            _ => p.ink,
        };
        let mut value = div().flex().text_color(tone).text_size(px(size)).line_height(px(size * 1.12)).font_weight(FontWeight::SEMIBOLD);
        if coolant {
            value = value.child(tile.value.clone()).child(
                div().ml(px(4.)).mt(px(size * 0.10)).text_size(px(size * 0.35)).line_height(px(size * 0.45)).child(tile.unit.clone()),
            );
        } else {
            let unit = if tile.unit.is_empty() { "" } else { "°" };
            value = value.child(format!("{}{unit}", tile.value));
        }
        let text = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .when(coolant, |el| el.debug_selector(|| "coolant-readout".into()).max_w(relative(0.53)))
            .child(div().text_size(px(if large { 17. } else { 14. })).font_weight(FontWeight::SEMIBOLD).truncate().child(tile.name.clone()))
            .child(value)
            .child(
                div()
                    .truncate()
                    .text_color(if matches!(tile.mood, Mood::Warning | Mood::Critical) { tone } else { p.soft })
                    .text_size(px(if compact {
                        12.
                    } else if large {
                        15.
                    } else {
                        13.
                    }))
                    .line_height(px(if compact { 16. } else { 20. }))
                    .child(tile.spare.clone()),
            );
        // Keep the graph in its own column even at minimum size. The limit
        // label is anchored to the dashed line and can extend above the plot.
        let mut tile_view = div()
            .id(if coolant { "coolant".to_string() } else { format!("processor-{}", tile.name) })
            .role(Role::Group)
            .aria_label(tile.spoken.clone())
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(coolant, |el| el.flex_grow(2.6).gap(px(pad * 0.65)))
            .when(!coolant, |el| el.flex_col())
            .child(text);
        if coolant {
            let line = if tone == p.ink { glass.tint(0xe9e7ffff, 0x265aecff) } else { tone };
            let mut graph = div().flex().flex_col().flex_1().min_w_0().min_h_0().pr(px(6.)).pt(px(20.));
            if tile.has_line {
                graph = graph.child(div().flex_1().min_h_0().child(trace::main(tile, line, p))).child(
                    div()
                        .flex()
                        .justify_between()
                        .text_color(p.soft)
                        .text_size(px(if compact { 11. } else { 13. }))
                        .line_height(px(17.))
                        .child("5 minutes ago")
                        .child("Now"),
                );
            } else if tile.detail != tile.spare {
                graph = graph.child(div().text_color(p.soft).truncate().child(tile.detail.clone()));
            }
            tile_view = tile_view.child(graph);
        } else {
            let line = if tile.name == "CPU" { glass.tint(0x85ccffff, 0x2762e2ff) } else { glass.tint(0xff9acaff, 0x7437d7ff) };
            let mut chart = p;
            chart.soft = line;
            tile_view = tile_view.child(div().flex_1().min_h_0().pr(px(4.)).child(trace::small(tile.line.clone(), tile.dot, chart)));
        }
        panel = panel.child(tile_view);
    }
    glass.pane(panel)
}
