// SPDX-License-Identifier: GPL-3.0-or-later
//! The title bar and resize handles for Linux compositors that leave them to the client.

use super::{kit::Colors, symbol_for};
use crate::{MainWindow, SettingsData, System};
use gpui::{CursorStyle, Div, FontWeight, MouseButton, ResizeEdge, Role, Tiling, Window, div, prelude::*, px};

pub(super) const HEIGHT: f32 = 34.;

pub(super) fn decorate(body: impl IntoElement, main: &MainWindow, tiling: Tiling, window: &Window) -> Div {
    let c = Colors::new(&main.global::<System>());
    let controls = window.window_controls();
    let button = |label: &'static str, icon: &'static str| {
        div()
            .id(label)
            .role(Role::Button)
            .aria_label(label)
            .flex()
            .items_center()
            .justify_center()
            .w(px(40.))
            .h_full()
            .hover(move |s| s.bg(c.hover))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(symbol_for(icon, c.text, 18.))
    };
    let title = div()
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .pl(px(14.))
        .font_family("Host Grotesk")
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.text)
        .child("noCUE")
        .on_mouse_down(MouseButton::Left, move |event, window, _| {
            if event.click_count == 2 && controls.maximize {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
        .when(controls.window_menu, |el| el.on_mouse_down(MouseButton::Right, |event, window, _| window.show_window_menu(event.position)));
    let maximise = if window.is_maximized() { ("Restore", "copy") } else { ("Maximise", "maximise") };
    let settings = main.global::<SettingsData>();
    let bar = div()
        .flex()
        .flex_none()
        .h(px(HEIGHT))
        .w_full()
        .bg(c.panel)
        .child(title)
        .when(controls.minimize && window.is_minimizable(), |bar| {
            bar.child(button("Minimise", "minimise").on_click(|_, window, _| window.minimize_window()))
        })
        .when(controls.maximize && window.is_resizable(), |bar| {
            bar.child(button(maximise.0, maximise.1).on_click(|_, window, _| window.zoom_window()))
        })
        // Use the same guarded quit as the compositor's close request.
        .child(button("Close", "cross").on_click(move |_, _, _| settings.invoke_quit()));
    let frame = div().relative().size_full().flex().flex_col().child(bar).child(div().flex_1().min_h_0().w_full().child(body));
    if window.is_maximized() || !window.is_resizable() {
        return frame;
    }
    // Keep the corners above the edges and the edges above the page scrollbar.
    let handle = |edge, cursor| {
        div().absolute().occlude().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.start_window_resize(edge);
            cx.stop_propagation();
        })
    };
    let side = px(4.);
    let corner = px(8.);
    let Tiling { top, right, bottom, left } = tiling;
    use CursorStyle::{ResizeLeftRight, ResizeUpDown, ResizeUpLeftDownRight, ResizeUpRightDownLeft};
    use ResizeEdge::{Bottom, BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight};
    frame
        .when(!top, |f| f.child(handle(Top, ResizeUpDown).top_0().left_0().w_full().h(side)))
        .when(!bottom, |f| f.child(handle(Bottom, ResizeUpDown).bottom_0().left_0().w_full().h(side)))
        .when(!left, |f| f.child(handle(Left, ResizeLeftRight).left_0().top_0().h_full().w(side)))
        .when(!right, |f| f.child(handle(Right, ResizeLeftRight).right_0().top_0().h_full().w(side)))
        .when(!top && !left, |f| f.child(handle(TopLeft, ResizeUpLeftDownRight).top_0().left_0().size(corner)))
        .when(!top && !right, |f| f.child(handle(TopRight, ResizeUpRightDownLeft).top_0().right_0().size(corner)))
        .when(!bottom && !left, |f| f.child(handle(BottomLeft, ResizeUpRightDownLeft).bottom_0().left_0().size(corner)))
        .when(!bottom && !right, |f| f.child(handle(BottomRight, ResizeUpLeftDownRight).bottom_0().right_0().size(corner)))
}
