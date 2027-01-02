// SPDX-License-Identifier: GPL-3.0-or-later
//! Every device: what it is, how it is, what the user calls it and its parts, and what can be set on it beyond cooling, lights and screens.
//! The driver supplies every option and choice. Case lighting is grouped above the other settings.

mod absent;
mod pairing;
#[cfg(test)]
mod tests;

use std::{collections::BTreeMap, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{DeviceConfig, MAX_NAME},
    option::{DeviceOption, OptionKind, OptionValue},
    scene::scene_option,
    sensor::SensorKind,
    state::{ChannelState, CoolingStatus, DeviceKind, DeviceState, SystemState},
};
use nocue_window::{
    Choice, DeviceLook as Look, DeviceRow, DevicesData, MainWindow, MessageCard, Number, OptionLook, OptionRow, PartRow, RailReading,
    Reading, StageData,
};

use crate::{
    app::{Core, Cx},
    logic::{
        advice::Fix,
        colors::Hsv,
        devices::{self, Part},
        groups, hardware,
        names::{self, Names},
        origin,
        session::{Pace, Session},
        units,
    },
    pages::{
        colors::{show_picker, swatch},
        home::part_words,
        scenery::{self, GroupWords, Item, PartWords, Room, Scenery, Shape},
    },
    preview::Stills,
    rows::{Rows, choice},
    shell::{Body, Question, card},
    stage::Kind,
};

/// A value is taken as final when nothing has moved for this long. Arrow keys and digits come faster.
const QUIET: Duration = Duration::from_millis(600);
/// Allow a couple of service reports for a change to reach the device.
const READBACK: Duration = Duration::from_secs(2);
/// A battery that should be charged soon, in percent.
const NEARLY_EMPTY: f64 = 15.0;

/// A value that is only sent once the user is done with it: the device keeps it and its memory wears out, or it starts anew each time.
struct Held {
    device: String,
    option: String,
    value: OptionValue,
    since: Duration,
    /// The mouse is still on the slider.
    is_held: bool,
}

#[derive(Default)]
pub struct DevicesPage {
    pub keys: crate::keys::Editor,
    pub groups: super::fan_groups::FanGroups,
    pub grouping: bool,
    pub pairing: pairing::Guide,
    /// The one whose page is open, and the one that was open last.
    open: Option<String>,
    last: Option<String>,
    held: Option<Held>,
    /// The option whose colour is being picked.
    picking: Option<String>,
    picked: Hsv,
    /// What the user had set, by option. The device goes on reporting that for a moment after it was taken back.
    seen: BTreeMap<String, OptionValue>,
    /// The wanted value and the first report that disagreed with it.
    waiting: BTreeMap<String, (OptionValue, Duration)>,
    /// What the buttons on the messages do, and the parts on show.
    fixes: Vec<(Fix, Fix)>,
    parts: Vec<Part>,

    pub scenery: Scenery,
    devices: Rows<DeviceRow>,
    messages: Rows<MessageCard>,
    readings: Rows<Reading>,
    rails: Rows<RailReading>,
    case_options: Rows<OptionRow>,
    part_rows: Rows<PartRow>,
    options: Rows<OptionRow>,
    choices: BTreeMap<String, Rows<Choice>>,
}

fn find<'a>(session: &'a Session, id: &str) -> Option<&'a DeviceState> {
    session.hardware()?.devices.iter().find(|d| d.id == id)
}

impl DevicesPage {
    pub fn opened(&self) -> Option<&str> {
        self.open.as_deref()
    }

    /// The next service may report different options. In particular, releasing a
    /// slider after reconnecting must never commit an old value to device memory.
    pub fn disconnected(&mut self) {
        self.held = None;
        self.seen.clear();
        self.waiting.clear();
    }

    // What the user does

    pub fn open(&mut self, cx: &mut Cx<'_>, id: &str) {
        self.back(cx);
        self.open = Some(id.into());
        self.last = Some(id.into());
    }

    pub fn back(&mut self, cx: &mut Cx<'_>) {
        self.let_go(cx);
        self.keys = Default::default();
        self.grouping = false;
        self.pairing = Default::default();
        self.open = None;
        self.picking = None;
        self.seen.clear();
        self.waiting.clear();
        self.choices.clear();
    }

    pub fn edit_groups(&mut self, cx: &mut Cx<'_>) {
        self.back(cx);
        self.grouping = true;
    }

    pub fn pairing_guide(&mut self, cx: &mut Cx<'_>) {
        self.back(cx);
        self.pairing.open = true;
    }

    pub fn rename(&mut self, cx: &mut Cx<'_>) {
        let Some(id) = self.open.clone() else { return };
        let name = cx.core.session.names().device(&id);
        let model = find(&cx.core.session, &id).map(names::model);
        let usual = model.clone().unwrap_or_default();
        ask_for_name(cx, name, &usual, move |config, name| config.name = name.filter(|name| Some(name) != model.as_ref()), id);
    }

    pub fn rename_part(&mut self, cx: &mut Cx<'_>, place: Option<usize>) {
        let (Some(id), Some(part)) = (self.open.clone(), place.and_then(|i| self.parts.get(i)).cloned()) else { return };
        let session = &cx.core.session;
        let (name, usual) = (part.name(session.names(), &id), part.name(Names { own: None, ..session.names() }, &id));
        let is_usual = usual.clone();
        let set = move |config: &mut DeviceConfig, name: Option<String>| part.rename(config, name.as_deref(), &is_usual);
        ask_for_name(cx, name, &usual, set, id);
    }

    pub fn flash(&mut self, cx: &mut Cx<'_>, place: Option<usize>) {
        let zone = place.and_then(|i| self.parts.get(i)).and_then(|part| part.zone.as_ref());
        if let (Some(device), Some(zone)) = (&self.open, zone) {
            cx.flash(origin::zone_key(device, zone));
        }
    }

    /// Whether noCUE may control this cooler.
    pub fn permit(&mut self, cx: &mut Cx<'_>, may_control: bool) {
        let now = cx.now();
        if let Some(device) = &self.open {
            cx.core.session.change_device(device, Pace::Click, now, |config| config.control = Some(may_control));
        }
    }

    /// One of two buttons on a message.
    pub fn fix(&self, index: usize, is_other: bool) -> Fix {
        let (fix, other) = self.fixes.get(index).cloned().unwrap_or_default();
        if is_other { other } else { fix }
    }

    // Its options

    fn option<'a>(&self, session: &'a Session, id: &str) -> Option<&'a DeviceOption> {
        find(session, self.open.as_deref()?)?.options.iter().find(|o| o.id == id)
    }

    pub fn edit_label(&self, cx: &mut Cx<'_>, option: &str, value: String) {
        let (Some(device), Some(info)) = (self.open.clone(), self.option(&cx.core.session, option)) else { return };
        let OptionKind::Text { max } = info.kind else { return };
        let option = option.to_owned();
        let page = option.starts_with("nexus.page");
        let curve = option == "psu.fanCurve";
        cx.shell.ask(Question {
            title: info.name.clone(),
            text: if curve {
                "Enter 2–8 points in °C and %, for example 30:40,45:65,60:100. Use increasing temperatures (1–125) and rising or equal speeds (30–100). End at 100%. Leave empty to clear. Saving a curve does not start the fan.".into()
            } else if page {
                format!("Paste a page code from the display editor, up to {max} characters. Leave empty to remove this page.")
            } else {
                format!("Up to {max} characters. Leave empty to clear the label.")
            },
            accept: "Save",
            body: Body::Name {
                label: if curve { "Temperature : duty" } else if page { "Page code" } else { "Label" },
                value,
                problem: Box::new(move |value| {
                    if curve && nocue_core::option::psu_curve(value).is_none() {
                        Some("Check the curve. Use points like 30:40,45:65,60:100.")
                    } else if !value.bytes().all(|b| (32..=126).contains(&b)) {
                        Some("Use English letters, numbers, spaces or basic punctuation.")
                    } else {
                        (value.len() > max).then_some(if page { "This page code is too long." } else { "This label is too long." })
                    }
                }),
            },
            then: Box::new(move |app, body| {
                let Body::Name { value, .. } = body else { return };
                if curve && nocue_core::option::psu_curve(&value).is_none() {
                    return;
                }
                let session = &app.core.session;
                let Some(info) = find(session, &device).and_then(|d| d.options.iter().find(|o| o.id == option)) else { return };
                let value = OptionValue::Choice(value);
                if !matches!(info.kind, OptionKind::Text { .. }) || !info.kind.fits(&value) {
                    return;
                }
                app.devices(|_, cx| store(cx, &device, &option, value, Pace::Click));
            }),
        });
    }

    /// One click is one decision.
    pub fn set(&mut self, cx: &mut Cx<'_>, option: &str, value: OptionValue) {
        self.let_go(cx);
        if let Some(device) = self.open.clone() {
            if option == "psu.fanAction" && matches!(&value, OptionValue::Choice(v) if v.starts_with("boost.")) {
                if !self.option(&cx.core.session, option).is_some_and(|info| info.kind.fits(&value)) {
                    return;
                }
                cx.shell.ask(Question::new(
                    "Raise the power supply fan speed?",
                    "This follows your curve only while it calls for more airflow. The fan can stay at the higher speed after stopping, disconnecting or closing noCUE. Choose automatic control to hand it back to the power supply.",
                    "Start boost",
                    move |app| {
                        app.devices(|page, cx| {
                            if page.open.as_deref() == Some(&device) && cx.core.session.can_change()
                                && page.option(&cx.core.session, "psu.fanAction").is_some_and(|info| info.kind.fits(&value))
                            {
                                store(cx, &device, "psu.fanAction", value, Pace::Click);
                            } else {
                                cx.shell.complain("The fan setting changed. Check the readings before starting a boost.");
                            }
                        });
                    },
                ));
                return;
            }
            store(cx, &device, option, value, Pace::Click);
        }
    }

    /// One of many changes in a row, maybe. `is_held`: the mouse is still on the slider.
    pub fn change(&mut self, cx: &mut Cx<'_>, option: &str, value: OptionValue, is_held: bool) {
        let (Some(device), Some(info)) = (self.open.clone(), self.option(&cx.core.session, option)) else { return };
        if !info.is_kept && !info.reopens {
            store(cx, &device, option, value, Pace::Drag);
            return;
        }
        if self.held.as_ref().is_some_and(|held| held.option != option) {
            self.let_go(cx);
        }
        if cx.core.session.can_change() {
            self.held = Some(Held { device, option: option.into(), value, since: cx.now(), is_held });
        }
    }

    /// The mouse has let go of a slider, or the user goes elsewhere.
    pub fn let_go(&mut self, cx: &mut Cx<'_>) {
        if let Some(Held { device, option, value, .. }) = self.held.take() {
            store(cx, &device, &option, value, Pace::Click);
        }
    }

    pub fn send_held(&mut self, cx: &mut Cx<'_>) {
        if self.next_wake().is_some_and(|at| at <= cx.now()) {
            self.let_go(cx);
        }
    }

    pub fn next_wake(&self) -> Option<Duration> {
        self.held.as_ref().filter(|held| !held.is_held).map(|held| held.since + QUIET)
    }

    pub fn back_to_usual(&mut self, cx: &mut Cx<'_>, option: &str) {
        // Leaving another number box commits it just before this click. Let set() save that edit first.
        self.held = self.held.take().filter(|held| held.option != option);
        if let Some(value) = self.option(&cx.core.session, option).map(|o| o.usual.clone()) {
            self.set(cx, option, value);
        }
    }

    pub fn choose_color(&mut self, option: &str) {
        self.picking = Some(option.to_string()).filter(|id| self.picking.as_ref() != Some(id));
    }

    pub fn pick(&mut self, cx: &mut Cx<'_>, pick: impl FnOnce(Hsv) -> Hsv) {
        if let Some(option) = self.picking.clone() {
            self.picked = pick(self.picked);
            self.change(cx, &option, OptionValue::Color(self.picked.into()), false);
        }
    }

    // What to show

    pub fn show(&mut self, cx: &Cx<'_>, stills: &mut Stills, window: &MainWindow) {
        let data = window.global::<DevicesData>();
        let session = &cx.core.session;
        let nothing = SystemState::default();
        let hardware = session.hardware().unwrap_or(&nothing);
        data.set_grouping(self.grouping);
        data.set_pairing(self.pairing.open);
        if self.pairing.open {
            data.set_is_open(false);
            data.set_can_undo(false);
            self.pairing.show(&data, cx.core);
            return;
        }
        data.set_has_fans(!session.groups().is_empty() || hardware.channels.iter().any(|c| c.kind == nocue_core::device::ChannelKind::Fan));
        if self.grouping {
            data.set_is_open(false);
            self.groups.show(cx, window, hardware);
            return;
        }
        // A slider redraws its page often. It doesn't need a scan of every scene's lights.
        let connected = self.opened().and_then(|id| hardware.devices.iter().find(|d| d.id == id && d.connected));
        let mut absent = if connected.is_some() { BTreeMap::new() } else { absent::list(session) };
        if session.hardware().is_some() {
            self.open = self.open.take().filter(|id| absent.contains_key(id.as_str()) || hardware.devices.iter().any(|d| d.id == *id));
        }
        crate::firmware::show(cx.core, &data, self.opened());
        data.set_can_undo(self.opened().map_or_else(|| session.can_undo_devices(), |id| session.can_undo_device(id)));
        data.set_is_open(self.open.is_some());
        data.set_last(self.last.as_deref().unwrap_or_default().into());
        if let Some(id) = self.open.clone() {
            data.set_can_flash(session.can_change() && cx.shell.flashing.is_none());
            self.show_device(cx.core, window, &data, hardware, &id, absent.get(id.as_str()).copied());
            let drawn = vec![connected.map(|device| looks(cx.core, hardware, device)).unwrap_or_default()];
            data.set_has_picture(!drawn[0].shape.items.is_empty());
            let room = if hardware.channels.iter().any(|c| c.device_id == id) { Room::StageWithWords } else { Room::Stage };
            self.show_pictures(cx.core, stills, window, hardware, &[&id], drawn, room);
            return;
        }
        // A disconnected cooler can already have a row from the service.
        let sorted: Vec<&DeviceState> = devices::sorted(hardware).into_iter().map(|(device, _)| device).collect();
        let mut drawn: Vec<Looks> = sorted.iter().map(|device| looks(cx.core, hardware, device)).collect();
        let rows: Vec<DeviceRow> = sorted
            .iter()
            .zip(&drawn)
            .map(|(device, looks)| {
                if let Some(kind) = absent.remove(device.id.as_str()) {
                    kind.row(session, &device.id)
                } else {
                    row(session, hardware, device, !looks.shape.items.is_empty())
                }
            })
            .collect();
        let ids: Vec<&str> = sorted.iter().map(|d| d.id.as_str()).chain(absent.keys().copied()).collect();
        drawn.resize_with(ids.len(), Looks::default);
        self.show_pictures(cx.core, stills, window, hardware, &ids, drawn, Room::Shelf);
        let extra = absent.into_iter().map(|(id, kind)| kind.row(session, id));
        data.set_devices(self.devices.show(rows.into_iter().chain(extra)));
        let strangers = devices::strangers(hardware);
        let has_any = !ids.is_empty() || !strangers.is_empty() || !data.get_firmware_title().is_empty();
        data.set_strangers(strangers);
        data.set_nothing(
            match session.state().map(|s| s.cooling) {
                _ if has_any => "",
                None => "Waiting for the noCUE service.",
                Some(CoolingStatus::Blocked) => "Another program is controlling your devices. The home page shows what to do.",
                Some(_) => "No devices found. Check their USB cables.",
            }
            .into(),
        );
    }

    /// `owners` are the devices that were drawn, in the same order.
    #[expect(clippy::too_many_arguments, reason = "one call for the list and one for the page of a device")]
    fn show_pictures(
        &mut self,
        core: &Core,
        stills: &mut Stills,
        window: &MainWindow,
        hardware: &SystemState,
        owners: &[&str],
        drawn: Vec<Looks>,
        room: Room,
    ) {
        let stage = window.global::<StageData>();
        let owners: Vec<&str> = owners.iter().zip(&drawn).flat_map(|(id, looks)| looks.shape.items.iter().map(|_| *id)).collect();
        let groups = drawn.iter().map(|_| GroupWords::default()).collect();
        let (mut shapes, mut leds, mut words) = (Vec::new(), Vec::new(), Vec::new());
        for looks in drawn {
            shapes.push(looks.shape);
            leds.extend(looks.leds);
            words.extend(looks.words);
        }
        self.scenery.set(shapes, room, window.scale_factor());
        self.scenery.show(&stage, groups, words);
        let screens = self.scenery.screens(core, hardware, &owners);
        self.scenery.draw(&stage, &leds, &stills.draw(core, &screens));
    }

    fn show_device(
        &mut self,
        core: &Core,
        window: &MainWindow,
        data: &DevicesData,
        hardware: &SystemState,
        id: &str,
        absent: Option<absent::Missing>,
    ) {
        let session = &core.session;
        let names = session.names();
        let device = hardware.devices.iter().find(|d| d.id == id);
        let own = session.devices().and_then(|all| all.get(id));
        data.set_name(names.device(id));
        data.set_look(absent.map_or_else(|| device.map_or(Look::Other, look), absent::Missing::look));
        data.set_facts(absent.map_or_else(|| devices::facts(device, own, names), |kind| kind.facts(id)));
        data.set_is_absent(absent.is_some());
        self.keys.show(core, data, device);

        let is_there = device.is_some_and(|d| d.connected);
        let messages = device.map(|d| devices::messages(session, d)).unwrap_or_default();
        self.fixes = messages.iter().map(|m| (m.fix.clone(), m.or.clone())).collect();
        data.set_messages(self.messages.show(messages.iter().map(card)));
        data.set_is_untested(device.is_some_and(|d| is_there && !d.is_tested && !d.needs_consent));
        let may_control = own.and_then(|own| own.control).unwrap_or(device.is_some_and(|d| d.is_tested));
        data.set_has_control(absent.is_none() && device.is_some_and(|d| devices::is_cooler(d) && !d.needs_consent));
        data.set_is_controlled(may_control);

        let of = |channel: &&ChannelState| channel.device_id == id;
        data.set_has_cooling(is_there && hardware.channels.iter().any(|c| of(&c)));
        data.set_has_lights(device.is_some_and(|d| !d.zones.is_empty()));
        data.set_has_screen(is_there && device.is_some_and(|d| d.kind == DeviceKind::Screen));

        let (summary, rails) = device.zip(session.state()).map(|(d, state)| super::power::panel(state, d)).unwrap_or_default();
        data.set_supply(summary);
        data.set_receiver(is_there && (id.starts_with("receiver:") || id.starts_with("headset-receiver:")));
        data.set_rails(self.rails.show(rails));
        data.set_readings(self.readings.show(device.filter(|_| is_there).map(|d| readings(session, hardware, d)).unwrap_or_default()));

        let parts = device.map(|d| devices::parts(d, hardware)).unwrap_or_default();
        // A single light doesn't need a name besides that of its device.
        let has_names = parts.len() > 1 || parts.iter().any(|p| p.channel.is_some());
        let rows = parts.iter().map(|part| {
            let channel = part.channel.as_ref().and_then(|key| hardware.channels.iter().filter(of).find(|c| c.key == *key));
            let speed = channel.and_then(|c| turning(session, c));
            let zone = part.zone.as_ref().and_then(|zone| device?.zones.iter().find(|z| z.id == *zone));
            let lights = zone.map(|z| names::count(z.count, "light"));
            PartRow {
                name: part.name(names, id),
                detail: [speed, lights].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                can_flash: zone.is_some(),
            }
        });
        data.set_parts(self.part_rows.show(rows.filter(|_| has_names)));
        data.set_is_single_light(!has_names && parts.len() == 1);
        self.parts = parts;

        // Those with the same group stand together, in the order in which the groups come.
        let options = device.map_or(&[][..], |d| &d.options);
        let mut groups: Vec<&str> = Vec::new();
        for option in options {
            if !groups.contains(&option.group.as_str()) {
                groups.push(&option.group);
            }
        }
        let mut rows = Vec::with_capacity(options.len());
        let mut case_rows = Vec::new();
        let mut help = "";
        let reported_at = session.report().filter(|(_, state)| is_there && state.cooling != CoolingStatus::Blocked).map(|(at, _)| at);
        if reported_at.is_none() {
            self.waiting.clear();
        }
        for group in groups {
            let case = options.iter().filter(|o| o.group == group).find_map(case_help);
            let target = match case {
                Some(text) => {
                    help = text;
                    &mut case_rows
                }
                None => &mut rows,
            };
            let mut heading = if case.is_some() && group == "Case lighting" { "" } else { group };
            for option in options.iter().filter(|o| o.group == group) {
                let scene = device.and_then(|d| setting_in_effect(session, d, option));
                if let Some(row) = self.option_row(window, option, own, heading, scene, reported_at) {
                    target.push(row);
                    heading = "";
                }
            }
        }
        data.set_case_help(help.into());
        data.set_case_options(self.case_options.show(case_rows));
        data.set_options(self.options.show(rows));
    }

    /// `None` if the driver contradicts itself.
    fn option_row(
        &mut self,
        window: &MainWindow,
        option: &DeviceOption,
        own: Option<&DeviceConfig>,
        group: &str,
        scene: Option<(&str, &OptionValue)>,
        reported_at: Option<Duration>,
    ) -> Option<OptionRow> {
        let value = self.value(option, own, scene.is_some());
        let mut notes = Vec::new();
        if let Some((name, current)) = scene {
            let setting = devices::in_words(&option.kind, current);
            notes.push(format!("{name} sets this to {setting}. Changes here apply when no scene sets it."));
        }
        let wanted = scene.map_or(&value, |(_, setting)| setting);
        if self.differs(option, wanted, reported_at) {
            let actual = devices::in_words(&option.kind, &option.value);
            notes.push(if actual.is_empty() {
                "The device reports an empty value.".into()
            } else {
                format!("The device reports {actual}.")
            });
        }
        if option.is_kept {
            notes.push("Stays in the device, also without noCUE.".into());
        }
        if option.reopens {
            notes.push("The device starts anew when this changes, so its lights go out for a moment.".into());
        }
        let mut row = OptionRow {
            id: option.id.as_str().into(),
            group: group.into(),
            name: option.name.as_str().into(),
            note: notes.join(" "),
            is_changed: value != option.usual,
            usual: format!("Back to {}", devices::in_words(&option.kind, &option.usual)),
            ..Default::default()
        };
        match (&option.kind, &value) {
            (OptionKind::Switch, OptionValue::Switch(on)) => (row.look, row.on) = (OptionLook::Toggle, *on),
            (OptionKind::Text { .. }, OptionValue::Choice(text)) => {
                row.look = OptionLook::Label;
                row.caption = text.as_str().into();
            }
            (OptionKind::Choice(all), OptionValue::Choice(id)) => {
                let all = all.iter().map(|c| choice(c.id.as_str(), c.name.as_str(), ""));
                row.look = OptionLook::List;
                row.choices = self.choices.entry(option.id.clone()).or_default().choices(all, id);
            }
            (OptionKind::Number { min, max, step, unit }, OptionValue::Number(number)) => {
                row.look = OptionLook::Number;
                row.number = Number {
                    value: *number,
                    least: *min,
                    most: (*max).max(*min),
                    step: (*step).max(1),
                    unit: unit.as_str().into(),
                    is_clock: false,
                };
            }
            (OptionKind::Color, OptionValue::Color(color)) => {
                row.look = OptionLook::Shade;
                row.swatch = swatch(*color, "", &option.name);
                row.is_picking = self.picking.as_ref() == Some(&option.id);
                if row.is_picking {
                    self.picked = self.picked.moved_to(*color);
                    show_picker(window, self.picked);
                }
            }
            _ => return None,
        }
        Some(row)
    }

    /// Count time between reports, never time spent repainting a stale reading or dragging an unsent value.
    fn differs(&mut self, option: &DeviceOption, wanted: &OptionValue, reported_at: Option<Duration>) -> bool {
        let held = self.held.as_ref().is_some_and(|held| held.option == option.id);
        let Some(at) = reported_at.filter(|_| !held && wanted != &option.value) else {
            self.waiting.remove(&option.id);
            return false;
        };
        if let Some((before, since)) = self.waiting.get(&option.id)
            && before == wanted
        {
            return at.saturating_sub(*since) >= READBACK;
        }
        self.waiting.insert(option.id.clone(), (wanted.clone(), at));
        false
    }

    /// What the user is setting right now or has set, and otherwise how it is.
    fn value(&mut self, option: &DeviceOption, own: Option<&DeviceConfig>, in_scene: bool) -> OptionValue {
        if let Some(held) = self.held.as_ref().filter(|held| held.option == option.id) {
            return held.value.clone();
        }
        if let Some(set) = own.and_then(|own| own.options.get(&option.id)).filter(|value| option.kind.fits(value)) {
            self.seen.insert(option.id.clone(), set.clone());
            return set.clone();
        }
        // A temporary scene value or a reset the device hasn't received yet isn't the user's usual setting.
        if in_scene || self.seen.get(&option.id) == Some(&option.value) {
            return option.usual.clone();
        }
        self.seen.remove(&option.id);
        option.value.clone()
    }
}

/// Match the service's precedence and its checks for reversible settings, including scenes from backups.
fn setting_in_effect<'a>(session: &'a Session, device: &DeviceState, option: &DeviceOption) -> Option<(&'a str, &'a OptionValue)> {
    session.scenes_on().find_map(|scene| {
        let value = scene.options.get(&device.id)?.get(&option.id)?;
        let known = scene_option(device, &option.id)?;
        known.kind.fits(value).then_some((scene.name.as_str(), value))
    })
}

/// A port table kept by the controller needs an explicit default on reopen to clear its previous override.
fn store(cx: &mut Cx<'_>, device: &str, option: &str, value: OptionValue, pace: Pace) {
    let Some(info) = find(&cx.core.session, device).and_then(|d| d.options.iter().find(|o| o.id == option)) else { return };
    if !info.kind.fits(&value) {
        return;
    }
    let (now, remove) = (cx.now(), value == info.usual && !(info.is_kept && info.reopens));
    cx.core.session.change_device(device, pace, now, |config| {
        if remove {
            config.options.remove(option);
        } else {
            config.options.insert(option.into(), value);
        }
    });
}

/// `usual` is what it is called without a name from the user. An empty one goes back to that.
fn ask_for_name(cx: &mut Cx<'_>, name: String, usual: &str, set: impl FnOnce(&mut DeviceConfig, Option<String>) + 'static, device: String) {
    let text = if usual.is_empty() { String::new() } else { format!("Leave it empty to call it {usual} again.") };
    cx.shell.ask(Question {
        title: format!("Rename {name}"),
        text,
        accept: "Rename",
        body: Body::Name {
            label: "Name",
            value: name,
            problem: Box::new(|name| (name.trim().chars().count() > MAX_NAME).then_some("That's too long for a name.")),
        },
        then: Box::new(move |app, body| {
            if let Body::Name { value, .. } = body {
                let (now, name) = (app.core.now(), value.trim().to_string());
                let name = Some(name).filter(|name| !name.is_empty());
                app.core.session.change_device(&device, Pace::Click, now, |config| set(config, name));
            }
        }),
    });
}

/// Only offer setup for wiring that this controller actually supports. An adapter can have
/// something else attached, and a case owner may have moved the original wiring.
fn case_help(option: &DeviceOption) -> Option<&'static str> {
    if option.id == "case.port" {
        return Some("Choose the RGB port wired to the 1000D. Count only extra lights in that port’s settings below.");
    }
    let xt = "For a 5000T, use automatic detection or choose the 5000T on the external RGB port. Set colours in Lighting.";
    if option.id == "case.strips" {
        return Some(xt);
    }
    let OptionKind::Choice(choices) = &option.kind else { return None };
    let offers = |id: &str| choices.iter().any(|c| c.id == id);
    if offers("spec-omega") {
        Some("With factory wiring, choose one SPEC-OMEGA front strip on port 1 and two HD RGB fans on port 2.")
    } else if option.id == "external.device" && offers("5000t.1") {
        Some(xt)
    } else if option.id.ends_with(".lights") && offers("9000d.1") {
        Some("Choose the case wired to each LINK adapter. Set colours for the whole case or its individual sections in Lighting.")
    } else {
        None
    }
}

pub fn look(device: &DeviceState) -> Look {
    match device.kind {
        DeviceKind::Cooler => Look::Cooler,
        DeviceKind::Lights => Look::Lights,
        DeviceKind::Screen => Look::Screen,
        DeviceKind::PowerSupply => Look::Power,
        DeviceKind::Keyboard => Look::Keyboard,
        DeviceKind::Mouse => Look::Mouse,
        DeviceKind::Headset => Look::Headset,
        DeviceKind::Accessory => Look::Other,
    }
}

/// What there is to see of a device: its pumps and fans as they are, its lights standing still, and its screen.
#[derive(Default)]
pub struct Looks {
    pub shape: Shape,
    pub leds: Vec<Vec<Rgb>>,
    pub words: Vec<PartWords>,
}

/// Nothing for one that isn't there, or that nobody could tell from its lights alone.
pub fn looks(core: &Core, hardware: &SystemState, device: &DeviceState) -> Looks {
    if !device.connected {
        return Looks::default();
    }
    let session = &core.session;
    let cluster = groups::mounted(&device.id, hardware, session.groups(), session.names());
    let channels: Vec<&ChannelState> = cluster.channels().collect();
    let (mut items, mut leds) = scenery::channels(core, hardware, &channels);
    let word = |c: &&ChannelState| {
        let now = session.state().and_then(|s| s.channels.iter().find(|now| now.device_id == c.device_id && now.key == c.key));
        part_words(c, now, session.names().channel(&c.device_id, &c.key))
    };
    let mut words: Vec<PartWords> = channels.iter().map(word).collect();
    // Lights that are in none of them. Single ones, such as a logo, are nothing to look at without what they are on.
    let frame = scenery::still_light(core, device);
    for zone in &device.zones {
        let kind = Kind::of(zone, None);
        let is_in_channel = channels.iter().any(|c| hardware::light_in(hardware, c).is_some_and(|z| z.id == zone.id));
        if is_in_channel || kind == Kind::Dot || (!channels.is_empty() && kind == Kind::Fan) {
            continue;
        }
        items.push(Item::lit(kind, zone));
        leds.push(frame.get(zone.offset..zone.offset + zone.count).unwrap_or_default().to_vec());
        words.push(PartWords::default());
    }
    // A screen looks like the pump that it sits on.
    if items.is_empty() && device.kind == DeviceKind::Screen {
        items.push(Item::dark(Kind::Pump));
        leds.push(Vec::new());
        words.push(PartWords::default());
    }
    Looks { shape: Shape { items, radiators: scenery::radiators(&cluster) }, leds, words }
}

/// What is worth knowing at a glance: what is wrong with it, or else what it measures or hangs on.
fn glance(session: &Session, hardware: &SystemState, device: &DeviceState) -> String {
    let own = session.devices().and_then(|all| all.get(&device.id));
    if needs_attention(device) || own.is_some_and(|own| own.control == Some(false)) {
        return devices::status(device, own);
    }
    let names = session.names();
    let stuck = stuck(session, device);
    if !stuck.is_empty() {
        let is = if stuck.len() == 1 { "isn't" } else { "aren't" };
        return format!("{} {is} turning", names::list(&stuck));
    }
    // Somebody who gave it a name may still want to know what it is.
    let model = own.filter(|own| own.name.is_some()).map(|_| names::model(device));
    let reading = || {
        // How full a battery is has a place of its own.
        if battery(session, device).is_some() {
            return None;
        }
        if let Some(output) = session.state().and_then(|s| super::power::output(s, device)) {
            return Some(format!("{output} output"));
        }
        let first = readings(session, hardware, device).into_iter().next()?;
        Some(format!("{}: {}", first.name, first.value))
    };
    let parent =
        || device.parent.as_ref().filter(|p| hardware.devices.iter().any(|d| d.id == **p)).map(|p| format!("On {}", names.device(p)));
    let all: Vec<String> = [model, reading().or_else(parent)].into_iter().flatten().collect();
    if all.is_empty() { "Connected".into() } else { all.join("  ·  ") }
}

/// Its pumps and fans that ought to turn, but don't.
fn stuck(session: &Session, device: &DeviceState) -> Vec<String> {
    let channels = session.state().into_iter().flat_map(|s| &s.channels).filter(|c| c.device_id == device.id && hardware::is_stuck(c));
    channels.map(|c| session.names().channel(&c.device_id, &c.key)).collect()
}

fn needs_attention(device: &DeviceState) -> bool {
    !device.connected || device.problem.is_some() || device.needs_consent
}

fn row(session: &Session, hardware: &SystemState, device: &DeviceState, has_picture: bool) -> DeviceRow {
    let own = session.devices().and_then(|all| all.get(&device.id));
    let name = session.names().device(&device.id);
    let detail = glance(session, hardware, device);
    let status = Some(devices::status(device, own)).filter(|status| *status != detail).unwrap_or_default();
    let battery = battery(session, device);
    let charge = battery.map(|b| units::reading("", b, SensorKind::Battery, false)).unwrap_or_default();
    let spoken = [name.as_str(), &detail, &status, &if charge.is_empty() { String::new() } else { format!("battery {charge}") }]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    DeviceRow {
        id: device.id.as_str().into(),
        name,
        detail,
        look: look(device),
        has_picture,
        needs_attention: needs_attention(device) || !stuck(session, device).is_empty(),
        is_absent: false,
        battery: charge,
        battery_level: battery.map_or(0, |b| (b / 10.0).round().clamp(0.0, 10.0) as i32),
        is_nearly_empty: battery.is_some_and(is_nearly_empty),
        spoken,
    }
}

/// How full it is, in percent. `None` for something without a battery, or that isn't there.
pub fn battery(session: &Session, device: &DeviceState) -> Option<f64> {
    session.state()?.values.get(&battery_id(&device.id)).copied().filter(|_| device.connected)
}

pub fn is_nearly_empty(battery: f64) -> bool {
    battery < NEARLY_EMPTY
}

fn battery_id(device: &str) -> String {
    format!("{device}/battery")
}

/// Everything it measures, except for what stands next to its fans.
fn readings(session: &Session, hardware: &SystemState, device: &DeviceState) -> Vec<Reading> {
    let Some(state) = session.state() else { return Vec::new() };
    let all = hardware::sensors_of(hardware, &device.id);
    let linked = super::power::linked(state, device);
    all.filter(|(part, _)| device.kind != DeviceKind::PowerSupply || !super::power::in_panel(part))
        .filter(|(part, _)| !linked.as_ref().is_some_and(|psu| psu.includes(part)))
        .filter(|(part, _)| hardware::channel_with_sensor(hardware, &device.id, part).is_none())
        .filter_map(|(_, s)| {
            let name = session.names().measurement(&device.id, s);
            let value = units::reading(&s.id, *state.values.get(&s.id)?, s.kind, session.fahrenheit());
            Some(Reading { spoken: format!("{name}: {value}"), name, value })
        })
        .collect()
}

/// How a fan or a pump is right now: its speed, and its temperature if it has a thermometer.
fn turning(session: &Session, channel: &ChannelState) -> Option<String> {
    let state = session.state()?;
    let now = state.channels.iter().find(|c| c.device_id == channel.device_id && c.key == channel.key)?;
    let thermometer = format!("{}-temperature", channel.key);
    let thermometer = hardware::sensors_of(state, &channel.device_id).find(|(part, _)| *part == thermometer);
    let warmth = thermometer.and_then(|(_, s)| Some(units::reading(&s.id, *state.values.get(&s.id)?, s.kind, session.fahrenheit())));
    let known: Vec<String> = [now.rpm.map(units::speed), warmth].into_iter().flatten().collect();
    (!known.is_empty()).then(|| known.join(" · "))
}
