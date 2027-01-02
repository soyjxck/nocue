// SPDX-License-Identifier: GPL-3.0-or-later
//! One atomic, administrator-published temperature report. No path, executable or sensor ID comes from the writer.
use super::native;
use nocue_core::sensor::{SensorInfo, SensorKind, SensorSource, Values};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_AGE: Duration = Duration::from_secs(3);

struct Report {
    stamp: u64,
    probes: Vec<(SensorInfo, f64)>,
}

fn parse(text: &str) -> Option<Report> {
    if text.len() > 1023 || !text.is_ascii() {
        return None;
    }
    let mut parts = text.split_ascii_whitespace();
    if parts.next()? != "v1" {
        return None;
    }
    let stamp = parts.next()?;
    if !stamp.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut report = Report { stamp: stamp.parse().ok()?, probes: Vec::new() };
    for part in parts {
        let (name, number) = part.split_once('=')?;
        if report.probes.len() == 16
            || name.len() > 32
            || !name.as_bytes().first()?.is_ascii_lowercase()
            || !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
            || !number.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        {
            return None;
        }
        let value = number.parse::<f64>().ok()?;
        let id = format!("external.{name}.temperature");
        if !value.is_finite() || value <= 0.0 || value > 150.0 || report.probes.iter().any(|(info, _)| info.id == id) {
            return None;
        }
        let info = SensorInfo::new(id, format!("External {name} temperature"), SensorKind::Temperature);
        report.probes.push((info, value));
    }
    (!report.probes.is_empty()).then_some(report)
}

#[derive(Default)]
pub(super) struct Feed {
    seen: Option<(u64, Instant)>,
    info: Vec<SensorInfo>,
}

impl Feed {
    fn read_at(&mut self, values: &mut Values, text: Option<&str>, wall: SystemTime, now: Instant) {
        for info in self.info.drain(..) {
            values.remove(&info.id);
        }
        let Some(report) = text.and_then(parse) else { return };
        let Ok(since_epoch) = wall.duration_since(UNIX_EPOCH) else { return };
        let Some(age) = since_epoch.checked_sub(Duration::from_millis(report.stamp)) else { return };
        if age >= MAX_AGE {
            return;
        }
        // A stalled or adjusted wall clock cannot extend the lifetime of a report.
        match self.seen {
            Some((stamp, expires)) if stamp > report.stamp && now < expires => return,
            Some((stamp, expires)) if stamp == report.stamp => {
                if now >= expires {
                    return;
                }
            }
            _ => {
                let Some(expires) = now.checked_add(MAX_AGE - age) else { return };
                self.seen = Some((report.stamp, expires));
            }
        }
        for (info, value) in report.probes {
            values.insert(info.id.clone(), value);
            self.info.push(info);
        }
    }
}

impl SensorSource for Feed {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.info.clone()
    }

    fn read_into(&mut self, values: &mut Values) {
        let text = native::external_feed();
        self.read_at(values, text.as_deref(), SystemTime::now(), Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_or_invalid_reports_remove_previous_probes_without_touching_builtin_ids() {
        let mut feed = Feed::default();
        let mut values = Values::from([("gpu.temperature".into(), 68.0)]);
        let now = Instant::now();
        let wall = UNIX_EPOCH + Duration::from_millis(1001);
        feed.read_at(&mut values, Some("v1 1000 ambient=24.5 vrm_1=72"), wall, now);
        assert_eq!(values["external.ambient.temperature"], 24.5);
        assert_eq!(values["external.vrm_1.temperature"], 72.0);
        assert_eq!(feed.sensors().len(), 2);
        feed.read_at(&mut values, Some("v1 1001 ambient=25"), wall, now);
        assert_eq!(values["external.ambient.temperature"], 25.0);
        assert!(!values.contains_key("external.vrm_1.temperature"));
        feed.read_at(&mut values, Some("v1 1001 gpu.temperature=1"), wall, now);
        assert!(feed.sensors().is_empty());
        feed.read_at(&mut values, Some("v1 1001 gpu=1"), wall, now);
        assert_eq!(values["external.gpu.temperature"], 1.0);
        feed.read_at(&mut values, None, wall, now);
        assert_eq!(values, Values::from([("gpu.temperature".into(), 68.0)]));
        assert!(feed.sensors().is_empty());
    }

    #[test]
    fn duplicate_invalid_and_oversized_reports_are_rejected_as_a_unit() {
        for input in [
            "",
            "v2 123 x=42",
            "v1 123",
            "v1 18446744073709551616 x=42",
            "v1 123 x=1 x=2",
            "v1 123 x=4 y=NaN",
            "v1 123 x=inf",
            "v1 123 x=0",
            "v1 123 x=150.01",
            "v1 123 x=-1",
            "v1 123 x=1e1",
            "v1 123 =30",
            "v1 123 fan/coolant=30",
            "v1 123 X=30",
            "v1 123 x=42\0",
            "v1 123 8=1",
            "v1 123 é=12",
        ] {
            assert!(parse(input).is_none(), "{input:?}");
        }
        assert!(parse(&format!("v1 123 {}=3", "a".repeat(33))).is_none());
        assert!(parse(&format!("v1 123 a=3{}", " ".repeat(1024))).is_none());
        let names = (0..16).map(|n| format!(" x{n}=40")).collect::<String>();
        assert!(parse(&format!("v1 123{names}")).is_some());
        assert!(parse(&format!("v1 123{names} extra=30")).is_none());
    }

    #[test]
    fn a_clock_correction_is_accepted_only_after_the_previous_sample_expires() {
        let mut feed = Feed::default();
        let mut values = Values::new();
        let start = Instant::now();
        let corrected = UNIX_EPOCH + Duration::from_secs(4);
        feed.read_at(&mut values, Some("v1 18004000 x=70"), corrected + Duration::from_secs(18_000), start);
        assert_eq!(values["external.x.temperature"], 70.0);
        feed.read_at(&mut values, Some("v1 4000 x=30"), corrected, start + Duration::from_secs(1));
        assert!(values.is_empty());
        feed.read_at(&mut values, Some("v1 6000 x=32"), corrected + Duration::from_secs(2), start + MAX_AGE);
        assert_eq!(values["external.x.temperature"], 32.0);
    }

    #[test]
    fn future_expired_replayed_and_frozen_timestamps_are_not_current() {
        let mut feed = Feed::default();
        let mut values = Values::new();
        let now = Instant::now();
        let wall = UNIX_EPOCH + Duration::from_millis(4000);
        for stamp in [4001, 1000, u64::MAX] {
            feed.read_at(&mut values, Some(&format!("v1 {stamp} x=52")), wall, now);
            assert!(values.is_empty());
        }
        let text = Some("v1 2000 x=42");
        feed.read_at(&mut values, text, wall, now);
        assert_eq!(values.len(), 1);
        feed.read_at(&mut values, Some("v1 1999 x=45"), wall, now);
        assert!(values.is_empty());
        feed.read_at(&mut values, text, wall, now + Duration::from_secs(1));
        assert!(values.is_empty());
        feed.read_at(&mut values, Some("v1 4000 x=43"), wall, now + Duration::from_secs(1));
        assert_eq!(values["external.x.temperature"], 43.0);
        feed.read_at(&mut values, Some("v1 4000 x=43"), wall + MAX_AGE, now + Duration::from_secs(2));
        assert!(values.is_empty());
    }
}
