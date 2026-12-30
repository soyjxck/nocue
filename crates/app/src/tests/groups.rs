// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{config::channel_key, ipc::Request};
use nocue_window::{CoolingData, DevicesData, FanGroupsData, HomeData, Page, QuestionData, RadiatorData, StageData};
use slint::Model;

use super::scene;
use crate::demo::service::{COOLER, Case};

fn fan(port: u8) -> String {
    channel_key(COOLER, &port.to_string())
}

#[test]
fn opening_case_fans_from_home_edits_only_that_group() {
    let s = scene(Case::Normal);
    let case = s.data::<StageData>().get_groups().iter().find(|g| g.name == "Case fans").expect("case fans");
    s.data::<HomeData>().invoke_open_group(case.key);
    s.catch_up();
    let cooling = s.data::<CoolingData>();
    assert_eq!(cooling.get_part_name(), "Case fans");
    let old = s.service.config();
    cooling.invoke_choose_kind("fixed".into());
    s.data::<QuestionData>().invoke_accepted();
    cooling.invoke_set_fixed(61);
    s.wait(300);
    let config = s.service.config();
    let profile = config.cooling.profiles.iter().find(|p| p.id == config.cooling.active_profile_id).expect("the copy");
    assert_eq!(profile.groups.len(), 1);
    assert_eq!(profile.groups[&old.groups[1].id].fixed_percent, 61);
    assert_eq!(profile.fans.kind, nocue_core::config::RuleKind::Curve);
    assert_eq!(config.groups, old.groups);
    assert!(cooling.get_single_fans().iter().any(|f| f.id == fan(4)));
}

#[test]
fn a_skipped_layout_can_be_finished_in_devices() {
    let s = scene(Case::FirstStart);
    s.data::<RadiatorData>().invoke_skipped();
    s.open(Page::Devices);
    let devices = s.data::<DevicesData>();
    devices.invoke_edit_groups();
    let page = s.data::<FanGroupsData>();
    assert!(devices.get_grouping());
    assert_eq!(page.get_fans().row_count(), 6);
    let name = s.data::<QuestionData>();
    page.invoke_rename();
    name.invoke_entry_edited("Case fans".into());
    name.invoke_accepted();
    page.invoke_create();
    name.invoke_entry_edited("Radiator".into());
    name.invoke_accepted();
    page.invoke_mount(COOLER.into());
    for port in [1, 5, 3] {
        page.invoke_assign(fan(port).into(), true);
    }
    page.invoke_move_fan(fan(3).into(), -1);
    let config = s.service.config();
    let [case, radiator] = config.groups.as_slice() else { panic!("two groups") };
    assert_eq!(case.name, "Case fans");
    assert_eq!(case.fans, [2, 4, 6].map(fan));
    assert_eq!(radiator.radiator_of.as_deref(), Some(COOLER));
    assert_eq!(radiator.fans, [1, 3, 5].map(fan));
    assert!(page.get_can_undo());
    devices.invoke_undo();
    assert_eq!(s.service.config().groups[1].fans, [1, 5, 3].map(fan));
    devices.invoke_back();
    assert!(!devices.get_grouping());
    s.open(Page::Home);
    assert!(!s.data::<RadiatorData>().get_asks());
    assert!(s.data::<StageData>().get_groups().iter().any(|g| g.name == "Case fans" && g.detail.starts_with("3 fans")));
}

#[test]
fn membership_is_by_port_and_rejects_pumps_and_missing_devices() {
    let s = scene(Case::Normal);
    s.open(Page::Devices);
    s.data::<DevicesData>().invoke_edit_groups();
    let groups = s.data::<FanGroupsData>();
    let before = s.service.config();
    groups.invoke_assign(fan(0).into(), true);
    groups.invoke_assign(fan(77).into(), true);
    groups.invoke_mount("missing".into());
    groups.invoke_assign(fan(2).into(), true);
    assert_eq!(s.service.config(), before);
    s.service.take_asked();
    groups.invoke_flash(fan(4).into());
    assert_eq!(s.service.take_asked(), [Request::Identify { zone: format!("{COOLER}/fan4") }]);
    groups.invoke_assign(fan(4).into(), true);
    assert_eq!(s.service.config().groups[0].fans, [1, 2, 3, 4].map(fan));
    assert_eq!(s.service.config().groups[1].fans, [5, 6].map(fan));
    assert_eq!(s.service.config().cooling, before.cooling);
}
