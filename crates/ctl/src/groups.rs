// SPDX-License-Identifier: GPL-3.0-or-later
//! Account for each configured fan, including ones absent from the live channel list.
use nocue_core::{
    config::{NoCueConfig, channel_key},
    device::ChannelKind,
    state::{ChannelState, SystemState},
};
use nocue_engine::public::sensor_key;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn report(state: &SystemState, config: &NoCueConfig) -> Value {
    // Channel numbers can repeat on different controllers. Do not pick a winner
    // when two live channels claim the same full address.
    let mut live: BTreeMap<String, Option<&ChannelState>> = BTreeMap::new();
    for fan in state.channels.iter().filter(|c| c.kind == ChannelKind::Fan) {
        live.entry(channel_key(&fan.device_id, &fan.key)).and_modify(|slot| *slot = None).or_insert(Some(fan));
    }
    let groups = config
        .groups
        .iter()
        .map(|group| {
            let mut spinning = 0;
            let fans = group
                .fans
                .iter()
                .enumerate()
                .map(|(index, address)| {
                    let slot = live.remove(address);
                    let reading = match slot {
                        None => "missing",
                        Some(None) => "ambiguous",
                        Some(Some(fan)) => match fan.rpm {
                            None => "unknown",
                            Some(0) => "stopped",
                            Some(_) => {
                                spinning += 1;
                                "spinning"
                            }
                        },
                    };
                    let fan = slot.flatten();
                    json!({"position":index + 1,"reading":reading,"rpm":fan.and_then(|f| f.rpm),
                "duty":fan.and_then(|f|f.duty),"target":fan.and_then(|f|f.target),
                "follows":fan.and_then(|f| f.follows.as_deref()).map(sensor_key)})
                })
                .collect::<Vec<_>>();
            let kind = if group.radiator_of.is_some() { "radiator" } else { "case" };
            json!({"name":group.name,"kind":kind,"configured":fans.len(),"spinning":spinning,"fans":fans})
        })
        .collect::<Vec<_>>();
    json!({"groups":groups,"ungroupedFans":live.len()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::{Backend, Demo};

    #[test]
    fn two_groups_follow_mounting_order_and_exclude_the_pump() {
        let mut live = Demo::default().snapshot().unwrap();
        let s = std::sync::Arc::make_mut(&mut live.state);
        s.channels.reverse();
        let result = report(s, &live.config);
        assert_eq!(result["ungroupedFans"], 0);
        for (i, kind) in ["radiator", "case"].iter().enumerate() {
            let g = &result["groups"][i];
            assert_eq!(g["kind"], *kind);
            assert_eq!(g["configured"], 3);
            assert_eq!(g["spinning"], 3);
            assert_eq!(g["fans"][0]["position"], 1);
        }
        assert!(!result.to_string().contains("simulated"));
    }

    #[test]
    fn distinguishes_absent_ambiguous_unknown_and_zero_across_controllers() {
        let mut live = Demo::default().snapshot().unwrap();
        let s = std::sync::Arc::make_mut(&mut live.state);
        s.channels[1].rpm = Some(0);
        s.channels[2].rpm = None;
        s.channels[3].device_id = "other:PRIVATE".into();
        s.channels[4].follows = Some("other:PRIVATE/coolant".into());
        s.channels.push(s.channels[5].clone());
        live.config.groups[1].fans[2] = "other:PRIVATE/3".into();
        let result = report(s, &live.config);
        assert_eq!(result["ungroupedFans"], 1);
        let fans = &result["groups"][0]["fans"];
        assert_eq!(fans[0]["reading"], "stopped");
        assert_eq!(fans[0]["rpm"], 0);
        assert_eq!(fans[1]["reading"], "unknown");
        assert!(fans[1]["rpm"].is_null());
        assert_eq!(fans[2]["reading"], "missing");
        assert_eq!(result["groups"][1]["fans"][1]["reading"], "ambiguous");
        assert_eq!(result["groups"][1]["fans"][2]["reading"], "spinning");
        assert_eq!(result["groups"][1]["spinning"], 2);
        assert!(!result.to_string().contains("PRIVATE"));
    }
}
