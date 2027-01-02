// SPDX-License-Identifier: GPL-3.0-or-later
//! Device settings come from the driver. Edits go through the same confirmation and validation paths as the rest of the window.

use super::kit::*;
use crate::*;

pub(super) fn page(w: &MainWindow) -> Node {
    let d = w.global::<DevicesData>();
    if d.get_grouping() {
        groups(w)
    } else if d.get_pairing() {
        pairing(w, &d)
    } else if d.get_is_open() {
        device(w, &d)
    } else {
        shelf(w, &d)
    }
}

// Each button keeps its own handle. The callback only borrows it, so a button can be pressed repeatedly.
fn click<D: Clone + 'static, F: Fn(&D) + 'static>(data: &D, action: F) -> impl Fn() + use<D, F> {
    let data = data.clone();
    move || action(&data)
}

fn back(w: &MainWindow, d: &DevicesData) -> Node {
    use gpui::{Role, div, prelude::*, px};
    use std::cell::Cell;
    let d = d.clone();
    let p = super::home::Palette::new(w);
    custom(move |window, cx| {
        let focus = window.use_keyed_state("devices-back-focus", cx, |_, cx| (cx.focus_handle().tab_stop(true), Cell::new(false)));
        let (handle, seen) = focus.read(cx);
        let handle = handle.clone();
        if !seen.replace(true) && window.last_input_was_keyboard() {
            let target = handle.clone();
            window.defer(cx, move |window, cx| target.focus(window, cx));
        }
        let d = d.clone();
        div()
            .id("devices-back")
            .role(Role::Button)
            .aria_label("All devices")
            .track_focus(&handle)
            .cursor_pointer()
            .rounded_full()
            .border_1()
            .border_color(p.rule)
            .when_some(p.glass, |el, g| g.selection(el))
            .when(p.glass.is_none(), |el| el.bg(p.dock))
            .text_color(p.ink)
            .px(px(13.0))
            .py(px(6.0))
            .hover(move |style| style.border_color(p.soft))
            .focus_visible(move |style| style.border_color(p.ink).border_2())
            .on_click(move |_, _, _| d.invoke_back())
            .child("‹  All devices")
            .into_any_element()
    })
}

fn undo(d: &DevicesData, allowed: bool) -> Node {
    button("Undo", allowed, click(d, DevicesData::invoke_undo))
}

fn guide(d: &DevicesData) -> Node {
    button("Pairing guide", true, click(d, DevicesData::invoke_pairing_guide))
}

fn shelf(w: &MainWindow, d: &DevicesData) -> Node {
    let mut actions = vec![super::title(w, "Devices"), spacer(), guide(d)];
    if d.get_has_fans() {
        actions.push(button("Fan groups", true, click(d, DevicesData::invoke_edit_groups)));
    }
    actions.push(undo(d, d.get_can_undo() && w.global::<ShellData>().get_can_change()));
    let mut body = vec![row(actions)];
    if !d.get_firmware_title().is_empty() {
        body.push(firmware(d));
    }
    if d.get_devices().row_count() > 0 {
        // The shared stage places the clickable tiles around the pictures of each device.
        body.push(super::home::stage(w));
    }
    let strangers = d.get_strangers();
    if !strangers.is_empty() {
        body.push(note(strangers));
    }
    let nothing = d.get_nothing();
    if !nothing.is_empty() {
        body.push(card("", vec![row(vec![badge("Devices", Mood::Notice), label(nothing)])]));
    }
    col(body)
}

fn firmware(d: &DevicesData) -> Node {
    let mut body = Vec::new();
    let details = d.get_firmware_note();
    if !details.is_empty() {
        body.push(note(details));
    }
    let status = d.get_firmware_status();
    if !status.is_empty() {
        body.push(label(status));
    }
    let mut actions = Vec::new();
    if d.get_firmware_action() {
        actions.push(if d.get_firmware_paused() {
            primary("Resume control", d.get_can_firmware(), click(d, DevicesData::invoke_resume_firmware))
        } else {
            button("Check with Corsair", d.get_can_firmware(), click(d, DevicesData::invoke_check_firmware))
        });
    }
    if d.get_can_clear_pause() {
        actions.push(button("Clear pause", true, click(d, DevicesData::invoke_clear_pause)));
    }
    if d.get_can_copy_firmware() {
        actions.push(button("Copy firmware report", true, click(d, DevicesData::invoke_copy_firmware)));
    }
    if !actions.is_empty() {
        body.push(row(actions));
    }
    card(d.get_firmware_title(), body)
}

fn message(d: &DevicesData, index: i32, m: MessageCard, editable: bool) -> Node {
    let mut body = vec![row(vec![badge(m.word, m.mood), heading(m.title)])];
    if !m.text.is_empty() {
        body.push(note(m.text));
    }
    // Both answers to a consent question require the service. A standalone help action can work offline.
    let fix = click(d, move |d| d.invoke_fix(index, false));
    if !m.or.is_empty() {
        body.push(row(vec![primary(m.fix, editable, fix), button(m.or, editable, click(d, move |d| d.invoke_fix(index, true)))]));
    } else if !m.fix.is_empty() {
        body.push(button(m.fix, true, fix));
    }
    card("", body)
}

fn device(w: &MainWindow, d: &DevicesData) -> Node {
    let editable = w.global::<ShellData>().get_can_change();
    let mut body = vec![
        row(vec![
            back(w, d),
            heading(d.get_name()),
            spacer(),
            button("Rename", editable, click(d, DevicesData::invoke_rename)),
            undo(d, editable && d.get_can_undo()),
        ]),
        note(d.get_facts()),
    ];
    if d.get_firmware_action() {
        body.push(firmware(d));
    }
    if d.get_has_picture() {
        body.push(super::home::stage(w));
    }
    for (index, m) in (0_i32..).zip(d.get_messages().iter()) {
        body.push(message(d, index, m, editable));
    }
    if d.get_is_untested() {
        body.push(card(
            "Untested model",
            vec![
                note("We don’t yet know how well noCUE works with this model. If anything looks odd, please send us a short report."),
                button("Copy a report", true, click(d, DevicesData::invoke_copy_report)),
            ],
        ));
    }
    let mut links = Vec::new();
    if d.get_has_cooling() {
        links.push(button("Set its speeds", true, click(d, DevicesData::invoke_open_cooling)));
    }
    if d.get_has_lights() {
        links.push(button("Set its lights", true, click(d, DevicesData::invoke_open_lighting)));
    }
    if d.get_has_screen() {
        links.push(button("Set what it shows", true, click(d, DevicesData::invoke_open_screen)));
    }
    if d.get_is_single_light() {
        links.push(button("Flash its lights", d.get_can_flash(), click(d, |d| d.invoke_flash(0))));
    }
    if d.get_is_absent() {
        links.push(button("Forget it", editable, click(d, DevicesData::invoke_forget)));
    }
    if !links.is_empty() {
        body.push(row(links));
    }
    let supply = d.get_supply();
    if d.get_look() == DeviceLook::Power || !supply.linked.is_empty() {
        body.push(power(w, d, supply));
    }
    let case = d.get_case_options();
    if case.row_count() > 0 {
        let mut controls = vec![note(d.get_case_help())];
        for item in case.iter() {
            if !item.group.is_empty() {
                controls.push(heading(item.group.clone()));
            }
            controls.extend(option(w, d, item, editable));
        }
        body.push(card("Case lighting", controls));
    }
    if d.get_receiver() {
        body.push(card(
            "Wireless receiver",
            vec![note("Paired devices refresh automatically. Get instructions for a new device using its model or cable ID."), guide(d)],
        ));
    }
    let readings = d.get_readings();
    if readings.row_count() > 0 {
        let values = readings.iter().map(|r| metric(r.name, r.value, Mood::Notice)).collect();
        body.push(card("Readings", vec![row(values)]));
    }
    let parts = d.get_parts();
    if parts.row_count() > 0 {
        let mut rows = Vec::new();
        for (index, part) in (0_i32..).zip(parts.iter()) {
            let mut fields = vec![
                label(part.name),
                note(part.detail),
                spacer(),
                button("Rename", editable, click(d, move |d| d.invoke_rename_part(index))),
            ];
            if part.can_flash {
                fields.push(button("Flash", d.get_can_flash(), click(d, move |d| d.invoke_flash(index))));
            }
            rows.push(row(fields));
        }
        body.push(card("What is on it", rows));
    }
    let keys = d.get_keys();
    if keys.items.row_count() > 0 {
        let enabled = d.get_can_assign();
        let select = d.clone();
        let assign = d.clone();
        body.push(card(
            "Key assignments",
            vec![
                choices("Button or dial", keys, enabled, move |id| select.invoke_select_key(id)),
                note(d.get_key_help()),
                row(vec![
                    choices("Action", d.get_assignments(), enabled, move |id| assign.invoke_assign(id)),
                    button("Edit shortcut or macro", enabled, click(d, |d| d.invoke_assign("custom".into()))),
                ]),
                note(d.get_key_detail()),
            ],
        ));
    }
    let mut title = String::from("Device settings");
    let mut settings = Vec::new();
    for item in d.get_options().iter() {
        if !item.group.is_empty() {
            if !settings.is_empty() {
                body.push(card(title, std::mem::take(&mut settings)));
            }
            title = item.group.clone();
        }
        settings.extend(option(w, d, item, editable));
    }
    if !settings.is_empty() {
        body.push(card(title, settings));
    }
    if d.get_has_control() {
        let controlled = d.get_is_controlled();
        let permit = d.clone();
        body.push(card(
            "Who controls it",
            vec![
                toggle("noCUE sets its pump and fans", controlled, editable, move |on| permit.invoke_permit(on)),
                note(if controlled {
                    "Switch this off to leave it to itself, or to iCUE."
                } else {
                    "noCUE leaves it alone, so it runs by itself or by iCUE."
                }),
            ],
        ));
    }
    if !d.get_firmware_action() && !d.get_firmware_title().is_empty() {
        body.push(firmware(d));
    }
    col(body)
}

fn edit_caption(id: &str, value: &str) -> String {
    let verb = if value.is_empty() { "Set" } else { "Edit" };
    if id == "psu.fanCurve" {
        format!("{verb} curve…")
    } else if id.starts_with("nexus.page") {
        format!("{verb} page…")
    } else if value.is_empty() {
        "Set label…".into()
    } else {
        value.to_owned()
    }
}

fn option(w: &MainWindow, d: &DevicesData, item: OptionRow, editable: bool) -> Vec<Node> {
    let mut fields = Vec::new();
    let id = item.id.clone();
    let edit = d.clone();
    match item.look {
        OptionLook::Toggle => fields.push(toggle(item.name, item.on, editable, move |on| edit.invoke_turn(id.clone(), on))),
        OptionLook::List => fields.push(choices(item.name, item.choices, editable, move |value| edit.invoke_choose(id.clone(), value))),
        OptionLook::Label => {
            fields.push(label(item.name));
            fields
                .push(button(edit_caption(&id, &item.caption), editable, move || edit.invoke_edit_label(id.clone(), item.caption.clone())));
        }
        OptionLook::Number => {
            let drag = option_slider(w, d, &item, editable);
            fields.push(number(item.name, item.number, editable, move |value| edit.invoke_set_number(id.clone(), value, false)));
            fields.push(drag);
        }
        OptionLook::Shade => {
            fields.push(swatch(item.name, item.swatch.color, item.is_picking, editable, move || edit.invoke_choose_color(id.clone())));
            if item.is_picking && editable {
                let close = item.id.clone();
                fields.push(button("Done", true, click(d, move |d| d.invoke_choose_color(close.clone()))));
            }
        }
    }
    if item.is_changed {
        fields.push(button(item.usual, editable, click(d, move |d| d.invoke_back_to_usual(item.id.clone()))));
    }
    let mut body = vec![row(fields)];
    if !item.note.is_empty() {
        body.push(note(item.note));
    }
    if editable && item.is_picking {
        body.push(super::lighting::colors(w));
    }
    body
}

fn pairing(w: &MainWindow, d: &DevicesData) -> Node {
    let mut header = vec![back(w, d), heading("Pairing guide"), spacer()];
    if d.get_pairing_can_copy() {
        header.push(button("Copy steps and links", true, click(d, DevicesData::invoke_pairing_copy)));
    }
    let connection = d.clone();
    let mut setup = vec![
        choices("Wireless connection", d.get_pairing_modes(), true, move |id| connection.invoke_pairing_mode(id)),
        note("Use the keyboard shortcut or the receiver instructions. Bluetooth pairing requires your confirmation."),
    ];
    for (index, name, models, hint) in [
        (
            0,
            "Wireless device",
            d.get_pairing_first(),
            "Use the product ID shown with its USB cable attached. A receiver can have a different ID.",
        ),
        (1, "Second device", d.get_pairing_second(), "Optional for SLIPSTREAM Multipoint."),
        (2, "Third device", d.get_pairing_third(), "A third device needs a compatible receiver."),
    ] {
        if index == 0 || models.items.row_count() > 0 {
            let select = d.clone();
            setup.push(choices(name, models, true, move |id| select.invoke_pairing_model(index, id)));
            setup.push(note(hint));
        }
    }
    let mut body = vec![row(header), card("Connection", setup)];
    if d.get_watch_visible() {
        let active = d.get_watch_active();
        body.push(card(
            "Check a new receiver pairing",
            vec![
                note(d.get_watch_status()),
                button(
                    if active { "Stop watch" } else { "Start watch" },
                    active || d.get_watch_ready(),
                    click(d, DevicesData::invoke_watch_toggle),
                ),
            ],
        ));
    }
    body.push(card(d.get_pairing_heading(), vec![label(d.get_pairing_steps())]));
    if d.get_bt_visible() {
        let ready = d.get_bt_ready();
        let mut bluetooth = vec![note(d.get_bt_status()), button("Scan", ready, click(d, DevicesData::invoke_bt_scan))];
        let nearby = d.get_bt_candidates();
        // Entry zero is a prompt. Pair only asks for confirmation, never starts pairing on selection.
        if nearby.items.row_count() > 1 {
            let selected = usize::try_from(nearby.current).is_ok_and(|i| i > 0 && i < nearby.items.row_count());
            let pick = d.clone();
            bluetooth.push(row(vec![
                choices("Nearby device", nearby, true, move |id| pick.invoke_bt_pick(id)),
                primary("Pair…", ready && selected, click(d, DevicesData::invoke_bt_pair)),
            ]));
        }
        body.push(card("Nearby Bluetooth devices", bluetooth));
    }
    col(body)
}

pub(super) fn groups(w: &MainWindow) -> Node {
    let d = w.global::<DevicesData>();
    let g = w.global::<FanGroupsData>();
    let editable = w.global::<ShellData>().get_can_change();
    let groups = g.get_groups();
    let selected = groups.current >= 0;
    let create = click(&g, FanGroupsData::invoke_create);
    let can_add = editable && g.get_can_add();
    let mut body = vec![row(vec![
        back(w, &d),
        heading("Fan groups"),
        spacer(),
        if selected { button("New group", can_add, create) } else { primary("New group", can_add, create) },
        undo(&d, editable && g.get_can_undo()),
    ])];
    if !selected {
        body.push(note("Create a group for fans that belong together, such as the fans on a radiator. You can set a separate curve for each group in Cooling."));
        return col(body);
    }

    let select = g.clone();
    let mount = g.clone();
    body.push(card(
        "Group",
        vec![
            row(vec![
                choices("Fan group", groups, true, move |id| select.invoke_select(id)),
                button("Rename group", editable, click(&g, FanGroupsData::invoke_rename)),
                button("Delete group", editable, click(&g, FanGroupsData::invoke_remove)),
            ]),
            choices("Fan location", g.get_locations(), editable, move |id| mount.invoke_mount(id)),
            note("Choose the case or the radiator these fans cool."),
        ],
    ));
    body.push(card(
        "Case and radiator profile",
        vec![
            note(g.get_profile_hint()),
            button("Create profile", editable && g.get_can_build_profile(), click(&g, FanGroupsData::invoke_build_profile)),
        ],
    ));

    let full = g.get_full();
    let mut fans = vec![note(if full {
        "This group is full. Remove a fan to add another."
    } else {
        "Adding a fan moves it out of its old group. It follows the new group’s curve unless it has its own."
    })];
    for fan in g.get_fans().iter() {
        let assign = g.clone();
        let key = fan.key.clone();
        let selected = toggle(format!("{} in group", fan.name), fan.member, editable && (fan.member || !full), move |on| {
            assign.invoke_assign(key.clone(), on)
        });
        let mut fields = vec![selected, note(fan.detail), spacer()];
        if fan.member {
            for (name, allowed, direction) in [("Move up", fan.can_move_up, -1), ("Move down", fan.can_move_down, 1)] {
                let key = fan.key.clone();
                fields.push(button(name, editable && allowed, click(&g, move |g| g.invoke_move_fan(key.clone(), direction))));
            }
        }
        if fan.can_flash {
            let key = fan.key.clone();
            fields.push(button("Flash", editable && d.get_can_flash(), click(&g, move |g| g.invoke_flash(key.clone()))));
        }
        fans.push(row(fields));
    }
    body.push(card("Fans", fans));
    col(body)
}

/// On Home, in place of the hardware preview while a cooler's fan locations are unknown.
pub(super) fn radiator(w: &MainWindow) -> Node {
    let d = w.global::<RadiatorData>();
    if !d.get_asks() {
        return empty();
    }
    let size = if w.global::<Density>().get_compact() { 62.0 } else { 92.0 };
    let p = super::home::Palette::new(w);
    let fans = d.get_fans();
    let tick = d.clone();
    let main = w.clone();
    let tiles = custom(move |window, cx| {
        use gpui::{FontWeight, Role, Toggled, div, prelude::*, px};
        let mut grid = div().flex().flex_wrap().justify_center().gap(px(8.0));
        for (index, fan) in (0_i32..).zip(fans.iter()) {
            let image =
                window.with_id(format!("fan-image/{}", fan.key), |window| render(picture(fan.picture, size, size), &main, window, cx));
            let mut icon = div().relative().size(px(size)).child(div().size_full().when(!fan.is_on, |el| el.opacity(0.58)).child(image));
            if fan.is_flashing {
                icon = icon.child(div().absolute().inset_0().rounded(px(14.0)).bg(gpui::rgba(0xffffff75)));
            }
            if fan.is_on {
                icon = icon.child(
                    div()
                        .absolute()
                        .right(px(-4.0))
                        .top(px(-4.0))
                        .rounded_full()
                        .size(px(22.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(p.ink)
                        .text_color(p.dock)
                        .child("✓"),
                );
            }
            let tick = tick.clone();
            grid = grid.child(
                div()
                    .id(format!("radiator/{}", fan.key))
                    .role(Role::CheckBox)
                    .aria_label(fan.spoken)
                    .aria_toggled(if fan.is_on { Toggled::True } else { Toggled::False })
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .items_center()
                    .w(px(size + 28.0))
                    .p(px(8.0))
                    .gap(px(4.0))
                    .rounded(px(16.0))
                    .border_2()
                    .border_color(if fan.is_on { p.ink } else { p.rule })
                    .hover(move |style| style.bg(p.ink.opacity(0.10)))
                    .focus_visible(move |style| style.border_color(p.ink).bg(p.ink.opacity(0.10)))
                    .on_click(move |_, _, _| tick.invoke_tick(index))
                    .child(icon)
                    .child(
                        div().max_w_full().truncate().text_color(p.ink).text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(fan.name),
                    )
                    .child(div().text_size(px(12.0)).text_color(p.soft).child(fan.speed)),
            );
        }
        grid.into_any_element()
    });
    let actions = row(vec![
        spacer(),
        button("Flash selected", d.get_can_flash(), click(&d, RadiatorData::invoke_flash)),
        primary(d.get_accept(), d.get_can_accept(), click(&d, RadiatorData::invoke_accepted)),
        button("Not now", true, click(&d, RadiatorData::invoke_skipped)),
        spacer(),
    ]);
    card(d.get_title(), vec![note(d.get_text()), tiles, actions])
}

fn power(w: &MainWindow, d: &DevicesData, supply: PowerSummary) -> Node {
    let linked = !supply.linked.is_empty();
    let title = if linked { format!("{} · Estimated output", supply.linked) } else { "Power delivered to the PC".into() };
    let mut totals = vec![if supply.output.is_empty() { label("No output reading") } else { heading(supply.output) }];
    if !supply.rating.is_empty() {
        totals.push(note(format!("of {} rated", supply.rating)));
    }
    let mut body = Vec::new();
    if !supply.load.is_empty() {
        totals.push(spacer());
        totals.push(label(format!("{} load", supply.load)));
    }
    body.push(row(totals));
    if !supply.load.is_empty() {
        body.push(load_bar(w, supply.fraction));
    }
    if !supply.estimates.is_empty() {
        body.push(note(format!("Estimated · {}", supply.estimates)));
    }
    body.push(note(if supply.controls.is_empty() {
        "Monitoring only. noCUE leaves the fan and protection settings unchanged.".into()
    } else {
        supply.controls
    }));

    let rails = d.get_rails();
    if rails.row_count() > 0 {
        let p = super::home::Palette::new(w);
        // A LINK hub reports a single estimate. Its per-rail voltages and currents have no power measurement.
        body.push(rail_line(p, "Output rail".into(), "Voltage".into(), "Current".into(), (!linked).then(|| "Power".into()), true));
        for rail in rails.iter() {
            body.push(rail_line(p, rail.name, rail.voltage, rail.current, (!linked).then_some(rail.power), false));
        }
    }
    card(title, body)
}

fn load_bar(w: &MainWindow, fraction: f32) -> Node {
    use gpui::{div, prelude::*, px, relative};
    let p = super::home::Palette::new(w);
    custom(move |_, _| {
        let ink = p.ink;
        div()
            .w_full()
            .flex_none()
            .h(px(7.0))
            .rounded_full()
            .when(p.contrast, |bar| bar.border_1().border_color(ink))
            .when(!p.contrast, |bar| bar.bg(ink.opacity(0.12)))
            .child(div().h_full().w(relative(fraction.clamp(0.0, 1.0))).rounded_full().bg(ink))
            .into_any_element()
    })
}

fn rail_line(p: super::home::Palette, name: String, voltage: String, current: String, power: Option<String>, header: bool) -> Node {
    use gpui::{div, prelude::*, px, relative};
    let width = if power.is_some() { 0.25 } else { 1.0 / 3.0 };
    custom(move |_, _| {
        let cells = [&name, &voltage, &current].into_iter().chain(power.as_ref());
        div()
            .flex()
            .w_full()
            .flex_none()
            .py(px(3.0))
            .text_color(if header { p.soft } else { p.ink })
            .text_size(px(if header { 13.0 } else { 14.0 }))
            .when(!header, |line| line.border_t_1().border_color(p.rule).pt(px(8.0)))
            .children(
                cells.enumerate().map(|(i, value)| div().w(relative(width)).when(i > 0, |cell| cell.text_right()).child(value.clone())),
            )
            .into_any_element()
    })
}

/// Some drivers save to flash memory or reopen the device. They must receive a held drag as one edit,
/// even if the pointer pauses longer than the keyboard debounce interval.
fn option_slider(w: &MainWindow, d: &DevicesData, item: &OptionRow, enabled: bool) -> Node {
    use gpui::{AccessibleAction, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Role, canvas, div, prelude::*, px, relative};
    use std::cell::Cell;

    let (id, name, n) = (item.id.clone(), item.name.clone(), item.number.clone());
    let identity = format!("device-setting/{}/{}", d.get_last(), id);
    let d = d.clone();
    let p = super::home::Palette::new(w);
    // Use the driver's step from its minimum, including for values below zero.
    let min = f64::from(n.least);
    let step = f64::from(n.step.max(1));
    let span = f64::from(n.most.max(n.least)) - min;
    let steps = (span / step).floor();
    let range = step * steps;
    let value = f64::from(n.value);
    let enabled = enabled && steps > 0.0;
    let fraction = ((value - min) / range.max(1.0)).clamp(0.0, 1.0) as f32;
    custom(move |window, cx| {
        let held = window.use_keyed_state(format!("{identity}/drag"), cx, |_, _| Cell::new(None::<i32>));
        let data = d.clone();
        let option = id.clone();
        let area = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds, hit, window, cx| {
                if !enabled {
                    // A service disconnect can disable the control before a pointer-up event arrives.
                    // Release the pending edit while the controller still rejects writes.
                    if held.read(cx).take().is_some() {
                        window.defer(cx, move |_, _| data.invoke_let_go());
                    }
                    return;
                }
                let drag = held.clone();
                let release = data.clone();
                let follow = move |x: gpui::Pixels, cx: &gpui::App| {
                    let width = (bounds.size.width - px(20.0)).max(px(1.0));
                    let part = ((x - bounds.left() - px(10.0)) / width).clamp(0.0, 1.0);
                    let next = (min + (f64::from(part) * steps).round() * step) as i32;
                    if drag.read(cx).replace(Some(next)).unwrap_or(n.value) != next {
                        data.invoke_set_number(option.clone(), next, true);
                    }
                };
                let press = follow.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase.bubble() && e.button == MouseButton::Left && hit.is_hovered(window) {
                        press(e.position.x, cx);
                    }
                });
                let active = held.clone();
                let finish = move |cx: &gpui::App| {
                    if held.read(cx).take().is_some() {
                        release.invoke_let_go();
                    }
                };
                let up = finish.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && e.button == MouseButton::Left {
                        up(cx);
                    }
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        if !e.dragging() {
                            finish(cx);
                        } else if active.read(cx).get().is_some() {
                            follow(e.position.x, cx);
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let data = d.clone();
        let option = id.clone();
        let ask = move |new: f64| {
            let next = min + ((new - min) / step).round().clamp(0.0, steps) * step;
            if next != value {
                data.invoke_set_number(option.clone(), next as i32, false);
            }
        };
        let (up, down) = (ask.clone(), ask.clone());
        let tone = if enabled { p.ink } else { p.soft };
        let track = div()
            .relative()
            .w_full()
            .h(px(6.0))
            .rounded_full()
            .bg(p.rule)
            .child(div().w(relative(fraction)).h_full().rounded_full().bg(tone))
            .child(div().absolute().left(relative(fraction)).ml(px(-8.0)).top(px(-5.0)).size(px(16.0)).rounded_full().bg(tone));
        div()
            .id(identity.clone())
            .role(Role::Slider)
            .aria_label(name.clone())
            .aria_disabled(!enabled)
            .aria_min_numeric_value(min)
            .aria_max_numeric_value(min + range)
            .aria_numeric_value_step(step)
            .aria_numeric_value(value)
            .aria_value(format!("{} {}", n.value, n.unit))
            .relative()
            .flex()
            .items_center()
            .w(px(174.0))
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.dock)
            .child(track)
            .child(area)
            .when(enabled, |el| {
                el.focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .focus_visible(move |style| style.border_color(p.ink))
                    .on_a11y_action(AccessibleAction::Increment, move |_, _, _| up(value + step))
                    .on_a11y_action(AccessibleAction::Decrement, move |_, _, _| down(value - step))
                    .on_key_down(move |event, _, cx| {
                        let target = match event.keystroke.key.as_str() {
                            "right" | "up" => value + step,
                            "left" | "down" => value - step,
                            "pageup" => value + step * 10.0,
                            "pagedown" => value - step * 10.0,
                            "home" => min,
                            "end" => min + range,
                            _ => return,
                        };
                        ask(target);
                        cx.stop_propagation();
                    })
            })
            .into_any_element()
    })
}
