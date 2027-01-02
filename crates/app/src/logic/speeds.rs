// SPDX-License-Identifier: GPL-3.0-or-later
//! What is being set up on the cooling page: the pumps, all fans, the fans of one controller, or a single one. Whose rule that has now,
//! which sensor decides, and the way back to doing what the others do.

use nocue_core::{
    config::{ChannelRule, CoolingProfile, FanGroup, RuleKind, channel_key},
    device::{ChannelKind, MIN_PUMP_PERCENT},
    sensor::SensorKind,
    state::{ChannelState, CoolingStatus, SystemState},
};

use super::{
    hardware,
    names::{self, Names},
    origin::{self, Origin},
    session::Session,
    units,
};

/// Stand for all of them. No device has such an id.
pub const PUMPS: &str = "*pumps";
pub const FANS: &str = "*fans";
/// Stands in front of the id of a group of fans.
pub const GROUP: &str = "#";

/// The closest rule counts: that of a fan itself, then that of the group it is in, then the one for all fans of its controller, and then the
/// one for all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Part {
    Pumps,
    #[default]
    Fans,
    /// All fans of one controller.
    Of(String),
    /// Fans that the user has put together.
    Group(FanGroup),
    /// A single channel: its controller and its key.
    One(String, String, ChannelKind),
}

impl Part {
    pub fn id(&self) -> String {
        match self {
            Part::Pumps => PUMPS.into(),
            Part::Fans => FANS.into(),
            Part::Of(device) => device.clone(),
            Part::Group(group) => format!("{GROUP}{}", group.id),
            Part::One(device, key, _) => channel_key(device, key),
        }
    }

    pub fn from_id(id: &str, hardware: Option<&SystemState>, groups: &[FanGroup]) -> Self {
        if let Some(group) = id.strip_prefix(GROUP) {
            return groups.iter().find(|g| g.id == group).map_or(Part::Fans, |group| Part::Group(group.clone()));
        }
        match (id, id.split_once('/')) {
            (PUMPS, _) => Part::Pumps,
            (FANS, _) => Part::Fans,
            (_, None) => Part::Of(id.into()),
            (_, Some((device, key))) => {
                let channel = hardware.and_then(|h| h.channels.iter().find(|c| c.device_id == device && c.key == key));
                Part::One(device.into(), key.into(), channel.map_or(ChannelKind::Fan, |c| c.kind))
            }
        }
    }

    pub fn of(channel: &ChannelState) -> Self {
        Part::One(channel.device_id.clone(), channel.key.clone(), channel.kind)
    }

    /// Everything about one controller. One without fans has only its pump to show.
    pub fn of_controller(device: &str, hardware: Option<&SystemState>) -> Self {
        let channels = || hardware.into_iter().flat_map(|h| &h.channels).filter(|c| c.device_id == device);
        let has_fans = channels().any(|c| c.kind == ChannelKind::Fan);
        channels().next().filter(|_| !has_fans).map_or_else(|| Part::Of(device.into()), Part::of)
    }

    /// The controller it is about, if it is about one.
    pub fn device(&self) -> Option<&str> {
        match self {
            Part::Pumps | Part::Fans | Part::Group(_) => None,
            Part::Of(device) | Part::One(device, ..) => Some(device),
        }
    }

    /// The same, as far as it is still there. With only one controller, or only one pump, there is no difference between its own rule and
    /// the common one. Then it is the one that really counts.
    pub fn really(&self, profile: Option<&CoolingProfile>, hardware: &SystemState) -> Self {
        let controllers = hardware::controllers(hardware);
        let own = |part: Part| if profile.is_some_and(|p| p.overrides.contains_key(&part.id())) { Some(part) } else { None };
        let mut pumps = hardware.channels.iter().filter(|c| c.kind == ChannelKind::Pump);
        let only_pump = pumps.next().filter(|_| pumps.next().is_none()).map(Part::of);
        match (self, controllers.as_slice()) {
            (Part::Fans, [only]) => own(Part::Of(only.id.into())).unwrap_or(Part::Fans),
            (Part::Of(device), [only]) if device == only.id => own(self.clone()).unwrap_or(Part::Fans),
            (Part::Pumps, _) => only_pump.and_then(own).unwrap_or(Part::Pumps),
            (part, _) if Some(part) == only_pump.as_ref() => own(part.clone()).unwrap_or(Part::Pumps),
            (Part::Of(device), all) if !all.is_empty() && all.iter().all(|c| c.id != device) => Part::Fans,
            (part, _) => part.clone(),
        }
    }

    /// The rule that counts for it, and whose it is.
    pub fn rule<'a>(&self, profile: &'a CoolingProfile) -> (Origin, &'a ChannelRule) {
        match self {
            Part::Pumps => (Origin::Common, &profile.pump),
            Part::Fans => (Origin::Common, &profile.fans),
            Part::Of(device) => profile.overrides.get(device).map_or((Origin::Common, &profile.fans), |rule| (Origin::Own, rule)),
            // Without a rule of its own it does what its first fan would do.
            Part::Group(group) => match (profile.groups.get(&group.id), group.fans.first().and_then(|fan| fan.split_once('/'))) {
                (Some(rule), _) => (Origin::Own, rule),
                (None, Some((device, _))) => {
                    profile.overrides.get(device).map_or((Origin::Common, &profile.fans), |rule| (Origin::Device, rule))
                }
                (None, None) => (Origin::Common, &profile.fans),
            },
            Part::One(device, key, kind) => origin::rule(profile, device, key, *kind),
        }
    }

    /// Its own rule. If it has none yet, it gets a copy of the one it follows, so that nothing changes by itself.
    pub fn rule_mut<'a>(&self, profile: &'a mut CoolingProfile) -> &'a mut ChannelRule {
        let now = self.rule(profile).1.clone();
        match self {
            Part::Pumps => &mut profile.pump,
            Part::Fans => &mut profile.fans,
            Part::Group(group) => profile.groups.entry(group.id.clone()).or_insert(now),
            Part::Of(_) | Part::One(..) => profile.overrides.entry(self.id()).or_insert(now),
        }
    }

    /// Takes its own rule away again.
    pub fn forget(&self, profile: &mut CoolingProfile) {
        match self {
            Part::Group(group) => profile.groups.remove(&group.id),
            part => profile.overrides.remove(&part.id()),
        };
    }

    pub fn has_own(&self, profile: &CoolingProfile) -> bool {
        match self {
            Part::Group(group) => profile.groups.contains_key(&group.id),
            part => part.rule(profile).0 == Origin::Own,
        }
    }

    fn has_controller_rule(&self, profile: &CoolingProfile) -> bool {
        matches!(self, Part::Group(group) if group.fans.iter().filter_map(|fan| fan.split_once('/')).any(|(id, _)| profile.overrides.contains_key(id)))
    }

    pub fn is_pump(&self) -> bool {
        matches!(self, Part::Pumps | Part::One(_, _, ChannelKind::Pump))
    }

    /// The lowest speed that can be set, in percent.
    pub fn least(&self) -> u8 {
        if self.is_pump() { MIN_PUMP_PERCENT } else { 0 }
    }

    /// The channels that do what this says.
    pub fn followers<'a>(&self, profile: &CoolingProfile, hardware: &'a SystemState) -> Vec<&'a ChannelState> {
        let follows = |c: &ChannelState| {
            let (origin, _) = origin::rule(profile, &c.device_id, &c.key, c.kind);
            match self {
                Part::Pumps => c.kind == ChannelKind::Pump && origin == Origin::Common,
                Part::Fans => c.kind == ChannelKind::Fan && origin == Origin::Common,
                Part::Of(device) => c.kind == ChannelKind::Fan && c.device_id == *device && !matches!(origin, Origin::Own | Origin::Group),
                Part::Group(group) => {
                    c.kind == ChannelKind::Fan && origin != Origin::Own && group.fans.contains(&channel_key(&c.device_id, &c.key))
                }
                Part::One(device, key, _) => c.device_id == *device && c.key == *key,
            }
        };
        hardware.channels.iter().filter(|c| follows(c)).collect()
    }

    /// Read out in front of what can be set for it.
    pub fn name(&self, names: Names<'_>) -> String {
        match self {
            Part::Pumps => "Pump".into(),
            Part::Fans => "All fans".into(),
            Part::Of(device) => format!("Fans of {}", names.device(device)),
            Part::Group(group) => group.name.clone(),
            Part::One(device, key, _) => names.channel(device, key),
        }
    }

    /// The same with the controller it is on, for a PC with several.
    pub fn title(&self, hardware: &SystemState, names: Names<'_>, followers: &[&ChannelState]) -> String {
        match self {
            Part::Pumps => match followers {
                [only] => format!("{}, {}", names.channel(&only.device_id, &only.key), names.device(&only.device_id)),
                _ => "All pumps".into(),
            },
            Part::Fans => "All fans".into(),
            Part::Of(device) => {
                let fans = hardware.channels.iter().filter(|c| c.device_id == *device && c.kind == ChannelKind::Fan).count();
                format!("{}, {}", names.device(device), names::count(fans, "fan"))
            }
            Part::Group(group) => format!("{}, {}", group.name, names::count(group.fans.len(), "fan")),
            Part::One(device, key, _) => format!("{}, {}", names.channel(device, key), names.device(device)),
        }
    }

    /// Whose rule it has, in one sentence, and who else goes by it.
    pub fn source(&self, profile: &CoolingProfile, hardware: &SystemState, names: Names<'_>) -> String {
        let (origin, _) = self.rule(profile);
        let count = self.followers(profile, hardware).len();
        match (self, origin) {
            (Part::Pumps, _) if count == 1 => "The pump goes by this.".into(),
            (Part::Pumps | Part::Fans, _) => {
                let (kind, what) = if self.is_pump() { (ChannelKind::Pump, "pumps") } else { (ChannelKind::Fan, "fans") };
                let all = hardware.channels.iter().filter(|c| c.kind == kind).count();
                match count {
                    _ if count == all => format!("All {all} {what} go by this."),
                    0 => format!("All {what} have a speed of their own, so nothing goes by this now."),
                    _ => {
                        let own = names::list(&own_way(profile, hardware, names, kind));
                        format!("{count} of {all} {what} go by this. With a speed of their own: {own}.")
                    }
                }
            }
            (Part::Of(_) | Part::Group(_), Origin::Own) => match count {
                0 => "Every fan here has a speed of its own, so nothing goes by this now.".into(),
                1 => "1 fan here goes by this, whatever all others do.".into(),
                _ => format!("{count} fans here go by this, whatever all others do."),
            },
            (Part::Group(_), _) if self.has_controller_rule(profile) => {
                "These fans follow their controllers. This shows the first controller's rule. Change it to give the group its own rule."
                    .into()
            }
            (Part::Of(_) | Part::Group(_), _) => "They do the same as all fans. Change something, and only these change.".into(),
            (Part::One(..), Origin::Own) => "It has a speed of its own.".into(),
            (Part::One(..), Origin::Group) => {
                "It does the same as the others in its group. Change something, and only this one changes.".into()
            }
            (Part::One(device, ..), Origin::Device) => {
                format!("It does the same as the other fans of {}. Change something, and only this one changes.", names.device(device))
            }
            (Part::One(_, _, ChannelKind::Pump), _) => "It does the same as all pumps. Change something, and only this one changes.".into(),
            (Part::One(..), _) => "It does the same as all fans. Change something, and only this one changes.".into(),
        }
    }

    /// What the button says that takes its own rule away again.
    pub fn follow_label(&self, profile: &CoolingProfile, hardware: &SystemState, names: Names<'_>) -> String {
        let is_many = hardware::controllers(hardware).len() > 1;
        match self {
            Part::Group(_) if self.has_controller_rule(profile) => "Same as their controllers".into(),
            Part::One(_, _, ChannelKind::Pump) => "Same as all pumps".into(),
            Part::One(device, key, ChannelKind::Fan) if profile.of_groups.contains_key(&channel_key(device, key)) => {
                "Same as its group".into()
            }
            Part::One(device, _, ChannelKind::Fan) if is_many && profile.overrides.contains_key(device) => {
                format!("Same as {}", names.device(device))
            }
            Part::One(..) if !is_many => "Same as the other fans".into(),
            _ => "Same as all fans".into(),
        }
    }

    pub fn fixed_note(&self, followers: usize, percent: u8, has_coolant: bool) -> String {
        match (self.is_pump(), percent) {
            (true, _) => format!("The pump never runs below {MIN_PUMP_PERCENT}%."),
            (false, 0) if !has_coolant && followers == 1 => "At 0% this fan stops.".into(),
            (false, 0) if !has_coolant => "At 0% the fans stop.".into(),
            _ if !has_coolant => "The same speed at any temperature.".into(),
            (false, 0) if followers == 1 => "At 0% this fan stops. It still goes to full speed when the coolant gets too hot.".into(),
            (false, 0) => "At 0% the fans stop. They still go to full speed when the coolant gets too hot.".into(),
            _ => "The same speed at any temperature, except when the coolant gets too hot.".into(),
        }
    }
}

/// Who doesn't go by the rule for all of a kind: whole controllers, and single ones of the others.
fn own_way(profile: &CoolingProfile, hardware: &SystemState, names: Names<'_>, kind: ChannelKind) -> Vec<String> {
    let in_group = |c: &&ChannelState| profile.of_groups.contains_key(&channel_key(&c.device_id, &c.key));
    let mut found = Vec::new();
    if kind == ChannelKind::Fan && hardware.channels.iter().any(|c| in_group(&c)) {
        found.push("groups of fans".to_string());
    }
    for controller in hardware::controllers(hardware) {
        if kind == ChannelKind::Fan && profile.overrides.contains_key(controller.id) {
            found.push(names.device(controller.id));
            continue;
        }
        let own = controller.channels.iter().filter(|c| c.kind == kind && origin::has_own_rule(profile, c));
        found.extend(own.map(|c| names.channel(&c.device_id, &c.key)));
    }
    found
}

/// Which sensor decides at this moment, and what comes out of it. For a single controller only when it isn't the one that was chosen,
/// because the curve shows the rest.
pub fn decides(session: &Session, rule: &ChannelRule, part: &Part, followers: &[&ChannelState]) -> String {
    let Some(state) = session.state() else { return String::new() };
    let is_many = hardware::controllers(state).len() > 1;
    let now = |c: &&ChannelState| state.channels.iter().find(|n| n.device_id == c.device_id && n.key == c.key);
    let channels: Vec<&ChannelState> = followers.iter().filter_map(now).collect();
    let Some(first) = channels.first() else { return String::new() };
    let status = |c: &ChannelState| state.devices.iter().find(|d| d.id == c.device_id).and_then(|d| d.cooling).unwrap_or(state.cooling);
    // With one controller there is nothing to add to what stands above every page then.
    if is_many && channels.iter().any(|c| matches!(status(c), CoolingStatus::Critical | CoolingStatus::Failsafe)) {
        return "At full speed right now, to be safe. The home page says why.".into();
    }
    if rule.kind != RuleKind::Curve {
        return String::new();
    }
    let hardware = session.hardware().unwrap_or(state);
    let wanted = hardware::sensor_for(hardware, &first.device_id, &rule.sensor_id);
    // The plain name and the one with the device mean the same sensor.
    let same = |follows: &str| {
        follows == wanted || follows == rule.sensor_id || hardware::sensor_for(hardware, &first.device_id, follows) == wanted
    };
    let Some(follows) = first.follows.as_deref() else { return String::new() };
    let read = |id: &str| {
        let id = hardware::sensor_for(hardware, &first.device_id, id);
        let kind = hardware.sensors.iter().find(|s| s.id == *id).map_or(SensorKind::Temperature, |s| s.kind);
        state.values.get(&*id).map(|value| units::reading(&id, *value, kind, session.fahrenheit()))
    };
    let names = session.names();
    if !same(follows) {
        let instead = names.sensor_of_fans(follows);
        let reading = read(follows).map(|t| format!(" ({t})")).unwrap_or_default();
        return format!("{} isn't reporting, so it goes by this instead: {instead}{reading}.", names.sensor_of_fans(&rule.sensor_id));
    }
    let is_one = matches!(part, Part::One(..)) || channels.len() == 1;
    let duties = channels.iter().filter_map(|c| c.target.or(c.duty));
    let (least, most) = (duties.clone().min(), duties.max());
    match (is_many, read(follows), least, most) {
        // Each fan of several coolers may have another coolant.
        (true, Some(reading), Some(least), Some(most)) if is_one || least == most => {
            format!("Right now: {} at {reading}, which makes {}.", names.sensor_of_fans(follows), units::percent(most))
        }
        (true, _, Some(least), Some(most)) => format!("Right now: {} to {}.", units::percent(least), units::percent(most)),
        _ => String::new(),
    }
}

/// Says which rules are there for fans that aren't. Empty when there are none.
pub fn absent(profile: &CoolingProfile, hardware: &SystemState, names: Names<'_>) -> String {
    // Built-in ones have none, and nothing is missing as long as nobody knows what is plugged in.
    if hardware.channels.is_empty() || profile.built_in {
        return String::new();
    }
    let name = |key: &String| match key.split_once('/') {
        Some((device, channel)) => format!("{} of {}", names.channel(device, channel), names.device(device)),
        None if key.parse::<u8>().is_ok() => format!("Fan {key}"),
        None => names.device(key),
    };
    let absent: Vec<String> = origin::absent_rules(profile, hardware).iter().map(name).collect();
    let (is, has, it) = match absent.len() {
        0 => return String::new(),
        1 => ("isn't", "has", "it's"),
        _ => ("aren't", "have", "they're"),
    };
    format!("{} {is} plugged in now, but still {has} a speed of its own here for when {it} back.", names::list(&absent))
}

#[cfg(test)]
mod tests {
    use nocue_core::state::DeviceState;

    use super::*;
    use crate::demo::service;

    fn channel(device: &str, index: u8) -> ChannelState {
        let kind = if index == 0 { ChannelKind::Pump } else { ChannelKind::Fan };
        let name = if index == 0 { "Pump".into() } else { format!("Fan {index}") };
        ChannelState { device_id: device.into(), index, key: index.to_string(), kind, name, ..service::channel() }
    }

    /// Controllers with a pump and three fans, except for the last one, which has only fans.
    fn hardware(controllers: &[&str]) -> SystemState {
        let last = if controllers.len() > 1 { controllers.last() } else { None };
        SystemState {
            devices: controllers.iter().map(|id| DeviceState { id: (*id).into(), name: (*id).into(), ..service::device() }).collect(),
            channels: controllers.iter().flat_map(|id| (u8::from(last == Some(id))..=3).map(move |index| channel(id, index))).collect(),
            ..Default::default()
        }
    }

    fn profile(own: &[&str]) -> CoolingProfile {
        CoolingProfile { overrides: own.iter().map(|key| ((*key).to_string(), ChannelRule::default())).collect(), ..Default::default() }
    }

    fn names(hardware: &SystemState) -> Names<'_> {
        Names { own: None, hardware: Some(hardware) }
    }

    fn one(device: &str, index: u8) -> Part {
        Part::of(&channel(device, index))
    }

    #[test]
    fn an_id_leads_back_to_its_part() {
        let hardware = hardware(&["Hub", "Case"]);
        for part in [Part::Pumps, Part::Fans, Part::Of("Hub".into()), one("Hub", 0), one("Case", 2)] {
            assert_eq!(Part::from_id(&part.id(), Some(&hardware), &[]), part);
        }
        assert_eq!(Part::of_controller("Hub", Some(&hardware)), Part::Of("Hub".into()));
        let mut pump = hardware;
        pump.channels.truncate(1);
        assert_eq!(Part::of_controller("Hub", Some(&pump)), one("Hub", 0), "there is nothing else on it");
    }

    #[test]
    fn with_one_controller_its_own_rule_and_the_common_one_are_the_same() {
        let small = hardware(&["Hub"]);
        let really = |part: Part, own: &[&str], hardware: &SystemState| part.really(Some(&profile(own)), hardware);
        assert_eq!(really(Part::Of("Hub".into()), &[], &small), Part::Fans);
        assert_eq!(really(Part::Fans, &["Hub"], &small), Part::Of("Hub".into()), "it hides the common one, so this is what counts");
        assert_eq!((really(one("Hub", 0), &[], &small), really(Part::Pumps, &["Hub/0"], &small)), (Part::Pumps, one("Hub", 0)));
        assert_eq!(really(one("Hub", 2), &[], &small), one("Hub", 2));
        let large = hardware(&["Hub", "Case"]);
        assert_eq!(really(Part::Of("Hub".into()), &[], &large), Part::Of("Hub".into()));
        assert_eq!(really(Part::Of("Gone".into()), &[], &large), Part::Fans);
        assert_eq!(really(Part::Of("Gone".into()), &[], &SystemState::default()), Part::Of("Gone".into()), "nobody knows yet");
    }

    #[test]
    fn it_says_who_goes_by_a_rule_and_who_does_not() {
        let hardware = hardware(&["Hub", "Pool", "Case"]);
        let source = |part: Part, own: &[&str]| part.source(&profile(own), &hardware, names(&hardware));
        assert_eq!(source(Part::Fans, &[]), "All 9 fans go by this.");
        assert_eq!(source(Part::Fans, &["Case", "Hub/2"]), "5 of 9 fans go by this. With a speed of their own: Fan 2 and Case.");
        assert_eq!(source(Part::Fans, &["Hub", "Pool", "Case"]), "All fans have a speed of their own, so nothing goes by this now.");
        assert_eq!(source(Part::Pumps, &[]), "All 2 pumps go by this.");
        assert_eq!(source(Part::Pumps, &["Pool/0"]), "The pump goes by this.");
        assert_eq!(source(Part::Of("Hub".into()), &["Hub", "Hub/1"]), "2 fans here go by this, whatever all others do.");
        assert_eq!(source(Part::Of("Hub".into()), &["Hub", "Hub/1", "Hub/2"]), "1 fan here goes by this, whatever all others do.");
        let starts = |part: Part, own: &[&str], start: &str| assert!(source(part, own).starts_with(start), "{start}");
        starts(Part::Of("Hub".into()), &[], "They do the same as all fans.");
        starts(one("Hub", 1), &["Hub"], "It does the same as the other fans of Hub.");
        starts(one("Hub", 1), &["Hub/1"], "It has a speed of its own.");
        starts(one("Hub", 1), &[], "It does the same as all fans.");
        starts(one("Hub", 0), &["Hub"], "It does the same as all pumps.");
    }

    #[test]
    fn a_group_can_borrow_a_rule_from_one_of_several_controllers() {
        let hardware = hardware(&["Hub", "Case"]);
        let mut profile = profile(&["Case"]);
        profile.fans.fixed_percent = 40;
        for (first, second, origin) in [("Case/1", "Hub/2", Origin::Device), ("Hub/2", "Case/1", Origin::Common)] {
            let group = Part::Group(FanGroup { id: "front".into(), fans: vec![first.into(), second.into()], ..Default::default() });
            assert_eq!(group.rule(&profile).0, origin);
            assert!(!group.has_own(&profile));
            assert!(group.source(&profile, &hardware, names(&hardware)).contains("follow their controllers"));
            group.rule_mut(&mut profile).fixed_percent = 50;
            assert_eq!(group.rule(&profile).0, Origin::Own);
            assert_eq!(group.follow_label(&profile, &hardware, names(&hardware)), "Same as their controllers");
            group.forget(&mut profile);
        }
    }

    #[test]
    fn the_way_back_says_where_it_leads() {
        let (small, large) = (hardware(&["Hub"]), hardware(&["Hub", "Case"]));
        let label = |part: Part, own: &[&str], hardware: &SystemState| part.follow_label(&profile(own), hardware, names(hardware));
        assert_eq!(label(one("Hub", 1), &["Hub/1"], &small), "Same as the other fans");
        assert_eq!(label(one("Hub", 1), &["Hub/1"], &large), "Same as all fans");
        assert_eq!(label(one("Hub", 1), &["Hub/1", "Hub"], &large), "Same as Hub");
        assert_eq!(label(one("Hub", 0), &["Hub/0", "Hub"], &large), "Same as all pumps");
    }

    #[test]
    fn rules_without_a_fan_are_not_hidden() {
        let hardware = hardware(&["Hub"]);
        let say = |own: &[&str]| absent(&profile(own), &hardware, names(&hardware));
        assert_eq!(say(&["Hub/1", "Hub"]), "");
        assert_eq!(say(&["Hub/7"]), "Fan 7 of Hub isn't plugged in now, but still has a speed of its own here for when it's back.");
        assert!(say(&["Hub/7", "old:1/2"]).starts_with("Fan 7 of Hub and Fan 2 of Old aren't plugged in now, but still have"));
        assert_eq!(absent(&profile(&["Hub/7"]), &SystemState::default(), Names::default()), "", "nobody knows yet");
    }
}
