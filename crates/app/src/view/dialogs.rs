// SPDX-License-Identifier: GPL-3.0-or-later

use super::kit::*;
use crate::*;

pub(super) fn question(w: &MainWindow) -> Node {
    let d = w.global::<QuestionData>();
    if !d.get_open() {
        return empty();
    }

    let mut body = Vec::new();
    let text = d.get_text();
    if !text.is_empty() {
        body.push(label(text));
    }
    ticks(&mut body, &d, "Cooling profiles", d.get_profiles(), QuestionData::invoke_tick_profile);
    ticks(&mut body, &d, "Pictures for the pump screen", d.get_pictures(), QuestionData::invoke_tick_picture);

    if d.get_can_restore_keys() {
        let keys = d.clone();
        body.push(toggle("Also replace all key assignments and macros", d.get_restore_keys(), true, move |on| {
            keys.invoke_tick_restore_keys(on)
        }));
        body.push(note("Only enable this for a backup you trust."));
    }
    let notes = d.get_notes();
    if notes.row_count() > 0 {
        body.push(heading("Good to know"));
        body.extend(notes.iter().map(note));
    }
    if d.get_has_entry() {
        let entry = d.clone();
        body.push(input(d.get_entry_label(), d.get_entry(), true, move |text| {
            entry.set_entry(text.clone());
            entry.invoke_entry_edited(text);
        }));
        let problem = d.get_entry_problem();
        if !problem.is_empty() {
            body.push(note(problem));
        }
    }

    let accept = d.clone();
    let mut actions = vec![spacer(), primary(d.get_accept(), d.get_can_accept(), move || accept.invoke_accepted())];
    // During a high temperature countdown the primary action already cancels it.
    let cancel = d.get_cancel();
    if !cancel.is_empty() {
        let refuse = d.clone();
        actions.push(button(cancel, true, move || refuse.invoke_refused()));
    }
    body.push(row(actions));
    card(d.get_title(), body)
}

fn ticks(body: &mut Vec<Node>, d: &QuestionData, title: &str, rows: ModelRc<TickRow>, tick: fn(&QuestionData, i32, bool)) {
    if rows.row_count() == 0 {
        return;
    }
    body.push(heading(title));
    for (index, item) in rows.iter().enumerate() {
        let Ok(index) = i32::try_from(index) else { break };
        let d = d.clone();
        let name = if item.detail.is_empty() { item.name } else { format!("{} · {}", item.name, item.detail) };
        body.push(toggle(name, item.ticked, true, move |on| tick(&d, index, on)));
    }
}

pub(super) fn whose(w: &MainWindow) -> Node {
    let d = w.global::<WhoseData>();
    if !d.get_is_needed() {
        return empty();
    }
    let mut strip = Vec::new();
    if d.get_is_scene() {
        strip.push(badge(format!("Editing {}", d.get_name()), Mood::Notice));
    }
    strip.push(label(d.get_text()));
    if d.get_can_follow() {
        let follow = d.clone();
        strip.push(button("Same as usual", true, move || follow.invoke_follow()));
    }
    let other = d.get_other_label();
    if !other.is_empty() {
        let id = d.get_other();
        strip.push(button(other, true, move || d.invoke_choose(id.clone())));
    }
    row(strip)
}
