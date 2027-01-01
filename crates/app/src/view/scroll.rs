// SPDX-License-Identifier: GPL-3.0-or-later
//! A thin page scrollbar in the outside margin. The scroll handle belongs
//! to the content, so wheel, keyboard focus and dragging share one offset.
use gpui::{
    Bounds, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Rgba, ScrollHandle, canvas, fill, point,
    prelude::*, px, size,
};
use std::{cell::Cell, rc::Rc};

pub(super) fn bar(scroll: ScrollHandle, drag: Rc<Cell<Option<f32>>>, ink: Rgba, contrast: bool) -> impl IntoElement {
    canvas(
        |bounds, win, _| win.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |track, hit, win, _| {
            let extent = f32::from(scroll.max_offset().y);
            let height = f32::from(track.size.height);
            if extent <= 0. || height <= 28. {
                drag.set(None);
                return;
            }
            let view = f32::from(scroll.bounds().size.height);
            let length = (height * view / (view + extent)).clamp(28., height);
            let travel = height - length;
            if travel <= 0. {
                return;
            }
            let top = f32::from(track.top()) - f32::from(scroll.offset().y) / extent * travel;
            let hovered = hit.is_hovered(win);
            let active = hovered || drag.get().is_some();
            let width = if active { 5. } else { 2.5 };
            let thumb = Bounds::new(point(track.center().x - px(width / 2.), px(top)), size(px(width), px(length)));
            win.paint_quad(fill(thumb, if active || contrast { ink } else { ink.opacity(0.6) }));
            let seek = move |y: Pixels, grab: f32, win: &mut gpui::Window| {
                let t = ((f32::from(y - track.top()) - grab) / travel).clamp(0., 1.);
                scroll.set_offset(point(px(0.), px(-t * extent)));
                win.refresh();
            };
            let moving = drag.clone();
            let jump = seek.clone();
            win.on_mouse_event(move |e: &MouseDownEvent, phase, win, cx| {
                if !phase.bubble() || e.button != MouseButton::Left || !hit.is_hovered(win) {
                    return;
                }
                let y = f32::from(e.position.y) - top;
                let grab = if (0.0..=length).contains(&y) { y } else { length / 2. };
                moving.set(Some(grab));
                jump(e.position.y, grab, win);
                win.prevent_default();
                cx.stop_propagation();
            });
            let moving = drag.clone();
            win.on_mouse_event(move |e: &MouseMoveEvent, phase, win, cx| {
                if !phase.bubble() {
                    return;
                }
                if let Some(grab) = moving.get() {
                    if e.pressed_button == Some(MouseButton::Left) {
                        seek(e.position.y, grab, win);
                        cx.stop_propagation();
                    } else {
                        moving.set(None);
                        win.refresh();
                    }
                } else if track.contains(&e.position) != hovered {
                    win.refresh();
                }
            });
            win.on_mouse_event(move |e: &MouseUpEvent, phase, win, cx| {
                if phase.bubble() && e.button == MouseButton::Left && drag.take().is_some() {
                    win.refresh();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .right_0()
    .top(px(4.))
    .bottom(px(4.))
    .w(px(9.))
}
