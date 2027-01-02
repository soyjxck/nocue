// SPDX-License-Identifier: GPL-3.0-or-later
//! Profiles and their curves. The profile on show is always the one in use, so there is nothing to apply and no doubt about which
//! one is running.
//!
//! With one controller there are the pump, the fans, and maybe a fan or two with a speed of their own. With several, a list shows what every
//! channel does. Whatever is chosen, the page says whose rule that is and which sensor decides, and one click goes back to normal.

mod calibration;
pub(crate) mod split;
pub use calibration::Calibration;

use std::{cell::RefCell, fmt::Write, rc::Rc, time::Duration};

use nocue_core::{
    config::{CRITICAL_COOLANT, ChannelRule, CoolingConfig, CoolingProfile, CurvePoint, FanGroup, MAX_POINTS, MAX_PROFILES, RuleKind},
    device::{ChannelKind, MIN_PUMP_PERCENT},
    sensor::{SensorKind, ids},
    state::{ChannelState, SystemState},
};
use nocue_window::ModelRc;
use nocue_window::{
    AxisTick, Bubble, Choice, CoolingData, CurveData, CurvePoint as Dot, Density, MainWindow, Number, OtherCurve, SpeedGroup, SpeedRow,
    Spot as PlotSpot, TurningPart,
};

use crate::{
    app::{App, Core, Cx},
    logic::{
        curve::{self, Range},
        curve_editor::{Area, Edit, Editor, Key, Sheet, Spot, place_label},
        groups::fans_of,
        hardware::{self, Controller},
        names::{self, Names},
        origin::{self, Origin},
        profiles,
        session::{ONE_STEP, Pace},
        speeds::{self, Part},
        units,
    },
    pages::{
        scenery::Portraits,
        sensors::{self, Reader},
    },
    preview::Stills,
    rows::{Rows, choice, index},
    shell::{Body, Question},
};

const COLDEST: f64 = 20.0;

/// How large the pictures of the parts are, in the smallest window and in any other.
const PORTRAIT: (f32, f32) = (44.0, 66.0);
/// More curves of other parts than this are a tangle.
const MOST_OTHERS: usize = 3;

const CURVE: &str = "curve";
const FIXED: &str = "fixed";
const RPM: &str = "rpm";

/// Coolant stays in a narrow band; chips don't. The axis reaches every point, and doesn't shrink under a point that is being dragged.
struct Axis {
    /// A point is held only while the same scene, profile, part and sensor are on show.
    of: (Option<String>, String, Part, String),
    from: f64,
    to: f64,
}

impl Default for Axis {
    fn default() -> Self {
        Self { of: Default::default(), from: COLDEST, to: 60.0 }
    }
}

impl Axis {
    fn fit(&mut self, scene: Option<&str>, profile: &str, part: &Part, rule: &ChannelRule, limit: f64) -> bool {
        let usual = match rule.sensor_id.as_str() {
            id if hardware::is_coolant(id) => (limit + 5.0).max(60.0),
            ids::COOLER_PROBE => 60.0,
            _ => 100.0,
        };
        let changed =
            (self.of.0.as_deref(), self.of.1.as_str(), &self.of.2, self.of.3.as_str()) != (scene, profile, part, rule.sensor_id.as_str());
        if changed {
            *self = Self { of: (scene.map(Into::into), profile.into(), part.clone(), rule.sensor_id.clone()), from: COLDEST, to: usual };
        }
        self.to = self.to.max(usual);
        if let (Some(first), Some(last)) = (rule.points.first(), rule.points.last()) {
            self.from = self.from.min((first.temperature / 10.0).floor() * 10.0);
            self.to = self.to.max((last.temperature / 10.0).ceil() * 10.0);
        }
        changed
    }
}

/// The labels of the temperature axis, for a plot of this width. Both ends are in the unit shown.
pub fn ticks(width: f32, from: f32, to: f32) -> ModelRc<AxisTick> {
    if to <= from {
        return ModelRc::default();
    }
    let ticks = curve::ticks(from.into(), to.into(), width).into_iter();
    let ticks = ticks.map(|tick| AxisTick { at: (tick as f32 - from) / (to - from), label: format!("{}°", units::number(tick, 0)) });
    ticks.collect()
}

/// What the labels in the plot have to know about each other. The window asks for their places while it draws.
#[derive(Default)]
pub struct Plan {
    /// As parts of the width and height, counted from the bottom left corner.
    points: Vec<(f32, f32)>,
    now: Option<(f32, f32)>,
    chosen: Option<(f32, f32)>,
    limit: Option<f32>,
}

/// How large everything is that needs a place, in the same units as the plot.
#[derive(Clone, Copy)]
pub struct Sizes {
    pub now_width: f32,
    pub chosen_width: f32,
    pub height: f32,
    pub limit_width: f32,
    pub plot: (f32, f32),
}

impl Plan {
    /// The place of the label that says "now", or of the second one, which also makes way for the first.
    pub fn place(&self, second: bool, sizes: Sizes) -> (f32, f32) {
        let Sizes { now_width, chosen_width, height, limit_width, plot } = sizes;
        let at = |(x, y): (f32, f32)| (x * plot.0, (1.0 - y) * plot.1);
        let around = |place, radius| {
            let (x, y) = at(place);
            Area::around(x, y, radius)
        };
        let mut taken: Vec<Area> = self.points.iter().map(|p| around(*p, 9.0)).collect();
        if let Some(limit) = self.limit {
            taken.push(Area { x: limit * plot.0 - limit_width - 16.0, y: plot.1 - 28.0, width: limit_width + 12.0, height: 24.0 });
        }
        if let Some(now) = self.now {
            taken.push(around(now, 7.0));
            let first = place_label(at(now), (now_width, height), plot, &taken);
            if !second {
                return (first.x, first.y);
            }
            taken.push(first);
        }
        let Some(chosen) = self.chosen.filter(|_| second) else { return (0.0, 0.0) };
        let area = place_label(at(chosen), (chosen_width, height), plot, &taken);
        (area.x, area.y)
    }
}

#[derive(Default)]
pub struct CoolingPage {
    part: Part,
    editor: Editor,
    axis: Axis,
    fixed_drag: Option<(Duration, String, Option<String>, Part)>,
    plan: Rc<RefCell<Plan>>,
    revision: i32,
    profiles: Rows<Choice>,
    rows: Rows<SpeedRow>,
    responses: Rows<nocue_window::FanResponse>,
    single_fans: Rows<Choice>,
    groups: Rows<SpeedGroup>,
    /// The small pictures of what is in each group.
    turning: Vec<Rows<TurningPart>>,
    portraits: Portraits,
    others: Rows<OtherCurve>,
    kinds: Rows<Choice>,
    sensors: Rows<Choice>,
    points: Rows<Dot>,
}

/// Every rule in it says whose it is.
fn shown_profile(core: &Core) -> Option<CoolingProfile> {
    let mut profile = profiles::shown(&*core.parts.profiles, &core.session)?;
    origin::spread(&mut profile, core.session.groups());
    origin::spell_out(&mut profile, core.session.hardware());
    Some(profile)
}

impl CoolingPage {
    pub fn new(plan: Rc<RefCell<Plan>>) -> Self {
        Self { plan, ..Self::default() }
    }

    // Profiles

    pub fn create(&mut self, cx: &mut Cx<'_>) {
        if !has_room(cx) {
            return;
        }
        let Some(config) = cx.core.session.cooling() else { return };
        let name = profiles::free_name(&*cx.core.parts.profiles, config, "My profile");
        let scene = cx.core.session.profile_scene().map(|s| s.id.clone());
        ask_for_name(
            cx,
            "New profile",
            "It starts out like Balanced, and noCUE uses it right away.",
            "Create",
            name,
            None,
            move |app, name| {
                if app.core.session.profile_scene().map(|s| &s.id) != scene.as_ref() {
                    app.complain("The scene changed. Check which profile you want to use and try again.");
                    return;
                }
                let Some(balanced) = app.core.parts.profiles.built_in().iter().find(|p| p.id == profiles::BALANCED).cloned() else {
                    return;
                };
                app.cooling(|_, cx| add_profile(cx, balanced, name));
            },
        );
    }

    pub fn copy(&mut self, cx: &mut Cx<'_>) {
        if let Some(profile) = shown_profile(cx.core).filter(|_| has_room(cx)) {
            let name = if profile.built_in { format!("My {}", profile.name) } else { format!("{} copy", profile.name) };
            let name = match cx.core.session.cooling() {
                Some(config) => profiles::free_name(&*cx.core.parts.profiles, config, &name),
                None => return,
            };
            add_profile(cx, profile, name);
        }
    }

    pub fn rename(&mut self, cx: &mut Cx<'_>) {
        let Some(profile) = shown_profile(cx.core).filter(|p| !p.built_in) else { return };
        let (id, title) = (profile.id, format!("Rename {}", profile.name));
        ask_for_name(cx, title, "", "Rename", profile.name, Some(id.clone()), move |app, name| {
            let now = app.core.now();
            app.core.session.change_cooling(Pace::Click, now, |config| {
                if let Some(profile) = config.profiles.iter_mut().find(|p| p.id == id) {
                    profile.name = name;
                }
            });
        });
    }

    pub fn delete(&mut self, cx: &mut Cx<'_>) {
        let Some(profile) = shown_profile(cx.core).filter(|p| !p.built_in) else { return };
        let session = &cx.core.session;
        let affected: Vec<_> =
            session.scenes().iter().filter(|s| s.profile_id.as_ref() == Some(&profile.id)).map(|s| s.name.clone()).collect();
        let mut text = String::new();
        if session.cooling().is_some_and(|c| c.active_profile_id == profile.id) {
            text.push_str("Balanced becomes the usual profile. ");
        }
        if !affected.is_empty() {
            let verb = if affected.len() == 1 { "goes" } else { "go" };
            let _ = write!(text, "{} {verb} back to the usual profile. ", names::list_all(&affected));
        }
        text.push_str("You can undo this in Cooling.");
        cx.shell.ask(Question::new(format!("Delete {}?", profile.name), text, "Delete", move |app| {
            let (now, session) = (app.core.now(), &mut app.core.session);
            session.change_profiles(now, |config, scenes| {
                config.profiles.retain(|p| p.id != profile.id);
                if config.active_profile_id == profile.id {
                    config.active_profile_id = profiles::BALANCED.into();
                }
                for scene in scenes.iter_mut().filter(|scene| scene.profile_id.as_ref() == Some(&profile.id)) {
                    scene.profile_id = None;
                }
            });
        }));
    }

    /// Built-in profiles never change. Whatever was tried goes into the copy.
    fn offer_copy(&self, cx: &mut Cx<'_>, then: impl FnOnce(&mut Self, &mut Cx<'_>) + 'static) {
        let Some(profile) = shown_profile(cx.core) else { return };
        if !has_room(cx) {
            return;
        }
        let scene = cx.core.session.profile_scene().map(|s| s.id.clone());
        let part = self.part(cx.core);
        cx.shell.ask(Question::new(
            format!("Make your own copy of {}?", profile.name),
            format!(
                "{} is built in and always stays as it is. The copy is yours to change, and noCUE starts using it right away.",
                profile.name
            ),
            "Make a copy",
            move |app: &mut App| {
                app.cooling(|page, cx| {
                    if cx.core.session.profile_scene().map(|s| &s.id) != scene.as_ref()
                        || page.part(cx.core) != part
                        || shown_profile(cx.core).is_none_or(|shown| shown.id != profile.id)
                    {
                        cx.shell.complain("The profile or selection changed. Check the cooling settings and try again.");
                        return;
                    }
                    if !has_room(cx) {
                        return;
                    }
                    page.copy(cx);
                    then(page, cx);
                });
            },
        ));
    }

    // The part, and what decides its speed

    pub fn choose_part(&mut self, cx: &mut Cx<'_>, id: &str) {
        self.fixed_drag = None;
        self.part = Part::from_id(id, cx.core.session.hardware(), cx.core.session.groups());
        self.editor.forget();
    }

    /// Chooses a controller from outside this page.
    pub fn choose_controller(&mut self, core: &Core, device: &str) {
        self.fixed_drag = None;
        self.part = Part::of_controller(device, core.session.hardware());
        self.editor.forget();
    }

    pub fn add_single_fan(&mut self, cx: &mut Cx<'_>, id: &str) {
        let part = Part::from_id(id, cx.core.session.hardware(), cx.core.session.groups());
        if shown_profile(cx.core).is_some_and(|p| p.built_in) {
            let id = id.to_string();
            self.offer_copy(cx, move |page, cx| page.add_single_fan(cx, &id));
            return;
        }
        // Starts as a copy of what the fan does now, so nothing changes until the user does something.
        let new = part.clone();
        self.change_profile(cx, Pace::Click, move |profile| {
            new.rule_mut(profile);
        });
        self.part = part;
        self.editor.forget();
    }

    /// Back to doing what the others do.
    pub fn follow_others(&mut self, cx: &mut Cx<'_>) {
        let part = self.part(cx.core);
        self.change_profile(cx, Pace::Click, move |profile| part.forget(profile));
        self.editor.forget();
    }

    /// Takes away the rules of fans that aren't there.
    pub fn forget_absent(&mut self, cx: &mut Cx<'_>) {
        let (Some(profile), Some(hardware)) = (shown_profile(cx.core), cx.core.session.hardware()) else { return };
        let absent = origin::absent_rules(&profile, hardware);
        self.change_profile(cx, Pace::Click, move |profile| profile.overrides.retain(|key, _| !absent.contains(key)));
    }

    /// What is chosen, as far as it is still there.
    fn part(&self, core: &Core) -> Part {
        // A group may have other fans or another name by now, or be gone.
        let part = match &self.part {
            Part::Group(_) => Part::from_id(&self.part.id(), None, core.session.groups()),
            part => part.clone(),
        };
        core.session.hardware().map_or_else(|| part.clone(), |h| part.really(shown_profile(core).as_ref(), h))
    }

    pub fn choose_kind(&mut self, cx: &mut Cx<'_>, id: &str) {
        self.fixed_drag = None;
        let is_pump = self.part(cx.core).is_pump();
        let kind = match id {
            FIXED => RuleKind::Fixed,
            RPM if !is_pump => RuleKind::Rpm,
            CURVE => RuleKind::Curve,
            _ => return,
        };
        let balanced = cx.core.parts.profiles.built_in().iter().find(|p| p.id == profiles::BALANCED);
        let usual = balanced.map(|p| if is_pump { &p.pump } else { &p.fans }.points.clone());
        self.change_rule(cx, Pace::Click, move |rule| {
            rule.kind = kind;
            if kind == RuleKind::Rpm {
                rule.target_rpm.get_or_insert(1200);
            }
            if kind == RuleKind::Curve
                && rule.points.len() < curve::FEWEST_POINTS
                && let Some(points) = usual
            {
                rule.points = points;
            }
        });
    }

    pub fn choose_sensor(&mut self, cx: &mut Cx<'_>, id: String) {
        self.change_rule(cx, Pace::Click, move |rule| rule.sensor_id = id);
    }

    pub fn set_fixed(&mut self, cx: &mut Cx<'_>, value: i32) {
        let Some(profile) = shown_profile(cx.core) else { return };
        let now = cx.now();
        let part = self.part(cx.core);
        let scene = cx.core.session.profile_scene().map(|s| s.id.clone());
        if let Some((last, id, owner, target)) = &mut self.fixed_drag
            && now.saturating_sub(*last) <= ONE_STEP
            && (*id != profile.id || *owner != scene || *target != part)
        {
            *last = now;
            return;
        }
        let least = i32::from(part.least());
        self.fixed_drag = (!profile.built_in).then_some((now, profile.id, scene, part));
        self.change_rule(cx, Pace::Drag, move |rule| {
            if rule.kind == RuleKind::Rpm {
                let range = nocue_core::config::FAN_RPM;
                rule.target_rpm = Some(value.clamp(i32::from(*range.start()), i32::from(*range.end())) as u16);
            } else {
                rule.fixed_percent = value.clamp(least, 100) as u8;
            }
        });
    }

    pub fn set_limit(&mut self, cx: &mut Cx<'_>, degrees: i32) {
        let celsius =
            units::to_celsius(f64::from(degrees), cx.core.session.fahrenheit()).clamp(*CRITICAL_COOLANT.start(), *CRITICAL_COOLANT.end());
        let now = cx.now();
        cx.core.session.change_cooling(Pace::Click, now, |config| config.critical_coolant = celsius);
    }

    pub fn calibrate(&self, cx: &mut Cx<'_>, fan: &str) {
        let request = |core: &mut Core, fan| {
            let service = core.parts.service.clone();
            core.mail.run(
                move || service.call(nocue_core::ipc::Request::CalibrateFan { fan }, None),
                |app, result| {
                    if let (Err(reason), Some(open)) = (result, &mut app.open) {
                        open.shell.complain(reason);
                    }
                },
            );
        };
        if fan.is_empty() {
            request(cx.core, None);
            return;
        }
        let session = &cx.core.session;
        let Some(state) = session.state().filter(|s| session.can_change() && s.calibrating_fan.is_none()) else { return };
        let Some(channel) =
            state.channels.iter().find(|c| c.kind == ChannelKind::Fan && nocue_core::config::channel_key(&c.device_id, &c.key) == fan)
        else {
            return;
        };
        let name = session.names().channel(&channel.device_id, &channel.key);
        let fan = fan.to_owned();
        cx.shell.ask(Question::new(
            format!("Measure {name}?"),
            "This fan will run at full speed, then slow down in steps for up to two minutes. It stays at or above your cooling profile. You can stop the test at any time. Your settings stay the same.",
            "Measure fan",
            move |app| request(&mut app.core, Some(fan)),
        ));
    }

    fn change_rule(&mut self, cx: &mut Cx<'_>, pace: Pace, change: impl FnOnce(&mut ChannelRule) + 'static) {
        let part = self.part(cx.core);
        self.change_profile(cx, pace, move |profile| change(part.rule_mut(profile)));
    }

    /// Changes the profile on show. A built-in one offers a copy first, and the change then goes into the copy.
    fn change_profile(&mut self, cx: &mut Cx<'_>, pace: Pace, change: impl FnOnce(&mut CoolingProfile) + 'static) {
        let Some(profile) = shown_profile(cx.core) else { return };
        if profile.built_in {
            self.offer_copy(cx, move |page, cx| page.change_profile(cx, pace, change));
            return;
        }
        let now = cx.now();
        // Whatever the service last saw is enough here, and it must not change under the hands of the session.
        let (hardware, groups) = (cx.core.session.hardware().cloned(), cx.core.session.groups().to_vec());
        cx.core.session.change_cooling(pace, now, |config| {
            if let Some(profile) = config.profiles.iter_mut().find(|p| p.id == profile.id) {
                origin::spread(profile, &groups);
                origin::spell_out(profile, hardware.as_ref());
                change(profile);
                // The service has it only by the group.
                profile.of_groups.clear();
            }
        });
    }

    // The curve

    fn fit_curve(&mut self, core: &Core, profile: &CoolingProfile, part: &Part, rule: &ChannelRule) {
        let scene = core.session.profile_scene().map(|s| s.id.as_str());
        if let Some(config) = core.session.cooling()
            && self.axis.fit(scene, &profile.id, part, rule, config.critical_coolant)
        {
            self.editor.release();
            self.editor.leave();
        }
    }

    /// Hands the curve on show to the editor, and does what comes out of it.
    fn edit(&mut self, cx: &mut Cx<'_>, pace: Pace, step: impl FnOnce(&mut Editor, Sheet<'_>) -> Edit) {
        let Some(profile) = shown_profile(cx.core) else { return };
        let part = self.part(cx.core);
        self.fit_curve(cx.core, &profile, &part, part.rule(&profile).1);
        let range = Range { from: self.axis.from, to: self.axis.to, least: part.least() };
        let sheet =
            Sheet { points: &part.rule(&profile).1.points, range, fahrenheit: cx.core.session.fahrenheit(), read_only: profile.built_in };
        match step(&mut self.editor, sheet) {
            Edit::None => {}
            Edit::Refused => self.offer_copy(cx, |_, _| {}),
            Edit::Points(points) => self.change_rule(cx, pace, move |rule| rule.points = points),
        }
    }

    pub fn press(&mut self, cx: &mut Cx<'_>, at: PlotSpot) {
        self.edit(cx, Pace::Drag, |editor, sheet| editor.press(spot(&at), sheet));
    }

    pub fn moved(&mut self, cx: &mut Cx<'_>, at: PlotSpot) {
        self.edit(cx, Pace::Drag, |editor, sheet| editor.moved(spot(&at), sheet));
    }

    pub fn release(&mut self) {
        self.editor.release();
    }

    pub fn leave(&mut self) {
        self.editor.leave();
    }

    pub fn focus(&mut self, cx: &mut Cx<'_>, on: bool) {
        self.edit(cx, Pace::Click, |editor, sheet| {
            editor.focus(on, sheet);
            Edit::None
        });
    }

    pub fn key(&mut self, cx: &mut Cx<'_>, key: Key, big: bool) {
        // Holding an arrow key down is one long step to undo.
        let pace = if matches!(key, Key::Add | Key::Remove) { Pace::Click } else { Pace::Drag };
        self.edit(cx, pace, |editor, sheet| editor.key(key, big, sheet));
    }

    pub fn select(&mut self, place: Option<usize>) {
        self.editor.select(place);
    }

    pub fn remove_point(&mut self, cx: &mut Cx<'_>) {
        self.edit(cx, Pace::Click, Editor::remove);
    }

    pub fn set_degrees(&mut self, cx: &mut Cx<'_>, degrees: i32) {
        let celsius = units::to_celsius(f64::from(degrees), cx.core.session.fahrenheit());
        self.set_point(cx, |_| celsius, |p| i32::from(p.percent));
    }

    pub fn set_percent(&mut self, cx: &mut Cx<'_>, percent: i32) {
        self.set_point(cx, |p| p.temperature, |_| percent);
    }

    fn set_point(&mut self, cx: &mut Cx<'_>, degrees: impl FnOnce(CurvePoint) -> f64, percent: impl FnOnce(CurvePoint) -> i32) {
        self.edit(cx, Pace::Drag, |editor, sheet| match editor.selected().and_then(|i| Some((i, *sheet.points.get(i)?))) {
            Some((i, point)) => Edit::Points(curve::move_point(sheet.points, i, degrees(point), percent(point), sheet.range)),
            None => Edit::None,
        });
    }

    /// True when there is a point here that can be removed. Only looks, so the answer can be given at once.
    pub fn right_press(&mut self, core: &Core, at: &PlotSpot) -> bool {
        let Some(profile) = shown_profile(core) else { return false };
        let part = self.part(core);
        let range = Range { from: self.axis.from, to: self.axis.to, least: part.least() };
        let points = &part.rule(&profile).1.points;
        self.editor.right_press(spot(at), Sheet { points, range, fahrenheit: core.session.fahrenheit(), read_only: profile.built_in })
    }

    // What to show

    pub fn show(&mut self, core: &Core, stills: &mut Stills, window: &MainWindow) {
        let data = window.global::<CoolingData>();
        let session = &core.session;
        let (Some(config), Some(profile)) = (session.cooling(), shown_profile(core)) else {
            data.set_profiles(self.profiles.choices([], ""));
            data.set_name("".into());
            data.set_fan_responses(self.responses.show([]));
            data.set_can_undo(false);
            return;
        };
        let fahrenheit = session.fahrenheit();
        let nothing = SystemState::default();
        let (hardware, names) = (session.hardware().unwrap_or(&nothing), session.names());
        let has_coolant = hardware.sensors.iter().any(|s| s.kind == SensorKind::Temperature && hardware::is_coolant(&s.id));
        data.set_has_coolant(has_coolant);
        let controllers = hardware::controllers(hardware);
        // A long row of pictures would push the curve off the edge of a small window.
        let is_many = controllers.len() > 1 || hardware.channels.len() > 7 || session.groups().len() > 3;
        // A fan that went its own way and doesn't any more is no longer in the row of parts. In the list it is.
        if matches!(self.part, Part::One(..)) && !is_many && !self.part(core).has_own(&profile) {
            self.part = if self.part.is_pump() { Part::Pumps } else { Part::Fans };
            self.editor.forget();
        }
        let part = self.part(core);
        let (_, rule) = part.rule(&profile);

        data.set_profiles(
            self.profiles
                .choices(profiles::all(&*core.parts.profiles, config).map(|p| choice(p.id.as_str(), p.name.as_str(), "")), &profile.id),
        );
        data.set_name(profile.name.as_str().into());
        data.set_is_built_in(profile.built_in);
        data.set_can_undo(session.can_undo_cooling());

        data.set_is_many(is_many);
        if is_many {
            let rows = rows(&profile, hardware, &controllers, session.groups(), names, core.session.state(), fahrenheit);
            data.set_row(index(rows.iter().position(|row| row.id == part.id())));
            data.set_rows(self.rows.show(rows));
        } else {
            self.show_parts(core, stills, window, &profile, hardware, &part);
        }
        let followers = part.followers(&profile, hardware);
        data.set_title(part.title(hardware, names, &followers));
        data.set_source(part.source(&profile, hardware, names));
        data.set_decides(speeds::decides(session, rule, &part, &followers));
        data.set_part_name(part.name(names));
        data.set_runs_at(runs_at(&part, followers.len(), names));
        data.set_can_follow(part.has_own(&profile));
        data.set_follow_label(part.follow_label(&profile, hardware, names));
        data.set_absent(speeds::absent(&profile, hardware, names));

        let is_curve = rule.kind == RuleKind::Curve;
        let mut kinds = vec![choice(CURVE, "Follow a temperature", ""), choice(FIXED, "Fixed %", "")];
        if !part.is_pump() {
            kinds.push(choice(RPM, "Target RPM", ""));
        }
        data.set_kinds(self.kinds.choices(
            kinds,
            match rule.kind {
                RuleKind::Curve => CURVE,
                RuleKind::Fixed => FIXED,
                RuleKind::Rpm => RPM,
            },
        ));
        data.set_is_curve(is_curve);
        let sensors = sensors::list(session, |s| s.kind == SensorKind::Temperature, &rule.sensor_id, Reader::Fans(part.device()));
        data.set_sensors(self.sensors.choices(sensors, &rule.sensor_id));
        if rule.kind == RuleKind::Rpm {
            let range = nocue_core::config::FAN_RPM;
            data.set_fixed(number(rule.target_rpm.unwrap_or(1200).into(), (*range.start()).into(), (*range.end()).into(), "RPM"));
            data.set_fixed_note(if has_coolant {
                "Each fan adjusts within 20–100%. Missing speed readings and overheating force full speed. Onboard controllers use a coolant curve instead."
            } else {
                "Each fan adjusts within 20–100%. Missing speed readings force full speed."
            }.into());
        } else {
            data.set_fixed(number(rule.fixed_percent.into(), part.least().into(), 100, "%"));
            data.set_fixed_note(part.fixed_note(followers.len(), rule.fixed_percent, has_coolant));
        }

        let shown = |celsius| units::from_celsius(celsius, fahrenheit);
        let (coldest, hottest) = (shown(*CRITICAL_COOLANT.start()).ceil() as i32, shown(*CRITICAL_COOLANT.end()).floor() as i32);
        data.set_limit(number(shown(config.critical_coolant).round() as i32, coldest, hottest, units::symbol(fahrenheit)));

        self.fit_curve(core, &profile, &part, rule);
        self.editor.keep_within(rule.points.len());
        let selected = match rule.kind {
            RuleKind::Curve => self.editor.selected().and_then(|i| rule.points.get(i)).map(|p| p.percent),
            RuleKind::Fixed => Some(rule.fixed_percent),
            RuleKind::Rpm => None,
        };
        let (note, mut responses) = core.calibration.describe(session, &followers, selected, config.critical_coolant);
        if rule.kind == RuleKind::Rpm {
            for row in &mut responses {
                row.can_measure = false;
            }
        }
        data.set_fan_responses(self.responses.show(responses));
        data.set_calibration_note(note);
        data.set_calibrating_fan(session.state().and_then(|s| s.calibrating_fan.as_deref()).unwrap_or_default().into());
        self.show_curve(core, window, config, &profile, &part, rule);
    }

    /// The parts of the only controller, in a row above the curve: whatever shares one speed stands together.
    fn show_parts(
        &mut self,
        core: &Core,
        stills: &mut Stills,
        window: &MainWindow,
        profile: &CoolingProfile,
        hardware: &SystemState,
        part: &Part,
    ) {
        let data = window.global::<CoolingData>();
        let (names, state) = (core.session.names(), core.session.state());
        let (pumps, fans): (Vec<&ChannelState>, Vec<_>) = hardware.channels.iter().partition(|c| c.kind == ChannelKind::Pump);
        let (own, others): (Vec<&ChannelState>, Vec<_>) = fans.iter().copied().partition(|c| origin::has_own_rule(profile, c));
        // A named group remains selectable before it has a rule, including when opened from Home.
        let in_group = |c: &&ChannelState| crate::logic::groups::group_of(core.session.groups(), c).is_some();
        let (ruled, others): (Vec<&ChannelState>, Vec<_>) = others.into_iter().partition(in_group);
        let pump = if pumps.len() > 1 { "Pumps" } else { "Pump" };
        let common = if (own.is_empty() && ruled.is_empty()) || others.is_empty() { "All fans" } else { "Other fans" };
        let single = |c: &ChannelState| (Part::of(c).id(), names.channel(&c.device_id, &c.key));
        // The common rule stays within reach even when no fan follows it.
        let mut groups = vec![(speeds::PUMPS.to_string(), pump.to_string(), pumps), (speeds::FANS.into(), common.into(), others.clone())];
        groups.retain(|(id, _, channels)| !channels.is_empty() || (id == speeds::FANS && !fans.is_empty()));
        for group in core.session.groups() {
            let fans: Vec<_> = fans_of(group, hardware).into_iter().filter(|fan| ruled.iter().any(|c| std::ptr::eq(*c, *fan))).collect();
            if !fans.is_empty() || matches!(part, Part::Group(g) if g.id == group.id) || profile.groups.contains_key(&group.id) {
                groups.push((Part::Group(group.clone()).id(), group.name.clone(), fans));
            }
        }
        groups.extend(own.iter().map(|c| (single(c).0, single(c).1, vec![*c])));

        let size = if window.global::<Density>().get_compact() { PORTRAIT.0 } else { PORTRAIT.1 };
        let all: Vec<&ChannelState> = groups.iter().flat_map(|(.., channels)| channels.iter().copied()).collect();
        let mut pictures = self.portraits.draw(core, stills, hardware, &all, size, window.scale_factor()).into_iter();
        self.turning.resize_with(groups.len(), Rows::default);
        let chosen = match part {
            Part::Of(_) => speeds::FANS.into(),
            Part::One(_, _, ChannelKind::Pump) => speeds::PUMPS.into(),
            part => part.id(),
        };
        data.set_group(index(groups.iter().position(|(id, ..)| *id == chosen)));
        let rows: Vec<SpeedGroup> = groups
            .into_iter()
            .zip(&self.turning)
            .map(|((id, name, channels), rows)| {
                // What was measured is only shown while it is fresh.
                let now = |c: &ChannelState| state?.channels.iter().find(|now| now.device_id == c.device_id && now.key == c.key);
                let parts = channels.iter().map(|c| TurningPart {
                    picture: pictures.next().unwrap_or_default(),
                    speed: now(c).and_then(|c| c.rpm).map(|rpm| units::number(rpm.into(), 0)).unwrap_or_default(),
                    is_pump: c.kind == ChannelKind::Pump,
                    is_stuck: now(c).is_some_and(hardware::is_stuck),
                });
                let count = channels.len();
                let spoken = if count > 1 { format!("{name}, {}", names::count(count, "fan")) } else { name.clone() };
                SpeedGroup { id, name, spoken, parts: rows.show(parts) }
            })
            .collect();
        data.set_groups(self.groups.show(rows));
        // Nothing to single out when there is only one.
        let without = fans
            .iter()
            .filter(|c| fans.len() > 1 && !origin::has_own_rule(profile, c))
            .map(|c| single(c))
            .map(|(id, name)| choice(id, name, ""));
        // First of all whole groups, which is what most people want.
        let is_other = |fan: &&ChannelState| !origin::has_own_rule(profile, fan);
        let whole = core.session.groups().iter().filter(|group| !profile.groups.contains_key(&group.id));
        let whole = whole.map(|group| (group, fans_of(group, hardware).iter().filter(|fan| is_other(fan)).count()));
        let whole = whole.filter(|(_, count)| *count > 0 && *count < fans.len());
        let whole = whole.map(|(group, count)| choice(Part::Group(group.clone()).id(), group.name.as_str(), names::count(count, "fan")));
        data.set_single_fans(self.single_fans.show(whole.chain(without).collect::<Vec<_>>()));
    }

    /// What the other parts do at the same temperatures, to compare with. Only those that can be drawn on the same axis.
    fn other_curves(&self, core: &Core, profile: &CoolingProfile, part: &Part, rule: &ChannelRule, range: Range) -> Vec<OtherCurve> {
        let Some(hardware) = core.session.hardware().filter(|h| hardware::controllers(h).len() == 1) else { return Vec::new() };
        let names = core.session.names();
        let own = hardware.channels.iter().filter(|c| c.kind == ChannelKind::Fan && origin::has_own_rule(profile, c)).map(Part::of);
        let has = |kind| hardware.channels.iter().any(|c| c.kind == kind);
        let common = [(Part::Pumps, ChannelKind::Pump), (Part::Fans, ChannelKind::Fan)].into_iter().filter(|(_, kind)| has(*kind));
        let whole = core.session.groups().iter().filter(|group| profile.groups.contains_key(&group.id)).cloned().map(Part::Group);
        let others = common.map(|(part, _)| part).chain(whole).chain(own).filter(|other| other != part);
        let curve = |other: Part| {
            let (_, its) = other.rule(profile);
            let points = match its.kind {
                RuleKind::Fixed => vec![CurvePoint::new(range.from, its.fixed_percent)],
                RuleKind::Curve if its.sensor_id == rule.sensor_id => its.points.clone(),
                RuleKind::Curve | RuleKind::Rpm => return None,
            };
            let sheet = Sheet { points: &points, range, fahrenheit: false, read_only: true };
            let name = if other == Part::Pumps { "Pump".into() } else { other.name(names) };
            let name = if its.kind == RuleKind::Fixed { format!("{name} {}%", its.fixed_percent) } else { name };
            Some(OtherCurve { line: draw(&sheet).0, name, y: sheet.part(*points.first()?).1 })
        };
        others.filter_map(curve).take(MOST_OTHERS).collect()
    }

    fn show_curve(
        &mut self,
        core: &Core,
        window: &MainWindow,
        config: &CoolingConfig,
        profile: &CoolingProfile,
        part: &Part,
        rule: &ChannelRule,
    ) {
        let data = window.global::<CurveData>();
        let fahrenheit = core.session.fahrenheit();
        let least = part.least();
        let range = Range { from: self.axis.from, to: self.axis.to, least };
        data.set_axis_from(units::from_celsius(range.from, fahrenheit) as f32);
        data.set_axis_to(units::from_celsius(range.to, fahrenheit) as f32);
        let sheet = Sheet { points: &rule.points, range, fahrenheit, read_only: profile.built_in };
        let count = rule.points.len();
        let describe = |p: &CurvePoint| format!("{}  ·  {}%", units::temperature(p.temperature, fahrenheit, 0), p.percent);
        let bubble = |at: (f32, f32), text: String, strong| Bubble { shown: true, x: at.0, y: at.1, text, strong };

        data.set_points(self.points.show(rule.points.iter().enumerate().map(|(i, p)| {
            let (x, y) = sheet.part(*p);
            let spoken = format!("Point {} of {count}: {}, {} percent", i + 1, units::temperature(p.temperature, fahrenheit, 0), p.percent);
            Dot { x, y, spoken }
        })));
        data.set_others(self.others.show(self.other_curves(core, profile, part, rule, range)));
        let (line, area) = draw(&sheet);
        data.set_line(line);
        data.set_area(area);
        data.set_read_only(profile.built_in);
        data.set_selected(index(self.editor.selected()));
        data.set_hot(index(self.editor.hot()));
        data.set_least(f32::from(least) / 100.0);
        data.set_least_text(format!("The pump never runs below {MIN_PUMP_PERCENT}%"));

        // Only drawn when the curve follows the coolant itself: the limit means nothing on another sensor's axis.
        let limit = (window.global::<CoolingData>().get_has_coolant()
            && hardware::is_coolant(&rule.sensor_id)
            && config.critical_coolant < range.to)
            .then(|| sheet.part(CurvePoint::new(config.critical_coolant, 0)).0);
        data.set_limit(limit.unwrap_or(1.0));
        data.set_limit_text("Full speed".into());

        let sensor = match (core.session.hardware(), part.device()) {
            (Some(hardware), Some(device)) => hardware::sensor_for(hardware, device, &rule.sensor_id),
            _ => rule.sensor_id.as_str().into(),
        };
        let now = core.session.readings().get(&sensor).filter(|t| (range.from..=range.to).contains(t) && count > 0);
        let now = now.map(|t| (t, core.parts.profiles.evaluate(&rule.points, t).max(least)));
        let now_at = now.map(|(t, percent)| sheet.part(CurvePoint::new(t, percent)));
        data.set_now(now.zip(now_at).map_or_else(Bubble::default, |((t, percent), at)| {
            // Tenths only from a sensor that has them.
            let decimals = units::decimals(&rule.sensor_id);
            bubble(at, format!("Now {}  ·  {percent}%", units::temperature(t, fahrenheit, decimals)), false)
        }));

        let ghost = self.editor.ghost().filter(|_| !profile.built_in);
        // The one under the mouse, or else the chosen one, unless the mouse is where a new one could go.
        let spoken_for = self.editor.spoken_for().or_else(|| self.editor.selected().filter(|_| ghost.is_none() && !profile.built_in));
        let chosen = spoken_for.and_then(|i| rule.points.get(i));
        let chosen_at = chosen.or(ghost.as_ref()).map(|p| sheet.part(*p));
        data.set_chosen(match (chosen, ghost, chosen_at) {
            (Some(point), _, Some(at)) => bubble(at, describe(point), true),
            (None, Some(point), Some(at)) => bubble(at, format!("Add {}", describe(&point)), false),
            _ => Bubble::default(),
        });
        let spoken_for = chosen.or(ghost.as_ref());
        data.set_chosen_degrees(
            spoken_for.map(|p| format!("{}°", units::number(units::from_celsius(p.temperature, fahrenheit), 0))).unwrap_or_default(),
        );
        data.set_chosen_percent(spoken_for.map(|p| units::percent(p.percent)).unwrap_or_default());
        data.set_has_ghost(chosen.is_none() && ghost.is_some());
        let (x, y) = ghost.map(|p| sheet.part(p)).unwrap_or_default();
        data.set_ghost(Dot { x, y, spoken: String::new() });

        let plan = Plan { points: rule.points.iter().map(|p| sheet.part(*p)).collect(), now: now_at, chosen: chosen_at, limit };
        self.plan.replace(plan);
        // Every change counts: the labels are placed anew, which takes no time.
        self.revision = self.revision.wrapping_add(1);
        data.set_revision(self.revision);

        // The line below the curve shows the chosen point, or else how to get one.
        let selected = self.editor.selected().and_then(|i| Some((i, rule.points.get(i)?)));
        data.set_has_point(selected.is_some());
        let is_full = count >= MAX_POINTS;
        data.set_hint(if is_full {
            format!("Drag a point to move it. {MAX_POINTS} points are the most a curve can have.")
        } else {
            "Click to add a point. Drag to move it.".into()
        });
        data.set_can_remove(selected.is_some() && count > curve::FEWEST_POINTS);
        if let Some((i, point)) = selected {
            let shown = |celsius| units::from_celsius(celsius, fahrenheit);
            let before = i.checked_sub(1).and_then(|i| rule.points.get(i)).map_or(range.from, |p| p.temperature + curve::GAP);
            let after = rule.points.get(i + 1).map_or(range.to, |p| p.temperature - curve::GAP);
            data.set_point_title(format!("Point {} of {count}", i + 1));
            let (coldest, hottest) = (shown(before).ceil() as i32, shown(after).floor() as i32);
            data.set_point_degrees(number(shown(point.temperature).round() as i32, coldest, hottest, units::symbol(fahrenheit)));
            data.set_point_percent(number(point.percent.into(), least.into(), 100, "%"));
        }
    }
}

/// What stands between the temperature and the speed of a point.
fn runs_at(part: &Part, followers: usize, names: Names<'_>) -> String {
    match part {
        Part::Pumps if followers > 1 => "the pumps run at".into(),
        Part::Pumps => "the pump runs at".into(),
        Part::Fans | Part::Of(_) | Part::Group(_) => "the fans run at".into(),
        Part::One(..) => format!("{} runs at", part.name(names)),
    }
}

/// Everything that turns, below the controller it hangs on.
fn rows(
    profile: &CoolingProfile,
    hardware: &SystemState,
    controllers: &[Controller<'_>],
    groups: &[FanGroup],
    names: Names<'_>,
    state: Option<&SystemState>,
    fahrenheit: bool,
) -> Vec<SpeedRow> {
    let count = |part: Part| part.followers(profile, hardware).len();
    let common = |part: Part, name: &str, number: usize, all: usize| SpeedRow {
        id: part.id(),
        name: name.into(),
        speed: if number == all { number.to_string() } else { format!("{number} of {all}") },
        spoken: format!("{name}: {number} of {all} follow this"),
        can_choose: true,
        ..Default::default()
    };
    let of = |kind| hardware.channels.iter().filter(|c| c.kind == kind).count();
    let (fans, pumps) = (of(ChannelKind::Fan), of(ChannelKind::Pump));
    let mut rows = vec![common(Part::Fans, "All fans", count(Part::Fans), fans)];
    // A single pump is in the list anyway.
    if pumps > 1 {
        rows.push(common(Part::Pumps, "All pumps", count(Part::Pumps), pumps));
    }
    for group in groups {
        let part = Part::Group(group.clone());
        let has_own = part.has_own(profile);
        let count = names::count(fans_of(group, hardware).len(), "fan");
        rows.push(SpeedRow {
            id: part.id(),
            spoken: format!("{}, {count}{}", group.name, if has_own { ", with a speed of their own" } else { "" }),
            name: group.name.as_str().into(),
            speed: count,
            has_own,
            can_choose: true,
            ..Default::default()
        });
    }
    for controller in controllers {
        let part = Part::Of(controller.id.into());
        let has_own = part.rule(profile).0 == Origin::Own;
        let name = names.device(controller.id);
        let coolant = state.and_then(|s| s.values.get(&hardware::coolant_id(controller.id)));
        let coolant = coolant.map(|c| units::temperature(*c, fahrenheit, 1)).unwrap_or_default();
        let fans = controller.channels.iter().filter(|c| c.kind == ChannelKind::Fan).count();
        rows.push(SpeedRow {
            id: part.id(),
            spoken: [name.as_str(), if has_own { "its fans have a speed of their own" } else { "" }, &coolant]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            name,
            speed: coolant,
            is_head: true,
            has_own,
            can_choose: fans > 1,
            ..Default::default()
        });
        for channel in &controller.channels {
            // The only pump and the rule for all pumps are the same thing.
            let is_only_pump = channel.kind == ChannelKind::Pump && pumps == 1;
            let is_own = origin::has_own_rule(profile, channel);
            let has_own = is_own && !is_only_pump;
            let id = if is_only_pump && !is_own { Part::Pumps.id() } else { Part::of(channel).id() };
            let name = names.channel(&channel.device_id, &channel.key);
            // What was measured is only shown while it is fresh.
            let now = state.and_then(|s| s.channels.iter().find(|c| c.device_id == channel.device_id && c.key == channel.key));
            let is_stuck = now.is_some_and(hardware::is_stuck);
            let speed = match now.map(|c| c.rpm) {
                None => String::new(),
                Some(None) => "No signal".into(),
                Some(Some(0)) if is_stuck => "Not turning".into(),
                Some(Some(0)) => "Stopped".into(),
                Some(Some(rpm)) => units::speed(rpm),
            };
            let percent = now.and_then(|c| c.duty.or(c.target)).map(units::percent).unwrap_or_default();
            let own = if has_own { ", has a speed of its own" } else { "" };
            rows.push(SpeedRow {
                id,
                spoken: format!("{name}: {speed}, {percent}{own}"),
                name,
                speed,
                percent,
                has_own,
                is_stuck,
                can_choose: true,
                is_head: false,
            });
        }
    }
    rows
}

pub fn number(value: i32, least: i32, most: i32, unit: impl Into<String>) -> Number {
    Number { value, least, most, unit: unit.into(), step: 1, is_clock: false }
}

fn spot(at: &PlotSpot) -> Spot {
    Spot { x: at.x, y: at.y, width: at.width, height: at.height }
}

/// The curve as path commands on a field of 1000 by 1000: flat before the first point and after the last, exactly as the service
/// reads it. And the same once more, closed along the bottom.
fn draw(sheet: &Sheet<'_>) -> (String, String) {
    let (Some(first), Some(last)) = (sheet.points.first(), sheet.points.last()) else { return Default::default() };
    let ends = |at: CurvePoint, x: f32| (x, sheet.part(at).1);
    let corners = std::iter::once(ends(*first, 0.0)).chain(sheet.points.iter().map(|p| sheet.part(*p))).chain([ends(*last, 1.0)]);
    let mut line = String::new();
    for (i, (x, y)) in corners.enumerate() {
        // Writing to a string never fails.
        let _ = write!(line, "{}{:.1} {:.1} ", if i == 0 { 'M' } else { 'L' }, x * 1000.0, (1.0 - y) * 1000.0);
    }
    let area = format!("{line}L1000 1000 L0 1000 Z");
    (line, area)
}

fn has_room(cx: &mut Cx<'_>) -> bool {
    let has_room = cx.core.session.cooling().is_some_and(|c| c.profiles.len() < MAX_PROFILES);
    if !has_room && cx.core.session.can_change() {
        cx.shell.complain(format!("noCUE keeps up to {MAX_PROFILES} profiles of your own. Delete one you don't need any more first."));
    }
    has_room
}

/// It is used right away: by the scene that is being changed, or usually.
fn add_profile(cx: &mut Cx<'_>, source: CoolingProfile, name: String) {
    let (now, session) = (cx.now(), &mut cx.core.session);
    let Some(id) = session.cooling().map(profiles::free_id) else { return };
    let scene = session.profile_scene().map(|scene| scene.id.clone());
    session.change_profiles(now, |config, scenes| {
        config.profiles.push(CoolingProfile { id: id.clone(), name, built_in: false, ..source });
        if let Some(scene) = scene {
            if let Some(scene) = scenes.iter_mut().find(|s| s.id == scene) {
                scene.profile_id = Some(id);
            }
        } else {
            config.active_profile_id = id;
        }
    });
}

fn ask_for_name(
    cx: &mut Cx<'_>,
    title: impl Into<String>,
    text: &str,
    accept: &'static str,
    value: String,
    own_id: Option<String>,
    then: impl FnOnce(&mut App, String) + 'static,
) {
    let catalog = cx.core.parts.profiles.clone();
    let Some(config) = cx.core.session.cooling().cloned() else { return };
    cx.shell.ask(Question {
        title: title.into(),
        text: text.into(),
        accept,
        body: Body::Name {
            label: "Name",
            value,
            problem: Box::new(move |name| profiles::problem_with(&*catalog, &config, name, own_id.as_deref())),
        },
        then: Box::new(move |app, body| {
            if let Body::Name { value, .. } = body {
                then(app, value.trim().to_string());
            }
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        demo::{data, service::Case},
        tests::scene,
    };
    use nocue_window::{Page, QuestionData, ShellData, WhoseData};

    #[test]
    fn no_coolant_hides_its_limit_and_curve_marker() {
        let demo = scene(Case::OnlyMemory);
        demo.act(|app| app.go_to(Page::Cooling));
        assert!(!demo.window.global::<CoolingData>().get_has_coolant());
        assert_eq!(demo.window.global::<CurveData>().get_limit(), 1.0);
        assert!(!demo.window.global::<CoolingData>().get_fixed_note().contains("coolant"));
    }

    #[test]
    fn a_changed_profile_ends_the_drag_before_it_can_touch_another_curve() {
        let demo = scene(Case::Normal);
        demo.service.set_config(|c| {
            c.cooling.active_profile_id = data::OWN_PROFILE.into();
            let mut second = c.cooling.profiles[0].clone();
            second.id = "user-2".into();
            second.name = "Loud".into();
            second.fans.points[0].percent = 20;
            c.cooling.profiles.push(second);
            c.scenes = data::scenes();
            c.scenes[1].profile_id = Some("user-2".into());
        });
        demo.catch_up();
        demo.act(|app| app.go_to(Page::Cooling));
        let second = demo.service.config().cooling.profiles[1].fans.clone();
        let point = |y| PlotSpot { x: 200.0, y, width: 400.0, height: 400.0 };
        let curve = demo.window.global::<CurveData>();
        curve.invoke_press(point(248.0));
        curve.invoke_move(point(216.0), true);
        demo.window.global::<nocue_window::SceneData>().invoke_choose("game".into());
        demo.pass(1);
        assert_eq!(demo.window.global::<CoolingData>().get_name(), "Loud");
        curve.invoke_move(point(124.0), true);
        curve.invoke_release();
        demo.pass(1);
        assert_eq!(demo.service.config().cooling.profiles[1].fans, second);
    }

    #[test]
    fn accepting_a_copy_requires_the_original_profile_and_scene() {
        let demo = scene(Case::Normal);
        demo.service.set_config(|c| c.scenes = data::scenes());
        demo.act(|app| app.go_to(Page::Cooling));
        let question = demo.window.global::<QuestionData>();
        let cooling = demo.window.global::<CoolingData>();
        cooling.invoke_set_fixed(40);
        assert!(question.get_open());
        demo.act(|app| app.choose_whose("game"));
        question.invoke_accepted();
        demo.catch_up();
        assert_eq!(demo.service.config().cooling.profiles.len(), 1);
        assert!(demo.window.global::<ShellData>().get_notice().contains("changed"));
    }

    #[test]
    fn undo_restores_scene_references_after_service_normalization() {
        let demo = scene(Case::Normal);
        demo.service.set_config(|c| c.scenes = data::scenes());
        demo.act(|app| app.go_to(Page::Cooling));
        demo.window.global::<WhoseData>().invoke_choose("game".into());
        let cooling = demo.window.global::<CoolingData>();
        cooling.invoke_copy();
        let copy = demo.service.config().scenes[1].profile_id.clone();
        assert_ne!(copy.as_deref(), Some("performance"));
        cooling.invoke_delete();
        let question = demo.window.global::<QuestionData>();
        assert!(question.get_text().contains("Game"));
        question.invoke_accepted();
        assert_eq!(demo.service.config().scenes[1].profile_id, None);
        cooling.invoke_undo();
        assert_eq!(demo.service.config().scenes[1].profile_id, copy);
        cooling.invoke_undo();
        assert_eq!(demo.service.config().scenes[1].profile_id.as_deref(), Some("performance"));
    }
}
