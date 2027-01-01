// SPDX-License-Identifier: GPL-3.0-or-later
//! Cooling profiles as people see them, shared by the pages and the tray menu.

use nocue_core::{
    config::{CoolingConfig, CoolingProfile, MAX_NAME},
    cooling::ProfileCatalog,
};

use super::session::Session;

/// The profile that new ones start from, and that takes over when the one in use is deleted.
pub const BALANCED: &str = "balanced";

/// The built-in ones first, then the user's own.
pub fn all<'a>(catalog: &'a dyn ProfileCatalog, config: &'a CoolingConfig) -> impl Iterator<Item = &'a CoolingProfile> {
    catalog.built_in().iter().chain(&config.profiles)
}

/// The one that the pages show and change: that of the scene in question, or the usual one.
pub fn shown(catalog: &dyn ProfileCatalog, session: &Session) -> Option<CoolingProfile> {
    this_or_usual(catalog, session, session.profile_scene().and_then(|scene| scene.profile_id.as_deref()))
}

/// The one that the cooler follows now.
#[cfg(any(windows, test))]
pub fn now(catalog: &dyn ProfileCatalog, session: &Session) -> Option<CoolingProfile> {
    this_or_usual(catalog, session, session.scenes_on().find_map(|scene| scene.profile_id.as_deref()))
}

fn this_or_usual(catalog: &dyn ProfileCatalog, session: &Session, id: Option<&str>) -> Option<CoolingProfile> {
    let config = session.cooling()?;
    let this = id.and_then(|id| all(catalog, config).find(|p| p.id == id).cloned());
    Some(this.unwrap_or_else(|| catalog.resolve(config)))
}

pub fn describe(profile: &CoolingProfile) -> &'static str {
    match profile.id.as_str() {
        _ if !profile.built_in => "Your own",
        "quiet" => "Slow fans, a little warmer",
        BALANCED => "Quiet until it warms up",
        "performance" => "Cooler, but louder",
        "max" => "Everything at full speed",
        _ => "Built in",
    }
}

pub fn is_taken(catalog: &dyn ProfileCatalog, config: &CoolingConfig, name: &str, except: Option<&str>) -> bool {
    let name = name.to_lowercase();
    all(catalog, config).any(|p| Some(p.id.as_str()) != except && p.name.to_lowercase() == name)
}

/// The name itself, or with a number behind it when another profile already has it. Never longer than the rules allow.
pub fn free_name(catalog: &dyn ProfileCatalog, config: &CoolingConfig, name: &str) -> String {
    let cut = |most: usize| name.chars().take(most).collect::<String>().trim_end().to_string();
    let numbered = |i: u32| {
        let number = format!(" {i}");
        cut(MAX_NAME - number.len()) + &number
    };
    std::iter::once(cut(MAX_NAME)).chain((2..).map(numbered)).find(|name| !is_taken(catalog, config, name, None)).unwrap_or_default()
}

/// What is wrong with a name somebody typed.
pub fn problem_with(catalog: &dyn ProfileCatalog, config: &CoolingConfig, name: &str, except: Option<&str>) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        Some("Give it a name.")
    } else if name.chars().count() > MAX_NAME {
        Some("That's too long. Use up to 60 characters.")
    } else if is_taken(catalog, config, name, except) {
        Some("Another profile already has this name.")
    } else {
        None
    }
}

/// An id for a new profile that none of the others has.
pub fn free_id(config: &CoolingConfig) -> String {
    let highest = config.profiles.iter().filter_map(|p| p.id.strip_prefix("user-")?.parse::<u32>().ok()).max().unwrap_or(0);
    format!("user-{}", highest.saturating_add(1))
}

#[cfg(test)]
mod tests {
    use nocue_engine::Catalog;

    use super::*;

    fn own(id: &str, name: &str) -> CoolingProfile {
        CoolingProfile { id: id.into(), name: name.into(), ..Default::default() }
    }

    #[test]
    fn names_are_unique_whatever_their_case() {
        let config = CoolingConfig { profiles: vec![own("a", "My profile"), own("b", "my PROFILE 2")], ..Default::default() };
        let catalog = Catalog::new();
        assert!(is_taken(&catalog, &config, "BALANCED", None));
        assert!(is_taken(&catalog, &config, "my profile", None));
        assert!(!is_taken(&catalog, &config, "my profile", Some("a")), "a profile may keep its own name");
        assert_eq!(free_name(&catalog, &config, "My profile"), "My profile 3");
        assert_eq!(free_name(&catalog, &config, "Night"), "Night");
    }

    #[test]
    fn names_stay_short_enough() {
        let long = "x".repeat(MAX_NAME);
        let config = CoolingConfig { profiles: vec![own("a", &long)], ..Default::default() };
        let catalog = Catalog::new();
        let free = free_name(&catalog, &config, &format!("{long}xyz"));
        assert_eq!((free.chars().count(), free.ends_with("x 2")), (MAX_NAME, true));
        for (name, problem) in [("  ", "Give"), (&format!("{long}é"), "too long"), ("Quiet", "already")] {
            assert!(problem_with(&catalog, &config, name, None).is_some_and(|p| p.contains(problem)), "{name}");
        }
        assert_eq!(problem_with(&catalog, &config, &long, Some("a")), None);
        assert_eq!(MAX_NAME, 60, "the message says so");
    }

    #[test]
    fn ids_are_never_used_twice() {
        let config = CoolingConfig { profiles: vec![own("user-1", "a"), own("user-7", "b"), own("user-x", "c")], ..Default::default() };
        assert_eq!(free_id(&config), "user-8");
        assert_eq!(free_id(&CoolingConfig::default()), "user-1");
    }
}
