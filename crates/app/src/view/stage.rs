// SPDX-License-Identifier: GPL-3.0-or-later
//! The app lays out and lights the hardware. All layers share the same logical pixel origin.

use gpui::{
    App, BoxShadow, Div, FontWeight, ObjectFit, Rgba, Role, Window, canvas, div, img, point, prelude::*, px, rgb, transparent_black,
};
use std::cell::Cell;

use super::{Options, Palette, toggled, trace};
use crate::{
    DeviceLook, DevicesData, HomeData, LightingData, MainWindow, Page, ShellData, StageData, StageGroup, StagePart,
    view::kit::{Node, custom},
};

pub(super) fn stage(w: &MainWindow) -> Node {
    let w = w.clone();
    let p = Palette::new(&w);
    let data = w.global::<StageData>();
    let shell = w.global::<ShellData>();
    let page = shell.get_page();
    let shelf = page == Page::Devices && !w.global::<DevicesData>().get_is_open();
    custom(move |window, cx| {
        let viewport = window.viewport_size();
        let (width, height) = if p.glass.is_some() { w.get_size() } else { (f32::from(viewport.width), f32::from(viewport.height)) };
        let compact = super::compact_dock(width, height);
        let visible = match page {
            Page::Lighting => crate::view::lighting::stage_height(&w),
            Page::Devices if shelf => {
                let firmware = !w.global::<DevicesData>().get_firmware_title().is_empty();
                let header = crate::view::edge(&w.global::<crate::Density>()) * 2. + 46.;
                (height - header - if firmware { 104. } else { 0. }).max(150.)
            }
            Page::Devices => {
                if compact {
                    148.
                } else {
                    204.
                }
            }
            _ => {
                let home = w.global::<HomeData>();
                // Leave room for the sidebar margins, status and the gap under it.
                let mut reserve = if w.global::<crate::Density>().get_compact() { 66. } else { 78. };
                // A two-line alarm replaces the one-line headline. Shrink the
                // illustration first so readings and profile choices stay visible.
                let status = home.get_status();
                if matches!(status.mood, crate::Mood::Critical | crate::Mood::Warning) || !status.fix.is_empty() {
                    reserve += if compact { 84. } else { 76. };
                    if !status.fix.is_empty() {
                        reserve += 42.;
                    }
                }
                if p.contrast {
                    reserve += 2.;
                }
                if p.glass.is_some() {
                    let layout = super::dashboard::Layout::new(&w);
                    reserve += layout.height(&home) + if compact { 6. } else { 14. };
                } else if home.get_temperatures().row_count() != 0 {
                    reserve += if compact {
                        240.
                    } else if width >= 1560. {
                        268.
                    } else {
                        312.
                    };
                } else if home.get_profiles().items.row_count() != 0 {
                    reserve += if compact { 264. } else { 305. };
                }
                if home.get_chips().row_count() != 0 {
                    reserve += 46.;
                }
                if !shell.get_notice().is_empty() {
                    reserve += 42.;
                }
                let scenes = w.global::<crate::SceneData>();
                if scenes.get_has_any() && (w.global::<crate::Density>().get_compact() || scenes.get_scenes().row_count() > 5) {
                    reserve += 24.;
                }
                (height - reserve).clamp(if compact { 126. } else { 152. }, 580.)
            }
        };
        // A shelf can extend past the viewport. Its content height must never feed back into the tile layout.
        let groups = data.get_groups();
        let extent = if shelf { groups.iter().map(|g| g.y + g.height).fold(0., f32::max).max(1.) } else { visible };
        let last = window.use_keyed_state("stage-size", cx, |_, _| Cell::new(None::<(Page, f32, f32, f32)>));
        let measured = last.read(cx).get().map_or(width, |(_, width, _, _)| width);
        let (stage, current) = (data.clone(), shell.clone());
        let hoses = data.get_hoses();
        let mut root = div().relative().w_full().flex_none().min_w_0().h(px(extent)).overflow_hidden();
        if shelf {
            root = shelf_tiles(root, &w, p, window, cx);
        }
        root = root.child(
            canvas(
                move |bounds, window, cx| {
                    let width = f32::from(bounds.size.width);
                    let height = if shelf { visible } else { f32::from(bounds.size.height) };
                    let size = (page, width, height, window.scale_factor());
                    if width > 0. && height > 0. && last.read(cx).replace(Some(size)) != Some(size) {
                        // The callback can replace all the models. Wait until this frame has finished using them.
                        window.defer(cx, move |window, _| {
                            if current.get_page() == page {
                                stage.invoke_resized(width, height);
                                window.refresh();
                            }
                        });
                    }
                },
                move |bounds, (), window, _| {
                    for hose in hoses.iter() {
                        let mut draw = |offset, width, color: Rgba| {
                            let origin = point(bounds.left(), bounds.top() + px(offset));
                            if let Some(path) = trace::path(trace::stroke(width), &hose.path, origin, (1., 1.)) {
                                window.paint_path(path, color);
                            }
                        };
                        if p.contrast {
                            draw(0., hose.thick, p.soft);
                        } else {
                            draw(3., hose.thick * 1.3, rgb(0).opacity(if p.dark { 0.5 } else { 0.13 }));
                            draw(0., hose.thick, rgb(if p.dark { 0x1c1e22 } else { 0x2b2d31 }));
                            draw(-hose.thick * 0.2, hose.thick * 0.15, rgb(if p.dark { 0x434850 } else { 0x62666d }));
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
        for body in data.get_bodies().iter() {
            let shade = rgb(0).opacity(if p.dark { 0.5 } else { 0.13 });
            root = root.child(
                rect(body.x, body.y, body.width, body.height)
                    .rounded(px((body.height * 0.075).min(18.)))
                    .when(p.contrast, |el| el.bg(p.dock).border_1().border_color(p.ink))
                    .when(!p.contrast, |el| {
                        el.bg(rgb(if p.dark { 0x0f1113 } else { 0x383b40 }))
                            .shadow(vec![BoxShadow::new(px(0.), px(8.), shade.into()).blur_radius(px(22.))])
                    }),
            );
        }
        let parts = data.get_parts();
        for (part, image) in parts.iter().zip(data.get_pictures().iter()) {
            if let Some(image) = image.render_image() {
                root = root.child(
                    img(image)
                        .absolute()
                        .object_fit(ObjectFit::Fill)
                        .left(px(part.x))
                        .top(px(part.y))
                        .w(px(part.width))
                        .h(px(part.height))
                        .when(part.is_stuck, |el| el.opacity(0.45)),
                );
            }
        }
        if page == Page::Lighting {
            return lights(root, &w, p, (measured, extent), window, cx).into_any_element();
        }
        if !shelf {
            for part in parts.iter() {
                root = speed(root, &part, p);
            }
        }
        if page == Page::Home {
            for (i, group) in groups.iter().enumerate() {
                let home = w.global::<HomeData>();
                if !group.name.is_empty() {
                    root = root.child(caption(&group, window, p));
                }
                let height = group.height + if group.name.is_empty() { 12. } else { 32. };
                root = root.child(
                    rect(group.x - 10., group.y - 6., group.width + 20., height)
                        .id(("home-group", i))
                        .role(Role::Button)
                        .aria_label(group.spoken)
                        .cursor_pointer()
                        .tab_index(0)
                        .rounded(px(20.))
                        .border_2()
                        .border_color(transparent_black())
                        .hover(move |style| style.border_color(p.soft.opacity(0.72)))
                        .focus_visible(move |style| style.border_color(p.accent))
                        .on_click(move |_, _, _| home.invoke_open_group(group.key.clone())),
                );
            }
        }
        root.into_any_element()
    })
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(width.max(0.))).h(px(height.max(0.)))
}

fn outline(part: &StagePart, distance: f32) -> Div {
    let radius = if part.is_round { part.width / 2. } else { part.width.min(part.height) * 0.085 };
    rect(part.x - distance, part.y - distance, part.width + 2. * distance, part.height + 2. * distance).rounded(px(radius + distance))
}

fn tag(text: String, size: f32, ground: Rgba, ink: Rgba, p: Palette) -> Div {
    div()
        .flex_none()
        .max_w_full()
        .rounded_full()
        .bg(ground)
        .text_color(ink)
        .font_weight(FontWeight::SEMIBOLD)
        .px(px(size * 0.55))
        .text_size(px(size))
        .line_height(px(size * 1.55))
        .when(p.contrast, |el| el.border_1().border_color(ink))
        .truncate()
        .child(text)
}

fn speed(mut root: Div, part: &StagePart, p: Palette) -> Div {
    if part.is_stuck {
        root = root.child(outline(part, 5.).border(px(if part.is_pump { 4. } else { 3. })).border_color(p.hot));
    }
    if part.value.is_empty() || (!part.is_pump && part.width <= 50.) {
        return root;
    }
    let middle = part.x + part.width / 2.;
    let (bounds, label) = if part.is_pump {
        let y = part.y + part.height;
        if part.is_stuck {
            (rect(middle - 80., y - 20., 160., 32.), tag(part.value.clone(), 16., p.plate, p.on_plate, p))
        } else {
            (
                rect(middle - 75., y + 4., 150., 20.),
                div().text_size(px(14.)).text_color(p.ink).font_weight(FontWeight::MEDIUM).child(part.value.clone()),
            )
        }
    } else {
        let size = if part.width < 84. { 12. } else { (part.width * 0.115).round().clamp(14., 24.) };
        let bounds = rect(part.x, part.y, part.width, part.height);
        let text = if part.is_stuck && part.width < 100. { "0".to_owned() } else { part.value.clone() };
        let (ground, ink) = if part.is_stuck {
            (p.plate, p.on_plate)
        } else if p.contrast {
            (p.dock, p.ink)
        } else {
            (rgb(0x101215), rgb(0xffffff))
        };
        (bounds, tag(text, size, ground, ink, p))
    };
    root.child(bounds.flex().justify_center().items_center().child(label))
}

fn text_width(text: &str, size: f32, window: &Window) -> f32 {
    let text = text.replace(['\n', '\r'], " ");
    let mut style = window.text_style();
    style.font_family = "Host Grotesk".into();
    style.font_weight = FontWeight::SEMIBOLD;
    let run = style.to_run(text.len());
    f32::from(window.text_system().shape_line(text.into(), px(size), &[run], None).width)
}

fn caption(group: &StageGroup, window: &Window, p: Palette) -> Div {
    // Measure with the same font as the window. If space runs out, retain
    // the device name instead of cutting both the name and the reading.
    let name = text_width(&group.name, 13., window) + 8.;
    let both = name + 15. + text_width(&group.detail, 13., window);
    let detail = !group.detail.is_empty() && both <= group.words_width;
    let width = if detail { both } else { name.min(group.words_width) };
    let x = (group.middle - width / 2.).max(group.words_x).min(group.words_x + group.words_width - width);
    let mut line = rect(x, group.y + group.height + 5., width, 20.)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .text_size(px(13.))
        .child(div().min_w_0().truncate().text_color(p.ink).font_weight(FontWeight::SEMIBOLD).child(group.name.clone()));
    if detail {
        line = line.child(div().min_w_0().truncate().text_color(p.soft).child(group.detail.clone()));
    }
    line
}

fn lights(mut root: Div, w: &MainWindow, p: Palette, (width, height): (f32, f32), window: &mut Window, cx: &mut App) -> impl IntoElement {
    let data = w.global::<StageData>();
    let lighting = w.global::<LightingData>();
    let enabled = w.global::<ShellData>().get_can_change();
    let devices = lighting.get_shows_devices();
    let count = if devices { data.get_groups().row_count() } else { data.get_parts().row_count() };
    let selected = if devices { -1 } else { lighting.get_selected_part() };
    let key = if devices { "light-device-focus" } else { "light-part-focus" };
    let keys = Options::new(key, count, selected, window, cx);
    let label = if devices { "Devices with lights" } else { "Parts with lights" };
    if devices {
        for (i, group) in data.get_groups().iter().enumerate() {
            let mut words = div()
                .absolute()
                .bottom(px(5.))
                .left(px(group.words_x - group.x))
                .w(px(group.words_width))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .text_size(px(13.))
                .text_color(p.soft);
            if group.has_own_effect {
                words = words.child(div().size(px(8.)).flex_none().rounded_full().bg(p.accent));
            }
            words = words.child(div().min_w_0().truncate().child(group.name));
            let mut tile = rect(group.x, group.y, group.width, group.height)
                .id(("light-device", i))
                .role(Role::RadioButton)
                .aria_label(group.spoken)
                .aria_disabled(!enabled)
                .aria_toggled(toggled(false))
                .rounded(px(18.))
                .border_2()
                .border_color(transparent_black())
                .child(words);
            if enabled {
                let data = lighting.clone();
                tile = keys
                    .bind(tile, i, None)
                    .hover(move |s| s.border_color(p.soft))
                    .focus_visible(move |s| s.border_color(p.accent))
                    .on_click(move |_, _, _| data.invoke_choose_part(group.key.clone()));
            }
            root = root.child(tile);
        }
    } else {
        // Tags come after every hit target so a neighbouring strip can't cover the name.
        let hover = window.use_keyed_state("light-hover", cx, |_, _| Cell::new(None::<usize>));
        let mut tags = Vec::new();
        for (i, part) in data.get_parts().iter().enumerate() {
            let active = usize::try_from(selected) == Ok(i);
            let focused = enabled && window.last_input_was_keyboard() && keys.0.get(i).is_some_and(|h| h.is_focused(window));
            let hot = enabled && hover.read(cx).get() == Some(i);
            if active || focused || hot {
                let length = (text_width(&part.name, 14., window) + 21.).min(width);
                let x = (part.x + (part.width - length) / 2.).clamp(0., (width - length).max(0.));
                let y = (part.y + part.height - 12.).min(height - 25.).max(0.);
                let (bg, ink) = if active { (p.accent, p.on_accent) } else { (p.dock, p.ink) };
                tags.push(rect(x, y, length, 25.).flex().justify_center().child(tag(part.name.clone(), 14., bg, ink, p)));
            }
            if active || hot || focused {
                let color = if active {
                    p.accent
                } else if focused {
                    p.ink
                } else {
                    p.soft
                };
                root = root.child(outline(&part, 4.).border(px(if active { 3. } else { 2. })).border_color(color));
            }
            if focused && active {
                root = root.child(outline(&part, 8.).border_1().border_color(p.ink));
            }
            if part.has_own_effect {
                let x = part.x + if part.is_round { part.width * 0.86 - 7. } else { part.width - 9. };
                let y = part.y + if part.is_round { part.height * 0.14 - 7. } else { -5. };
                root = root.child(rect(x, y, 14., 14.).rounded_full().bg(p.accent).border_2().border_color(p.on_accent));
            }
            let mut target = rect(part.x, part.y, part.width, part.height)
                .id(("light-part", i))
                .min_w(px(8.))
                .min_h(px(8.))
                .role(Role::RadioButton)
                .aria_label(part.spoken)
                .aria_toggled(toggled(active))
                .aria_disabled(!enabled);
            if enabled {
                let (data, hovered) = (lighting.clone(), hover.clone());
                target = keys
                    .bind(target, i, None)
                    .on_hover(move |inside, window, cx| {
                        let current = hovered.read(cx);
                        if *inside || current.get() == Some(i) {
                            current.set(inside.then_some(i));
                            window.refresh();
                        }
                    })
                    .on_click(move |_, _, _| data.invoke_choose_part(part.key.clone()));
            }
            root = root.child(target);
        }
        root = root.children(tags);
    }
    root.id("stage-lights").role(Role::RadioGroup).aria_label(label).aria_disabled(!enabled)
}

pub(super) fn chips(w: &MainWindow) -> Node {
    let p = Palette::new(w);
    let data = w.global::<HomeData>();
    custom(move |_, _| {
        let mut line = div().w_full().flex().flex_wrap().justify_center().gap(px(8.));
        for (index, chip) in data.get_chips().iter().enumerate() {
            let home = data.clone();
            let highlight = if chip.needs_attention { p.warm } else { p.ink };
            let icon = symbol(chip.look, 18., if chip.needs_attention { p.warm } else { p.soft });
            line = line.child(
                div()
                    .id(("home-chip", index))
                    .role(Role::Button)
                    .aria_label(chip.spoken)
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(13.))
                    .h(px(34.))
                    .max_w_full()
                    .bg(p.dock)
                    .rounded_full()
                    .border_1()
                    .border_color(if chip.needs_attention { p.warm } else { p.rule })
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.hover))
                    .focus_visible(move |s| s.border_color(p.accent))
                    .on_click(move |_, _, _| home.invoke_open_device(chip.id.clone()))
                    .child(icon)
                    .child(div().min_w_0().truncate().text_color(p.soft).child(chip.name))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(highlight).child(chip.value)),
            );
        }
        line.into_any_element()
    })
}

fn shelf_tiles(mut root: Div, w: &MainWindow, p: Palette, window: &mut Window, cx: &mut App) -> Div {
    let devices = w.global::<DevicesData>();
    let groups = w.global::<StageData>().get_groups();
    let last = devices.get_last();
    for (i, (group, device)) in groups.iter().zip(devices.get_devices().iter()).enumerate() {
        let data = devices.clone();
        let focus = window.use_keyed_state(("device-focus", i), cx, |_, cx| (cx.focus_handle().tab_stop(true), Cell::new(false)));
        let (handle, seen) = focus.read(cx);
        let handle = handle.clone();
        // Restore keyboard focus once when returning from this device's settings.
        if !seen.replace(true) && device.id == last && window.last_input_was_keyboard() {
            let target = handle.clone();
            window.defer(cx, move |window, cx| target.focus(window, cx));
        }
        let mut tile = rect(group.x, group.y, group.width, group.height)
            .id(("device-tile", i))
            .role(Role::Button)
            .aria_label(device.spoken)
            .cursor_pointer()
            .track_focus(&handle)
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .rounded(px(20.))
            .border_2()
            .border_color(if p.contrast { p.ink } else { p.ink.opacity(0.) })
            .hover(move |s| s.bg(p.dock))
            .focus_visible(move |s| s.border_color(p.accent))
            .on_click(move |_, _, _| data.invoke_open(device.id.clone()));
        if !device.has_picture {
            let size = ((group.height - 78.) * 0.62).clamp(36., 104.);
            let picture = div().size(px(size)).rounded_full().bg(p.dock).flex().items_center().justify_center().child(symbol(
                device.look,
                size * 0.48,
                p.soft,
            ));
            tile = tile.child(div().flex_1().flex().items_center().child(picture));
        }
        let mut words = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(3.))
            .w_full()
            .h(px(70.))
            .px(px(12.))
            .text_center()
            .text_size(px(13.))
            .text_color(if device.needs_attention { p.warm } else { p.soft })
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .max_w_full()
                    .truncate()
                    .text_color(if device.is_absent { p.soft } else { p.ink })
                    .child(device.name),
            );
        if device.battery.is_empty() {
            let detail = if device.needs_attention { format!("⚠  {}", device.detail) } else { device.detail };
            words = words.child(div().line_height(px(17.)).line_clamp(2).child(detail));
        } else {
            let color = if device.is_nearly_empty { p.warm } else { p.ink };
            let level = device.battery_level.clamp(0, 10) as f32 / 10.;
            let cell = div()
                .border_1()
                .border_color(color)
                .rounded(px(3.))
                .w(px(23.))
                .h(px(12.))
                .p(px(1.))
                .child(div().bg(color).h_full().w(gpui::relative(level)).rounded(px(1.)));
            let end = div().bg(color).w(px(2.)).h(px(5.)).rounded(px(1.)).mr(px(7.));
            words = words.child(div().flex().items_center().text_color(color).child(cell).child(end).child(device.battery));
        }
        root = root.child(tile.child(words));
    }
    root
}

fn symbol(look: DeviceLook, size: f32, ink: Rgba) -> impl IntoElement {
    let key = match look {
        DeviceLook::Power => "power",
        DeviceLook::Keyboard => "keyboard",
        DeviceLook::Mouse => "mouse",
        DeviceLook::Headset => "headset",
        DeviceLook::Screen => "monitor",
        DeviceLook::Lights => "light",
        DeviceLook::Cooler => "fan",
        DeviceLook::Other => "devices",
    };
    crate::view::symbol_for(key, ink, size)
}
