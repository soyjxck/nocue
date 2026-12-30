// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the fans are: on the radiator of a cooler, together somewhere in the case, or nobody has said yet. No controller knows that, only the
//! user does.

use nocue_core::{
    config::{FanGroup, channel_key},
    device::ChannelKind,
    state::{ChannelState, SystemState},
};

use super::{
    hardware,
    names::{self, Names},
};

/// Names that fit most cases, in the order in which most people have fans there.
const PLACES: [&str; 5] = ["Front", "Top", "Back", "Bottom", "Side"];
const RADIATOR: &str = "Radiator";
/// As many fans as anybody has on a radiator that nobody knows the size of.
const USUAL_ROOM: usize = 3;

/// What stands together in the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cluster<'a> {
    /// The group, or its first one. Empty for what is in none.
    pub group: String,
    /// The controller, if all of it hangs on one.
    pub device: Option<&'a str>,
    /// What it is called when it isn't alone.
    pub name: String,
    pub pumps: Vec<&'a ChannelState>,
    /// What is on each of the radiators that these pumps push the liquid through.
    pub radiators: Vec<Vec<&'a ChannelState>>,
    /// How many fans such a radiator has room for in one row, if that is known.
    pub room: Option<usize>,
    /// Fans that are on no radiator.
    pub fans: Vec<&'a ChannelState>,
}

impl<'a> Cluster<'a> {
    /// In the order in which they are drawn.
    pub fn channels(&self) -> impl Iterator<Item = &'a ChannelState> {
        self.pumps.iter().chain(self.radiators.iter().flatten()).chain(&self.fans).copied()
    }
}

fn is_fan(channel: &ChannelState) -> bool {
    channel.kind == ChannelKind::Fan
}

fn key(channel: &ChannelState) -> String {
    channel_key(&channel.device_id, &channel.key)
}

/// The fans of a group that are plugged in, in their order.
pub fn fans_of<'a>(group: &FanGroup, state: &'a SystemState) -> Vec<&'a ChannelState> {
    group.fans.iter().filter_map(|fan| state.channels.iter().find(|c| is_fan(c) && key(c) == *fan)).collect()
}

pub fn group_of<'a>(groups: &'a [FanGroup], channel: &ChannelState) -> Option<&'a FanGroup> {
    let key = key(channel);
    groups.iter().find(|group| group.fans.contains(&key))
}

/// All pumps and fans by where they are. Everything is in it once.
pub fn clusters<'a>(state: &'a SystemState, groups: &[FanGroup], names: Names<'_>) -> Vec<Cluster<'a>> {
    let mut all = Vec::new();
    let mut is_placed = vec![false; state.channels.len()];
    let mut place = |channels: &[&ChannelState]| {
        for (placed, channel) in is_placed.iter_mut().zip(&state.channels) {
            *placed |= channels.iter().any(|c| std::ptr::eq(*c, channel));
        }
    };
    let controllers = hardware::controllers(state);
    for controller in &controllers {
        let (pumps, fans): (Vec<_>, Vec<_>) = controller.channels.iter().copied().partition(|c| !is_fan(c));
        if pumps.is_empty() {
            continue;
        }
        let room = room(controller.id, state, names);
        let own = || groups.iter().filter(|group| group.radiator_of.as_deref() == Some(controller.id));
        let mounted: Vec<_> = own().map(|group| (group, fans_of(group, state))).filter(|(_, fans)| !fans.is_empty()).collect();
        let group = mounted.first().map(|(g, _)| g.id.clone()).unwrap_or_default();
        let mut radiators: Vec<_> = mounted.into_iter().map(|(_, fans)| fans).collect();
        // As long as nobody has said anything, a few fans on the controller of a pump are most likely on its radiator.
        let mut unplaced = Vec::new();
        if groups.is_empty() && !fans.is_empty() {
            if fans.len() <= room.unwrap_or(USUAL_ROOM) {
                radiators.push(fans);
            } else {
                // Keep the controller together without claiming any fan is mounted on the radiator.
                unplaced = fans;
            }
        }
        let cluster =
            Cluster { group, device: Some(controller.id), name: names.device(controller.id), pumps, radiators, room, fans: unplaced };
        place(&cluster.channels().collect::<Vec<_>>());
        all.push(cluster);
    }
    let is_there = |group: &&FanGroup| !group.radiator_of.as_ref().is_some_and(|id| all.iter().any(|c| c.device == Some(id.as_str())));
    let in_case: Vec<_> = groups.iter().filter(is_there).map(|group| (group, fans_of(group, state))).collect();
    for (group, fans) in in_case.into_iter().filter(|(_, fans)| !fans.is_empty()) {
        place(&fans);
        all.push(Cluster { group: group.id.clone(), name: group.name.clone(), fans, ..Cluster::default() });
    }
    let rest: Vec<&ChannelState> = state.channels.iter().zip(&is_placed).filter(|(_, placed)| !**placed).map(|(c, _)| c).collect();
    if groups.is_empty() {
        // By what they hang on, which is all there is to go by.
        for fans in rest.chunk_by(|a, b| a.device_id == b.device_id) {
            let device = fans[0].device_id.as_str();
            all.push(Cluster { device: Some(device), name: names.device(device), fans: fans.to_vec(), ..Cluster::default() });
        }
    } else if !rest.is_empty() {
        all.push(Cluster { name: "Other fans".into(), fans: rest, ..Cluster::default() });
    }
    all
}

/// The same for what hangs on one device: its pumps, those of its own fans that are on its radiators, and all its other fans.
pub fn mounted<'a>(device: &str, state: &'a SystemState, groups: &[FanGroup], names: Names<'_>) -> Cluster<'a> {
    let is_own = |channel: &&ChannelState| channel.device_id == device;
    let mut cluster =
        clusters(state, groups, names).into_iter().find(|c| c.device == Some(device) && !c.pumps.is_empty()).unwrap_or_default();
    for fans in &mut cluster.radiators {
        fans.retain(is_own);
    }
    cluster.radiators.retain(|fans| !fans.is_empty());
    cluster.fans.clear();
    let is_placed = |channel: &&ChannelState| cluster.channels().any(|c| std::ptr::eq(c, *channel));
    cluster.fans = state.channels.iter().filter(is_own).filter(|c| !is_placed(c)).collect();
    cluster
}

/// How many fans the radiator of this cooler has room for in one row, by its name or that of its pump: "H150i" and "TITAN 360" have three.
pub fn room(device: &str, state: &SystemState, names: Names<'_>) -> Option<usize> {
    let own = state.devices.iter().find(|d| d.id == device).map(names::model);
    let pumps = state.channels.iter().filter(|c| c.device_id == device && !is_fan(c)).map(|c| c.name.clone());
    own.into_iter().chain([names.device(device)]).chain(pumps).find_map(|name| room_by_name(&name))
}

fn room_by_name(name: &str) -> Option<usize> {
    name.split(|c: char| !c.is_ascii_alphanumeric()).find_map(|word| {
        let word = word.to_ascii_lowercase();
        Some(match word.trim_end_matches(['i', 'x']) {
            "h55" | "h60" | "h75" | "h80" | "120" | "140" => 1,
            "h90" | "h100" | "h105" | "h110" | "h115" | "240" | "280" => 2,
            "h150" | "h170" | "360" | "420" => 3,
            "480" => 4,
            _ => return None,
        })
    })
}

/// A cooler with more fans than its radiator has room for in one row, while nobody has said where they are: its id, that room, and how many
/// there are.
pub fn is_unclear(state: &SystemState, groups: &[FanGroup], names: Names<'_>) -> Option<(String, usize, usize)> {
    if !groups.is_empty() {
        return None;
    }
    hardware::controllers(state).iter().find_map(|controller| {
        let fans = controller.channels.iter().filter(|c| is_fan(c)).count();
        let has_pump = controller.channels.iter().any(|c| !is_fan(c));
        room(controller.id, state, names).filter(|room| has_pump && fans > *room).map(|room| (controller.id.to_string(), room, fans))
    })
}

/// The fans of a cooler, by number: most people plug those on the radiator in first.
pub fn fans_on<'a>(device: &str, state: &'a SystemState) -> Vec<&'a ChannelState> {
    let mut fans: Vec<_> = state.channels.iter().filter(|c| c.device_id == device && is_fan(c)).collect();
    fans.sort_by_key(|c| c.index);
    fans
}

/// The groups that come out of the answer to which fans are on the radiator. `None`: the user doesn't want to say now. Then all of them are one
/// group in the case, so that nobody asks again.
pub fn answered(device: &str, state: &SystemState, on_radiator: Option<&[String]>) -> Vec<FanGroup> {
    let (on_it, others): (Vec<String>, Vec<String>) =
        fans_on(device, state).into_iter().map(key).partition(|fan| on_radiator.is_some_and(|chosen| chosen.contains(fan)));
    let radiator = FanGroup { id: "group-1".into(), name: RADIATOR.into(), radiator_of: Some(device.into()), fans: on_it };
    let name = if on_radiator.is_some() { "Case fans" } else { "Fans" };
    let case = FanGroup { id: "group-2".into(), name: name.into(), radiator_of: None, fans: others };
    [radiator, case].into_iter().filter(|group| !group.fans.is_empty()).collect()
}

// What the user does. All of it works on the whole list, which is what the service stores.

pub fn free_id(groups: &[FanGroup]) -> String {
    // Imported ids can already include the largest unsigned number.
    for number in 1..=groups.len() {
        let id = format!("group-{number}");
        if !groups.iter().any(|group| group.id == id) {
            return id;
        }
    }
    format!("group-{}", groups.len() + 1)
}

/// A name that no other group has.
pub fn free_name(groups: &[FanGroup], is_radiator: bool) -> String {
    let is_free = |name: &String| groups.iter().all(|g| !g.name.eq_ignore_ascii_case(name));
    let first: Vec<String> = if is_radiator { vec![RADIATOR.into()] } else { PLACES.map(Into::into).to_vec() };
    let others = (2..).map(|i| if is_radiator { format!("{RADIATOR} {i}") } else { format!("Group {i}") });
    first.into_iter().chain(others).find(is_free).unwrap_or_default()
}

/// What is wrong with a name somebody typed. `except`: the group that is being renamed.
pub fn problem_with(groups: &[FanGroup], name: &str, except: &str) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        Some("Give it a name.")
    } else if name.chars().count() > nocue_core::config::MAX_NAME {
        Some("That's too long. Use up to 60 characters.")
    } else if groups.iter().any(|g| g.id != except && g.name.eq_ignore_ascii_case(name)) {
        Some("Another group already has this name.")
    } else {
        None
    }
}

/// Puts a fan into a group, at this place or at the end, and takes it out of any other. `None`: into none.
pub fn put(groups: &mut [FanGroup], fan: &str, to: Option<&str>, at: Option<usize>) {
    for group in groups.iter_mut() {
        group.fans.retain(|one| one != fan);
    }
    if let Some(group) = to.and_then(|id| groups.iter_mut().find(|g| g.id == id)) {
        group.fans.insert(at.unwrap_or(usize::MAX).min(group.fans.len()), fan.into());
    }
}

/// Moves a fan within its group.
pub fn shift(groups: &mut [FanGroup], fan: &str, by: i32) {
    for group in groups {
        if let Some(at) = group.fans.iter().position(|one| one == fan)
            && let Some(to) = at.checked_add_signed(by as isize).filter(|to| *to < group.fans.len())
        {
            group.fans.swap(at, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::service;

    fn channel(device: &str, index: u8, kind: ChannelKind) -> ChannelState {
        ChannelState {
            device_id: device.into(),
            index,
            key: index.to_string(),
            kind,
            name: format!("{kind:?} {index}"),
            ..service::channel()
        }
    }

    /// Controllers by name, with whether they have a pump and how many fans.
    fn pc(controllers: &[(&str, usize, u8)]) -> SystemState {
        let of = |(name, pumps, fans): &(&str, usize, u8)| {
            let pumps: Vec<_> = (0..*pumps).map(|i| channel(name, 100 + i as u8, ChannelKind::Pump)).collect();
            let fans: Vec<_> = (1..=*fans).map(|i| channel(name, i, ChannelKind::Fan)).collect();
            [pumps, fans].concat()
        };
        let devices = controllers.iter().map(|(name, ..)| nocue_core::state::DeviceState {
            id: (*name).into(),
            name: (*name).into(),
            ..service::device()
        });
        SystemState { channels: controllers.iter().flat_map(of).collect(), devices: devices.collect(), ..Default::default() }
    }

    fn group(id: &str, name: &str, radiator_of: Option<&str>, fans: &[&str]) -> FanGroup {
        FanGroup {
            id: id.into(),
            name: name.into(),
            radiator_of: radiator_of.map(Into::into),
            fans: fans.iter().map(|f| f.to_string()).collect(),
        }
    }

    /// "pumps+radiators+fans name" for each cluster.
    fn picture(state: &SystemState, groups: &[FanGroup]) -> Vec<String> {
        let names = Names { own: None, hardware: Some(state) };
        let all = clusters(state, groups, names);
        assert_eq!(all.iter().flat_map(Cluster::channels).count(), state.channels.len(), "everything is in it once");
        let of = |c: &Cluster<'_>| {
            let radiators: Vec<String> = c.radiators.iter().map(|r| r.len().to_string()).collect();
            format!("{}p r{} f{} {}", c.pumps.len(), radiators.join(","), c.fans.len(), c.name)
        };
        all.iter().map(of).collect()
    }

    #[test]
    fn a_picture_only_says_what_is_known() {
        assert_eq!(picture(&pc(&[("H100i", 1, 2)]), &[]), ["1p r2 f0 H100i"], "that is where they must be");
        // Six fans on a cooler with room for three: they may be on both sides of it, or three of them in the case.
        assert_eq!(picture(&pc(&[("H150i ELITE", 1, 6)]), &[]), ["1p r f6 H150i ELITE"]);
        assert_eq!(picture(&pc(&[("Hub", 1, 3)]), &[]), ["1p r3 f0 Hub"]);
        assert_eq!(picture(&pc(&[("Commander PRO", 0, 6)]), &[]), ["0p r f6 Commander PRO"], "fans only");
        assert_eq!(picture(&pc(&[("XD5", 1, 0)]), &[]), ["1p r f0 XD5"], "a pump only");
        assert!(picture(&SystemState::default(), &[]).is_empty());
    }

    #[test]
    fn groups_stand_where_the_user_has_put_them() {
        let six = pc(&[("H150i", 1, 6)]);
        let radiator = group("a", "Radiator", Some("H150i"), &["H150i/2", "H150i/1", "H150i/3"]);
        let front = group("b", "Front", None, &["H150i/4", "H150i/6"]);
        assert_eq!(picture(&six, &[radiator.clone(), front.clone()]), ["1p r3 f0 H150i", "0p r f2 Front", "0p r f1 Other fans"]);
        let names = Names { own: None, hardware: Some(&six) };
        let order: Vec<String> = clusters(&six, &[radiator], names)[0].channels().map(|c| c.key.clone()).collect();
        assert_eq!(order, ["100", "2", "1", "3"], "in the order in which they are mounted");
        // Push and pull, and a loop with two radiators whose fans hang on another controller.
        let all = group("a", "Radiator", Some("H150i"), &["H150i/1", "H150i/2", "H150i/3", "H150i/4", "H150i/5", "H150i/6"]);
        assert_eq!(picture(&six, &[all]), ["1p r6 f0 H150i"]);
        let custom = pc(&[("Loop", 2, 0), ("Commander", 0, 5)]);
        let top = group("t", "Top", Some("Loop"), &["Commander/1", "Commander/2", "Commander/3"]);
        let side = group("s", "Side", Some("Loop"), &["Commander/4", "Commander/5"]);
        assert_eq!(picture(&custom, &[top, side]), ["2p r3,2 f0 Loop"]);
        // A radiator of a cooler that isn't there is only a group of fans, and one without fans is nothing to see.
        let gone = [group("a", "Radiator", Some("gone"), &["H150i/1"]), group("b", "Empty", None, &["x/1"])];
        assert_eq!(picture(&six, &gone), ["1p r f0 H150i", "0p r f1 Radiator", "0p r f5 Other fans"]);
    }

    #[test]
    fn the_room_on_a_radiator_is_in_the_name() {
        for (name, room) in [
            ("H100i RGB PRO XT", Some(2)),
            ("H115i", Some(2)),
            ("H150i ELITE LCD XT", Some(3)),
            ("H170i", Some(3)),
            ("TITAN 240 RX", Some(2)),
            ("NAUTILUS 420 RS", Some(3)),
            ("Commander CORE XT", None),
        ] {
            assert_eq!(room_by_name(name), room, "{name}");
        }
        let names = |state| Names { own: None, hardware: Some(state) };
        let (six, three) = (pc(&[("H150i", 1, 6)]), pc(&[("H150i", 1, 3)]));
        assert_eq!(is_unclear(&six, &[], names(&six)), Some(("H150i".into(), 3, 6)));
        assert_eq!(is_unclear(&six, &[group("a", "All", None, &[])], names(&six)), None, "somebody has said something");
        assert_eq!(is_unclear(&three, &[], names(&three)), None);
        // The name may be that of the pump.
        let mut hub = pc(&[("iCUE LINK System Hub", 1, 5)]);
        hub.channels[0].name = "TITAN 360 RX".into();
        assert_eq!(is_unclear(&hub, &[], names(&hub)), Some(("iCUE LINK System Hub".into(), 3, 5)));
    }

    #[test]
    fn the_answer_makes_two_groups() {
        let six = pc(&[("H150i", 1, 6)]);
        let first: Vec<String> = fans_on("H150i", &six).iter().take(3).map(|c| key(c)).collect();
        let groups = answered("H150i", &six, Some(&first));
        assert_eq!(picture(&six, &groups), ["1p r3 f0 H150i", "0p r f3 Case fans"]);
        let all: Vec<String> = fans_on("H150i", &six).iter().map(|c| key(c)).collect();
        assert_eq!(answered("H150i", &six, Some(&all)).len(), 1, "push and pull");
        let names = Names { own: None, hardware: Some(&six) };
        let skipped = answered("H150i", &six, None);
        assert_eq!(
            (picture(&six, &skipped), is_unclear(&six, &skipped, names)),
            (vec!["1p r f0 H150i".into(), "0p r f6 Fans".into()], None)
        );
    }

    #[test]
    fn fans_go_from_one_group_to_another() {
        let mut all = vec![group("a", "Radiator", Some("c"), &["c/1", "c/2"]), group("b", "Front", None, &["c/3"])];
        put(&mut all, "c/2", Some("b"), Some(0));
        assert_eq!((all[0].fans.join(" "), all[1].fans.join(" ")), ("c/1".into(), "c/2 c/3".into()));
        put(&mut all, "c/2", Some("b"), None);
        assert_eq!(all[1].fans.join(" "), "c/3 c/2");
        shift(&mut all, "c/2", -1);
        shift(&mut all, "c/2", -1);
        shift(&mut all, "c/3", 5);
        assert_eq!(all[1].fans.join(" "), "c/2 c/3");
        put(&mut all, "c/2", None, None);
        put(&mut all, "c/9", Some("gone"), None);
        assert_eq!(all[1].fans.join(" "), "c/3");
        assert_eq!((free_id(&all), free_name(&all, false), free_name(&all, true)), ("group-1".into(), "Top".into(), "Radiator 2".into()));
        assert!(
            problem_with(&all, "front", "").is_some()
                && problem_with(&all, "Front", "b").is_none()
                && problem_with(&all, " ", "").is_some()
        );
    }
}
