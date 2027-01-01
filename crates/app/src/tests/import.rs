// SPDX-License-Identifier: GPL-3.0-or-later
//! Bringing profiles and pictures over from iCUE. It keeps its settings in a folder of Windows, so noCUE offers this only there.
use std::{path::Path, sync::Arc};

use nocue_core::{
    config::CoolingProfile,
    import::{IcueImage, IcueImport, IcueImporter},
};
use nocue_window::{Page, QuestionData, SettingsData};

use super::{Folder, scene};
use crate::demo::{data::PICTURES, render::Scene, service::Case};

/// What a pretend iCUE folder holds.
struct Found(IcueImport);

impl IcueImporter for Found {
    fn read(&self, _: &Path) -> IcueImport {
        self.0.clone()
    }
}

fn import_from(s: &Scene, importer: impl IcueImporter + 'static) {
    s.act(move |app| app.core.parts.importer = Arc::new(importer));
    s.open(Page::Settings);
    s.data::<SettingsData>().invoke_import();
}

#[test]
fn import_brings_over_what_is_ticked() {
    let folder = Folder::new("import");
    let path = folder.write("0f3a", PICTURES[0].1);
    let profile = |name: &str| CoolingProfile { id: "a".into(), name: name.into(), ..Default::default() };
    let image = |name: &str| IcueImage { name: name.into(), path: path.clone(), bytes: 5 };
    let s = scene(Case::Normal);
    let found = IcueImport {
        profiles: vec![profile("Silent gaming"), profile("Late night")],
        images: vec![image("wave.gif"), image("other.png")],
        notes: vec![],
    };
    import_from(&s, Found(found));
    let question = s.data::<QuestionData>();
    let ticks: Vec<_> = question.get_profiles().iter().map(|t| (t.name.to_string(), t.ticked)).collect();
    assert_eq!(ticks, [("Silent gaming".into(), true), ("Late night".into(), false)], "one of them is already here");
    question.invoke_tick_profile(1, true);
    question.invoke_tick_picture(1, false);
    question.invoke_accepted();
    assert!(s.notice().starts_with("2 profiles and 1 picture brought over."), "{}", s.notice());
    let config = s.service.config();
    let names: Vec<_> = config.cooling.profiles.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Late night", "Silent gaming", "Late night 2"]);
    assert_eq!(config.cooling.active_profile_id, "balanced");
    let mut ids: Vec<_> = config.cooling.profiles.iter().map(|p| &p.id).collect();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    assert!(s.data::<SettingsData>().get_can_import());
}

#[test]
fn import_counts_what_did_not_work() {
    let s = scene(Case::Normal);
    let gone = IcueImage { name: "gone.png".into(), path: "Z:/nowhere/gone.png".into(), bytes: 5 };
    import_from(&s, Found(IcueImport { images: vec![gone], ..Default::default() }));
    s.data::<QuestionData>().invoke_accepted();
    assert_eq!(s.notice(), "Nothing brought over. 1 picture couldn't be added.");
}

#[test]
fn import_with_nothing_to_find_explains_itself() {
    let s = scene(Case::Normal);
    import_from(&s, Found(IcueImport { notes: vec!["Not here.".into()], ..Default::default() }));
    assert_eq!(s.notice(), "Not here.");
    assert!(!s.data::<QuestionData>().get_open() && s.data::<SettingsData>().get_can_import());
}

#[test]
fn import_can_be_refused_and_started_again() {
    let s = scene(Case::Normal);
    s.open(Page::Settings);
    let settings = s.data::<SettingsData>();
    settings.invoke_import();
    assert!(!settings.get_can_import());
    s.data::<QuestionData>().invoke_refused();
    assert!(settings.get_can_import() && s.service.config().cooling.profiles.len() == 1);
}

#[test]
fn an_importer_that_fails_is_not_a_crash() {
    struct Broken;
    impl IcueImporter for Broken {
        fn read(&self, _: &Path) -> IcueImport {
            panic!("as if a file were damaged in a way nobody thought of");
        }
    }
    let s = scene(Case::Normal);
    import_from(&s, Broken);
    assert!(s.notice().contains("couldn't be read"));
    assert!(s.data::<SettingsData>().get_can_import());
}
