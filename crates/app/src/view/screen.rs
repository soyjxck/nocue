// SPDX-License-Identifier: GPL-3.0-or-later
//! The live pump screen, the faces it can show and the picture library.

use std::cell::Cell;

use gpui::{Role, anchored, deferred, div, img, point, prelude::*, px, rgb};

use super::kit::*;
use super::lighting::{Gallery, Sample, header, page_title, pills, room, samples, well};
use crate::*;

pub(super) fn page(w: &MainWindow) -> Node {
    let d = w.global::<ScreenData>();
    let enabled = w.global::<ShellData>().get_can_change();
    let usable = enabled && d.get_is_on();
    let mut body = Vec::new();
    let compact = w.global::<Density>().get_compact();
    if d.get_has_screen() {
        let power = d.clone();
        let brightness = d.clone();
        let undo = d.clone();
        body.push(header(
            w,
            "Screen",
            usable,
            inline_slider(
                "Screen brightness (%)",
                d.get_brightness(),
                0,
                100,
                if compact { 104. } else { 144. },
                true,
                usable,
                move |value| brightness.invoke_set_brightness(value),
            ),
            icon_button("Undo", "undo", d.get_can_undo(), move || undo.invoke_undo()),
            mini_switch("Pump screen", d.get_is_on(), enabled, move |on| power.invoke_set_on(on)),
        ));
    } else {
        body.push(page_title(w, "Screen"));
    }
    // Keep the target available when the currently selected screen is off or disconnected.
    if d.get_is_many() {
        let select = d.clone();
        let targets = d.get_targets();
        let limit = if compact { 3 } else { 4 };
        let mut target = if targets.items.row_count() > limit {
            vec![choices("Which screen to change", targets, enabled, move |id| select.invoke_choose_target(id))]
        } else {
            pills(targets, enabled, move |id| select.invoke_choose_target(id))
        };
        if d.get_can_follow() {
            let follow = d.clone();
            target.push(button("Same as the others", enabled, move || follow.invoke_follow_others()));
        }
        target.push(note(d.get_note()));
        body.push(row(target));
    }
    if d.get_has_screen() {
        body.push(preview_and_settings(w, &d, usable));
    } else {
        body.push(note(d.get_no_screen()));
    }
    if d.get_is_drop_target() {
        body.push(drop_prompt(w));
    }
    col_gap(body, if compact { 8. } else { 12. })
}

fn preview_and_settings(w: &MainWindow, d: &ScreenData, enabled: bool) -> Node {
    let w = w.clone();
    let d = d.clone();
    custom(move |window, cx| {
        let density = w.global::<Density>();
        let compact = density.get_compact();
        let (width, height) = room(&w);
        let free = height - 34. - if compact { 8. } else { 12. } - if d.get_is_many() { 60. } else { 0. };
        let beside = if compact { 196. } else { ((width + super::edge(&density)) * 0.4).clamp(300., 760.) };
        let side = (beside - if compact { 14. } else { 56. }).min(free - 16.).max(150.).round();
        // The app renders the pump at the requested logical size and the current display scale.
        let previous = window.use_state(cx, |_, _| Cell::new((0.0_f32, 0.0_f32)));
        let size = (side, window.scale_factor());
        if previous.read(cx).replace(size) != size {
            let resized = d.clone();
            let shell = w.global::<ShellData>();
            window.defer(cx, move |window, _| {
                if shell.get_page() == Page::Screen {
                    resized.invoke_resized(side);
                    window.refresh();
                }
            });
        }
        let mut pump = div().id("pump-preview").role(Role::Image).aria_label(d.get_preview_text()).relative().size(px(side)).flex_none();
        if let Some(image) = d.get_preview().render_image() {
            pump = pump.child(img(image).size_full().object_fit(gpui::ObjectFit::Contain));
        }
        if !d.get_is_on() || d.get_is_loading() {
            let state = if d.get_is_on() { "Loading…" } else { "Off" };
            pump = pump.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0xb6babf))
                    .text_size(px(18.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(state),
            );
        }
        let panel = window.with_id("screen-settings", |window| render(settings(&w, &d, enabled), &w, window, cx));
        div()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .min_w_0()
            .min_h(px(free.max(side)))
            .flex_none()
            .child(div().w(px(beside)).flex_none().flex().justify_center().child(pump))
            .child(div().flex().flex_col().flex_1().min_w_0().max_w(px(960.)).child(panel))
            .into_any_element()
    })
}

fn line(w: &MainWindow, name: impl Into<String>, fields: Vec<Node>) -> Node {
    let name = name.into();
    let density = w.global::<Density>();
    let compact = density.get_compact();
    let width = if compact {
        56.
    } else if density.get_wide() {
        112.
    } else {
        96.
    };
    let soft = Colors::new(&w.global::<System>()).soft;
    let caption = custom(move |_, _| {
        div()
            .id(format!("caption-{name}"))
            .role(Role::Label)
            .aria_label(name.clone())
            .w(px(width))
            .flex_none()
            .text_color(soft)
            .text_size(px(if compact { 13. } else { 14. }))
            .child(name.clone())
            .into_any_element()
    });
    row_gap(vec![caption, row(fields)], if compact { 8. } else { 12. })
}

fn settings(w: &MainWindow, d: &ScreenData, enabled: bool) -> Node {
    let faces = d.get_faces();
    let images = d.get_face_pictures();
    let items = faces
        .items
        .iter()
        .enumerate()
        .map(|(i, face)| Sample { id: face.id, name: face.name, image: images.row_data(i).unwrap_or_default() })
        .collect();
    let choose = d.clone();
    let colors = Colors::new(&w.global::<System>());
    let rule = || custom(move |_, _| div().w_full().h(px(1.)).bg(colors.rule).into_any_element());
    let compact = w.global::<Density>().get_compact();
    let width = if compact { 220. } else { 260. };
    let mut body = vec![samples(w, Gallery::Faces, items, faces.current, enabled, move |id| choose.invoke_choose_face(id)), rule()];
    if d.get_is_picture() {
        pictures(w, d, enabled, &mut body);
        body.push(rule());
    }
    if d.get_has_first() {
        let selector = inline_choices(d.get_first_label(), d.get_first(), width, enabled, {
            let d = d.clone();
            move |id| d.invoke_choose_first(id)
        });
        body.push(line(w, d.get_first_label(), vec![selector]));
    }
    if d.get_has_second() {
        let d = d.clone();
        let selector = inline_choices("Bottom", d.get_second(), width, enabled, move |id| d.invoke_choose_second(id));
        body.push(line(w, "Bottom", vec![selector]));
    }
    if d.get_is_clock() {
        let d = d.clone();
        body.push(line(w, "Time", pills(d.get_clocks(), enabled, move |id| d.invoke_choose_clock(id))));
    }

    let selected = d.get_color();
    let mut fields = Vec::new();
    for (i, item) in d.get_colors().iter().enumerate() {
        let Ok(i) = i32::try_from(i) else { break };
        let d = d.clone();
        fields.push(well(w, item, i, selected, enabled, move |index| d.invoke_choose_color(index), None));
    }
    body.push(line(w, "Colours", fields));

    // Mounting orientation is common to all scenes.
    if !w.global::<WhoseData>().get_is_scene() {
        let d = d.clone();
        body.push(line(w, "Turned", pills(d.get_rotations(), enabled, move |id| d.invoke_choose_rotation(id))));
        body.push(note("Turn it for a pump that is mounted sideways or upside down."));
    }
    card("", vec![col_gap(body, if compact { 10. } else { 15. })])
}

fn pictures(w: &MainWindow, d: &ScreenData, enabled: bool, body: &mut Vec<Node>) {
    let library = d.get_pictures();
    if library.row_count() > 0 {
        let items = library
            .iter()
            .map(|picture| Sample {
                id: picture.id,
                name: if picture.is_animated { format!("GIF · {}", picture.name) } else { picture.name },
                image: if picture.has_thumbnail { picture.thumbnail } else { Image::default() },
            })
            .collect();
        let d = d.clone();
        body.push(samples(w, Gallery::Pictures, items, d.get_picture(), enabled, move |id| d.invoke_choose_picture(id)));
    }
    let nothing = d.get_nothing_chosen();
    if !nothing.is_empty() {
        body.push(row(vec![badge("Note", Mood::Notice), label(nothing)]));
    }
    let problem = d.get_picture_problem();
    if !problem.is_empty() {
        body.push(row(vec![badge("Picture unavailable", Mood::Warning), label(problem)]));
    }

    let add = d.clone();
    let mut actions = vec![primary(d.get_add_label(), enabled && d.get_can_add(), move || add.invoke_add())];
    if library.row_count() > 0 {
        let delete = d.clone();
        actions.push(button("Delete", enabled && d.get_can_delete(), move || delete.invoke_delete()));
    }
    actions.push(note("PNG, JPEG, WebP or GIF, up to 32 MB."));
    body.push(row(actions));
    let d = d.clone();
    body.push(toggle("Show a reading on top of the picture", d.get_has_reading(), enabled, move |on| d.invoke_set_reading(on)));
}

/// Stay in view even when a large picture library has been scrolled.
fn drop_prompt(w: &MainWindow) -> Node {
    let w = w.clone();
    custom(move |window, cx| {
        let center = window.viewport_size().center();
        let prompt = card("Drop it to show it on the pump", vec![note("PNG, JPEG, WebP or GIF, up to 32 MB.")]);
        let content = window.with_id("screen-drop", |window| render(prompt, &w, window, cx));
        let panel = div().w(px(340.)).shadow_lg().child(content);
        deferred(anchored().position(center - point(px(170.), px(50.))).snap_to_window().child(panel)).priority(4).into_any_element()
    })
}
