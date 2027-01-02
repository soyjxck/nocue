// SPDX-License-Identifier: GPL-3.0-or-later
//! The service supplies formatted numbers. Keep the three numeric columns aligned across every device.

use gpui::{Div, FontFeatureTag, FontFeatures, FontWeight, Role, div, prelude::*, px};

use super::{
    home::{Palette, trace},
    kit::*,
};
use crate::*;

pub(super) fn page(w: &MainWindow) -> Node {
    let data = w.global::<SensorsData>();
    let nothing = data.get_nothing();
    if !nothing.is_empty() {
        let (name, mood) = if data.get_waiting() { ("Waiting", Mood::Busy) } else { ("Sensors", Mood::Notice) };
        return card("", vec![row(vec![badge(name, mood), note(nothing)])]);
    }

    let p = Palette::new(w);
    let (left, right) = (data.get_left(), data.get_right());
    let two = right.row_count() > 0;
    let table = custom(move |window, _| {
        let width = f32::from(window.viewport_size().width);
        let compact = width < if two { 1680. } else { 980. };
        let columns = if compact {
            Columns { edge: 14., side: 75., now: 92., gap: 8., height: 38. }
        } else {
            Columns { edge: 24., side: 86., now: 107., gap: 12., height: 42. }
        };
        let mut tables = div()
            .flex()
            .w_full()
            .flex_none()
            .gap(px(14.))
            .justify_center()
            .font_features(FontFeatures::new(FontFeatureTag::new(*b"tnum").map(|tag| (tag, 1))));
        for (side, groups) in [&left, &right].into_iter().enumerate().filter(|(_, groups)| groups.row_count() > 0) {
            let mut stack = div().id(("sensor-column", side)).flex().flex_col().flex_1().min_w_0().gap(px(12.));
            for (i, group) in groups.iter().enumerate() {
                stack = stack.child(columns.group(group, i, p));
            }
            tables = tables.child(stack.when(!two, |s| s.max_w(px(1100.))));
        }
        tables.into_any_element()
    });
    col(vec![row(vec![super::title(w, "Sensors"), spacer(), note("The last five minutes")]), table])
}

#[derive(Clone, Copy)]
struct Columns {
    edge: f32,
    side: f32,
    now: f32,
    gap: f32,
    height: f32,
}

impl Columns {
    fn group(self, group: SensorGroup, index: usize, p: Palette) -> impl IntoElement {
        let header = div()
            .flex()
            .items_center()
            .gap(px(self.gap))
            .h(px(36.))
            .text_color(p.soft)
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.ink)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(17.))
                    .child(group.name.clone()),
            )
            .child(cell("Lowest", self.side))
            .child(cell("Now", self.now))
            .child(cell("Highest", self.side));
        let mut dock = div()
            .id(("sensor-group", index))
            .role(Role::Group)
            .aria_label(group.name)
            .flex()
            .flex_col()
            .w_full()
            .flex_none()
            .rounded(px(24.))
            .when_some(p.glass, |el, g| g.pane(el))
            .when(p.glass.is_none(), |el| el.bg(p.dock))
            .px(px(self.edge))
            .pt(px(10.))
            .pb(px(6.))
            .when(p.contrast, |el| el.border_1().border_color(p.ink))
            .child(header);
        for (i, sensor) in group.rows.iter().enumerate() {
            let graph = trace::small(sensor.line, sensor.dot, p);
            let line = div()
                .id(("sensor", i))
                .role(Role::Group)
                .aria_label(sensor.spoken)
                .flex()
                .flex_none()
                .items_center()
                .h(px(self.height))
                .gap(px(self.gap))
                .border_t_1()
                .border_color(p.rule)
                .text_size(px(13.))
                .text_color(p.soft)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(sensor.name),
                )
                .child(div().flex_1().min_w_0().mr(px(5.)).h(px(self.height - 16.)).child(graph))
                .child(cell(sensor.lowest, self.side))
                .child(cell(sensor.value, self.now).text_size(px(15.)).text_color(p.ink).font_weight(FontWeight::SEMIBOLD))
                .child(cell(sensor.highest, self.side));
            dock = dock.child(line);
        }
        dock
    }
}

fn cell(text: impl Into<String>, width: f32) -> Div {
    div().w(px(width)).flex_none().text_right().truncate().child(text.into())
}
