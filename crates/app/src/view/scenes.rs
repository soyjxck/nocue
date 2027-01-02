// SPDX-License-Identifier: GPL-3.0-or-later
//! Switch scenes directly from the list. Editing a scene does not turn it on.

use super::kit::*;
use crate::*;

pub(super) fn page(w: &MainWindow) -> Node {
    let d = w.global::<SceneData>();
    let enabled = w.global::<ShellData>().get_can_change();
    if d.get_is_open() { editor(&d, enabled) } else { overview(w, &d, enabled) }
}

fn action<F: Fn(&SceneData) + 'static>(d: &SceneData, call: F) -> impl Fn() + use<F> {
    let d = d.clone();
    move || call(&d)
}

fn undo(d: &SceneData, enabled: bool) -> Node {
    button("Undo", enabled && d.get_can_undo(), action(d, SceneData::invoke_undo))
}

fn overview(w: &MainWindow, d: &SceneData, enabled: bool) -> Node {
    let has_scenes = d.get_has_any();
    let mut body = vec![row(vec![
        super::title(w, "Scenes"),
        spacer(),
        button("+  New scene", enabled, action(d, SceneData::invoke_new)),
        undo(d, enabled),
    ])];
    let scenes = d.get_scenes();
    let several = scenes.iter().filter(|s| s.is_on).nth(1).is_some();
    let top = usize::try_from(d.get_brief().current).ok();
    let d = d.clone();
    let click = d.clone();
    let p = super::home::Palette::new(w);
    body.push(custom(move |window, _| {
        use gpui::{FontWeight, Role, div, prelude::*, px};
        let width = f32::from(window.viewport_size().width);
        let columns = if width >= 1520. {
            4
        } else if width >= 1140. {
            3
        } else {
            2
        };
        let rows = scenes.iter().collect::<Vec<_>>();
        let mut grid = div().flex().flex_col().gap(px(12.)).w_full().flex_none();
        for (r, items) in rows.chunks(columns).enumerate() {
            let mut line = div().w_full().flex().gap(px(12.));
            for (column, scene) in items.iter().enumerate() {
                let index = r * columns + column;
                let name = scene.name.clone();
                let active = scene.is_on;
                let color = if active { p.on_accent } else { p.ink };
                let detail = if active { color } else { p.soft };
                let id = scene.id.clone();
                let change = click.clone();
                let open = click.clone();
                let target = id.clone();
                let why = if several && top == Some(index) { format!("Takes priority · {}", scene.when) } else { scene.when.clone() };
                let item = div()
                    .id(("scene-choose", index))
                    .role(Role::Tab)
                    .aria_label(name.clone())
                    .aria_selected(active)
                    .aria_disabled(!enabled)
                    .aria_description(scene.spoken.clone())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .gap(px(6.))
                    .p(px(18.))
                    .rounded(px(24.))
                    .border_2()
                    .border_color(if p.contrast { color } else { color.opacity(0.) })
                    .when(enabled, |el| {
                        el.focusable()
                            .tab_stop(true)
                            .cursor_pointer()
                            .focus_visible(move |s| s.border_color(color))
                            .hover(move |s| s.border_color(detail))
                            .on_click(move |_, _, _| change.invoke_choose(target.clone()))
                    })
                    .child(div().pr(px(27.)).truncate().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(name.clone()))
                    .child(div().text_color(detail).text_size(px(13.)).child(scene.what.clone()))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .text_color(detail)
                            .when(active, |el| el.font_weight(FontWeight::SEMIBOLD).child(super::symbol_for("tick", color, 16.)))
                            .child(why),
                    );
                let mut tile = div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(if width < 860. { 128. } else { 136. }))
                    .bg(if active { p.accent } else { p.dock })
                    .text_color(color)
                    .rounded(px(24.))
                    .child(item);
                if !id.is_empty() {
                    tile = tile.child(
                        div()
                            .id(("scene-change", index))
                            .role(Role::Button)
                            .aria_label(format!("Change {name}"))
                            .absolute()
                            .top(px(9.))
                            .right(px(9.))
                            .size(px(34.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(move |s| s.border_1().border_color(color))
                            .hover(move |s| s.bg(color.opacity(0.12)))
                            .child(super::symbol_for("pen", color, 16.))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                open.invoke_open(id.clone());
                            }),
                    );
                }
                line = line.child(tile);
            }
            for _ in items.len()..columns {
                line = line.child(div().flex_1())
            }
            grid = grid.child(line);
        }
        grid.into_any_element()
    }));
    if has_scenes {
        body.push(note("A click switches at once. Whatever a scene leaves unchanged stays as usual."));
    } else {
        // Only Windows says which program is in front.
        let when = if cfg!(windows) { "at night or during a game" } else { "such as at night" };
        body.push(note(format!("A scene can change the lights, pump screen or cooling profile for a while, {when}.")));
        body.push(ideas(&d, enabled));
    }
    col(body)
}

fn ideas(d: &SceneData, enabled: bool) -> Node {
    let mut items = Vec::new();
    for (id, name, description) in [
        ("night", "Night", "Dim amber lights, a dim clock on the pump and quiet fans, every day from 22:00 to 07:00."),
        #[cfg(windows)]
        ("program", "For a program", "Use the Performance profile while a game or another program is in front."),
        ("dark", "Lights off", "Turn the lights off for a film. This scene only runs when you choose it."),
    ] {
        let add = action(d, move |d| d.invoke_add_idea(id.into()));
        items.push(row(vec![button(format!("Add “{name}”"), enabled, add), note(description)]));
    }
    card("To begin with", items)
}

fn editor(d: &SceneData, enabled: bool) -> Node {
    let switch = if d.get_is_on() {
        button("Everything as usual", enabled, action(d, |d| d.invoke_choose(String::new())))
    } else {
        let id = d.get_last();
        primary("Switch it on", enabled, action(d, move |d| d.invoke_choose(id.clone())))
    };
    let mut body = vec![
        row(vec![
            button("All scenes", true, action(d, SceneData::invoke_back)),
            heading(d.get_name()),
            button("Rename", enabled, action(d, SceneData::invoke_rename)),
            spacer(),
            button("Make a copy", enabled, action(d, SceneData::invoke_copy)),
            button("Delete", enabled, action(d, SceneData::invoke_delete)),
            undo(d, enabled),
        ]),
        row(vec![switch, note(d.get_when())]),
        differences(d, enabled),
        conditions(d, enabled),
    ];
    let order = d.get_order();
    if !order.is_empty() {
        body.push(card(
            "Several at once",
            vec![
                label(order),
                row(vec![
                    button("Raise priority", enabled && d.get_can_raise(), action(d, |d| d.invoke_move_by(1))),
                    button("Lower priority", enabled && d.get_can_lower(), action(d, |d| d.invoke_move_by(-1))),
                ]),
            ],
        ));
    }
    col(body)
}

fn differences(d: &SceneData, enabled: bool) -> Node {
    let profiles = d.clone();
    let mut items = vec![
        row(vec![
            choices("Cooling profile", d.get_profiles(), enabled, move |id| profiles.invoke_choose_profile(id)),
            note("Scenes leave the coolant limit unchanged. It applies only to coolant sensors."),
        ]),
        own(d, enabled, Page::Lighting, "Lights", d.get_lights(), d.get_has_lights()),
        own(d, enabled, Page::Screen, "Pump screen", d.get_screen(), d.get_has_screen()),
    ];
    let options = d.get_options();
    let available = d.get_available_options();
    let can_add = available.items.row_count() > 0;
    if !options.is_empty() || can_add {
        let mut devices = vec![label("Devices")];
        if options.is_empty() {
            devices.push(note("These settings last until the scene ends."));
        } else {
            devices.push(note(options));
            devices.push(button("Same as usual", enabled, action(d, SceneData::invoke_forget_options)));
        }
        if can_add {
            let d = d.clone();
            devices.push(add_choices("Add a device setting", available, 240., enabled, move |id| d.invoke_add_option(id)));
        }
        items.push(row(devices));
    }
    items.extend(d.get_settings().iter().map(|setting| device_option(d, enabled, setting)));
    card("What is different", items)
}

fn own(d: &SceneData, enabled: bool, page: Page, name: &str, summary: String, has_own: bool) -> Node {
    let mut line = vec![label(name), note(summary)];
    if has_own {
        line.push(button("Same as usual", enabled, action(d, move |d| d.invoke_leave(page))));
    }
    line.push(button(if has_own { "Change" } else { "Set its own" }, enabled, action(d, move |d| d.invoke_edit(page))));
    row(line)
}

fn device_option(d: &SceneData, enabled: bool, setting: OptionRow) -> Node {
    let mut line = vec![note(setting.group)];
    let remove = format!("Remove {}", setting.name);
    if setting.note.is_empty() {
        let edit = d.clone();
        let id = setting.id.clone();
        line.push(match setting.look {
            OptionLook::Toggle => toggle(setting.name, setting.on, enabled, move |on| edit.invoke_option_switch(id.clone(), on)),
            OptionLook::Number => number(setting.name, setting.number, enabled, move |value| edit.invoke_option_number(id.clone(), value)),
            OptionLook::List => choices(setting.name, setting.choices, enabled, move |value| edit.invoke_option_choice(id.clone(), value)),
            OptionLook::Shade | OptionLook::Label => label(setting.name),
        });
    } else {
        line.push(label(setting.name));
        line.push(note(setting.note));
    }
    // An unavailable device can still be removed from the scene.
    line.push(button(remove, enabled, action(d, move |d| d.invoke_remove_option(setting.id.clone()))));
    row(line)
}

fn conditions(d: &SceneData, enabled: bool) -> Node {
    let cues = d.get_cues();
    let mut items = Vec::new();
    if cues.row_count() > 1 {
        let modes = pair([("any", "Any match"), ("all", "All match")], d.get_require_all());
        let d = d.clone();
        items.push(choices("Activate when", modes, enabled, move |id| d.invoke_require_matches(id == "all")));
    }
    for (index, cue) in cues.iter().enumerate() {
        let Ok(index) = i32::try_from(index) else { break };
        items.push(condition(d, enabled, index, cue));
    }
    if cues.row_count() == 0 {
        items.push(note("Nothing yet, so it is only on when you choose it."));
    }
    let add = enabled && d.get_can_add();
    items.push(row(vec![
        button("A time of day", add, action(d, SceneData::invoke_add_time)),
        #[cfg(windows)]
        button("A program", add, action(d, SceneData::invoke_add_program)),
        #[cfg(windows)]
        button("PC locked", add, action(d, SceneData::invoke_add_locked)),
        #[cfg(windows)]
        button("Monitors off", add, action(d, SceneData::invoke_add_dark)),
        button("Sensor reading", add && d.get_sensors().row_count() > 0, action(d, SceneData::invoke_add_sensor)),
        button("Alert", add, action(d, SceneData::invoke_add_alert)),
    ]));
    #[cfg(target_os = "linux")]
    items.push(note("On Linux, a scene can't follow programs, a locked screen or monitors that are off yet."));
    card("What brings it up", items)
}

fn pair(options: [(&str, &str); 2], second: bool) -> Choices {
    let items = options.into_iter().map(|(id, name)| Choice { id: id.into(), name: name.into(), ..Default::default() }).collect();
    Choices { items, current: i32::from(second) }
}

fn condition(d: &SceneData, enabled: bool, i: i32, cue: CueRow) -> Node {
    let mut line = Vec::new();
    if cue.is_sensor {
        let sensors = Choices { items: d.get_sensors(), current: cue.sensor };
        let comparisons = pair([("above", "At least"), ("below", "At most")], !cue.above);
        let select = d.clone();
        let compare = d.clone();
        let trigger = d.clone();
        line.extend([
            choices("Sensor", sensors, enabled, move |id| select.invoke_choose_sensor(i, id)),
            choices("Compare reading", comparisons, enabled, move |id| compare.invoke_set_above(i, id == "above")),
            number("Trigger value", cue.threshold.clone(), enabled, move |value| trigger.invoke_set_threshold(i, value, false)),
        ]);
    } else {
        line.push(label(cue.text));
    }
    if cue.is_alert {
        let severity = pair([("warning", "Warning or critical"), ("critical", "Critical only")], cue.critical);
        let d = d.clone();
        line.push(choices("Alert severity", severity, enabled, move |id| d.invoke_set_critical(i, id == "critical")));
    }
    if cue.is_program {
        let state = pair([("front", "While it is in front"), ("runs", "While it is running")], !cue.is_front);
        let d = d.clone();
        line.push(choices("When this program", state, enabled, move |id| d.invoke_set_front(i, id == "front")));
    }
    let overnight = cue.from.value > cue.until.value;
    if cue.is_daily {
        let start = d.clone();
        let end = d.clone();
        line.extend([
            number("Begins at", cue.from, enabled, move |minutes| start.invoke_set_from(i, minutes)),
            number("Ends at", cue.until, enabled, move |minutes| end.invoke_set_until(i, minutes)),
        ]);
    }
    line.push(spacer());
    line.push(button("Remove condition", enabled, action(d, move |d| d.invoke_remove_cue(i))));
    let mut items = vec![row(line)];
    if cue.is_daily {
        items.push(note("Choose different start and end times."));
        items.push(weekdays(d, enabled, i, cue.days));
        if overnight {
            items.push(note("Starts on the selected days and ends the next morning."));
        }
    }
    if cue.is_sensor {
        let reset = stop_message(&cue.threshold, &cue.margin, cue.above);
        let d = d.clone();
        let margin = number("Reset margin", cue.margin, enabled, move |value| d.invoke_set_threshold(i, value, true));
        items.push(row(vec![margin, note(reset)]));
    }
    col(items)
}

fn weekdays(d: &SceneData, enabled: bool, i: i32, selected: i32) -> Node {
    // Sunday is the low bit even though the week is displayed Monday first.
    let days = [("Mon", 2), ("Tue", 4), ("Wed", 8), ("Thu", 16), ("Fri", 32), ("Sat", 64), ("Sun", 1)];
    row(days
        .into_iter()
        .map(|(name, bit)| {
            let d = d.clone();
            toggle(name, selected & bit != 0, enabled && selected != bit, move |_| d.invoke_toggle_day(i, bit))
        })
        .collect())
}

fn stop_message(threshold: &Number, margin: &Number, above: bool) -> String {
    let (value, gap) = (i64::from(threshold.value), i64::from(margin.value));
    let (direction, stop) = if above { ("below", value - gap) } else { ("above", value + gap) };
    let reading = format!("{stop} {}", threshold.unit);
    format!("Stops {direction} {} or if the reading is lost.", reading.trim_end())
}
