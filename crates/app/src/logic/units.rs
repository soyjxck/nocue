// SPDX-License-Identifier: GPL-3.0-or-later
//! Numbers as the user reads them. Everything is stored in Celsius: only the text and the boxes people type in change.

use std::{sync::OnceLock, time::Duration};

use nocue_core::sensor::{SensorKind, ids};

use super::hardware;

/// What Windows is set to put before the decimals and between the thousands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Separators {
    pub decimal: String,
    pub thousands: String,
}

impl Default for Separators {
    fn default() -> Self {
        Self { decimal: ".".into(), thousands: ",".into() }
    }
}

static SEPARATORS: OnceLock<Separators> = OnceLock::new();

/// Call once at the start. Without it, numbers look English.
pub fn use_separators(separators: Separators) {
    let _ = SEPARATORS.set(separators);
}

pub fn symbol(fahrenheit: bool) -> &'static str {
    if fahrenheit { "°F" } else { "°C" }
}

pub fn from_celsius(celsius: f64, fahrenheit: bool) -> f64 {
    if fahrenheit { celsius * 9.0 / 5.0 + 32.0 } else { celsius }
}

pub fn to_celsius(value: f64, fahrenheit: bool) -> f64 {
    if fahrenheit { (value - 32.0) * 5.0 / 9.0 } else { value }
}

pub fn number(value: f64, decimals: usize) -> String {
    number_with(value, decimals, SEPARATORS.get_or_init(Separators::default))
}

fn number_with(value: f64, decimals: usize, separators: &Separators) -> String {
    let plain = format!("{:.decimals$}", value.abs());
    let (whole, fraction) = plain.split_once('.').unwrap_or((&plain, ""));
    let mut text = String::new();
    // "-0" is no number for people.
    if value < 0.0 && plain.bytes().any(|b| b.is_ascii_digit() && b != b'0') {
        text.push('-');
    }
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            text.push_str(&separators.thousands);
        }
        text.push(digit);
    }
    if !fraction.is_empty() {
        text.push_str(&separators.decimal);
        text.push_str(fraction);
    }
    text
}

pub fn temperature(celsius: f64, fahrenheit: bool, decimals: usize) -> String {
    format!("{} {}", number(from_celsius(celsius, fahrenheit), decimals), symbol(fahrenheit))
}

/// A gap between two temperatures, for example "23°".
pub fn difference(celsius: f64, fahrenheit: bool) -> String {
    format!("{}°", number(if fahrenheit { celsius * 9.0 / 5.0 } else { celsius }, 0))
}

pub fn percent(percent: u8) -> String {
    format!("{percent}%")
}

pub fn speed(rpm: u16) -> String {
    format!("{} RPM", number(f64::from(rpm), 0))
}

/// The cooler measures in tenths of a degree. Chips report whole ones.
pub fn decimals(sensor: &str) -> usize {
    usize::from(hardware::is_coolant(sensor) || sensor == ids::COOLER_PROBE)
}

pub fn reading(sensor: &str, value: f64, kind: SensorKind, fahrenheit: bool) -> String {
    match kind {
        SensorKind::Temperature => temperature(value, fahrenheit, decimals(sensor)),
        SensorKind::Load => format!("{}%", number(value, 0)),
        SensorKind::Speed => format!("{} RPM", number(value, 0)),
        SensorKind::Power => format!("{} W", number(value, 0)),
        SensorKind::Clock => format!("{} MHz", number(value, 0)),
        SensorKind::Voltage => format!("{} V", number(value, 2)),
        SensorKind::Current => format!("{} A", number(value, 1)),
        SensorKind::Battery => format!("{}%", number(value, 0)),
        SensorKind::Switch => if value > 0.0 { "Yes" } else { "No" }.into(),
    }
}

/// Roughly, the way people say it.
pub fn duration(time: Duration) -> String {
    let minutes = time.as_secs().saturating_add(30) / 60;
    match minutes {
        0 => "less than a minute".into(),
        1 => "a minute".into(),
        2..=90 => format!("{minutes} minutes"),
        _ => format!("{} hours", number(((minutes + 30) / 60) as f64, 0)),
    }
}

/// A time of day from the minutes after midnight: "07:30".
pub fn clock(minutes: i32) -> String {
    let minutes = minutes.rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// The other way round, as people type it: "22:30", "22.30", "2230", "7" or "7:30 pm".
pub fn parse_clock(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase();
    let (is_morning, is_evening) = (text.ends_with("am"), text.ends_with("pm"));
    let parts: Vec<&str> = text.split(|c: char| !c.is_ascii_digit()).filter(|part| !part.is_empty()).collect();
    let (hour, minute) = match parts.as_slice() {
        [only] if (3..=4).contains(&only.len()) => only.split_at(only.len() - 2),
        [hour] => (*hour, "0"),
        [hour, minute] => (*hour, *minute),
        _ => return None,
    };
    let (hour, minute) = (hour.parse::<u16>().ok()?, minute.parse::<u16>().ok()?);
    let hour = match hour {
        12 if is_morning => 0,
        1..=11 if is_evening => hour + 12,
        24 if minute == 0 => 0,
        hour => hour,
    };
    (hour < 24 && minute < 60).then(|| f64::from(hour * 60 + minute))
}

/// What somebody typed: with a comma or a point, with or without the unit.
pub fn parse(text: &str) -> Option<f64> {
    parse_with(text, SEPARATORS.get_or_init(Separators::default))
}

fn parse_with(text: &str, separators: &Separators) -> Option<f64> {
    let text = text.trim().trim_end_matches(|c: char| !c.is_ascii_digit());
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    // These fields store whole numbers. Accept pasted speeds and DPI in either common
    // style, but keep fractional input like "0.125" or "41,5" as a decimal.
    let grouped = |separator: &str| {
        if separator.is_empty() {
            return false;
        }
        let mut groups = unsigned.split(separator);
        let Some(first) = groups.next() else { return false };
        (1..=3).contains(&first.len())
            && !first.starts_with('0')
            && first.bytes().all(|b| b.is_ascii_digit())
            && first != unsigned
            && groups.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
    };
    let digits = if let Some(sep) = [separators.thousands.as_str(), ",", "."].into_iter().find(|sep| grouped(sep)) {
        text.replace(sep, "")
    } else if !separators.decimal.is_empty() && text.contains(&separators.decimal) {
        text.replace(&separators.decimal, ".")
    } else {
        text.replace(',', ".")
    };
    digits.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The nearest value that is allowed to what somebody typed, or what was there before. So what is typed and what is stored are the same.
/// The values that are allowed begin with the least, and are one step apart.
pub fn nearest(typed: Option<f64>, before: i32, least: i32, most: i32, step: i32) -> i32 {
    let (most, step) = (most.max(least), f64::from(step.max(1)));
    let Some(typed) = typed else { return before.clamp(least, most) };
    let steps = ((typed.clamp(least.into(), most.into()) - f64::from(least)) / step).round();
    // The last step may not reach the end.
    let steps = steps.min(((f64::from(most) - f64::from(least)) / step).floor());
    (f64::from(least) + steps * step) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_values_go_to_the_nearest_step() {
        let dpi = |typed| nearest(Some(typed), 800, 100, 18_000, 50);
        assert_eq!([780.0, 774.0, 3.0, 1e9, f64::MIN].map(dpi), [800, 750, 100, 18_000, 100]);
        assert_eq!(nearest(None, 800, 100, 18_000, 50), 800);
        assert_eq!(nearest(None, 5, 10, 3, 0), 10, "a range that makes no sense");
        assert_eq!(nearest(Some(10.0), 0, 0, 10, 4), 8, "the last step doesn't reach the end");
        assert_eq!(nearest(Some(0.0), 0, i32::MIN, i32::MAX, 1), 0);
    }

    #[test]
    fn numbers_follow_the_country() {
        let german = Separators { decimal: ",".into(), thousands: ".".into() };
        assert_eq!(number_with(32.44, 1, &german), "32,4");
        assert_eq!(number_with(2250.0, 0, &german), "2.250");
        assert_eq!(number_with(1234567.891, 2, &Separators::default()), "1,234,567.89");
        assert_eq!(number_with(-1200.0, 0, &Separators::default()), "-1,200");
        assert_eq!(number_with(-0.04, 1, &Separators::default()), "0.0");
        assert_eq!(number_with(999.0, 0, &Separators::default()), "999");
    }

    #[test]
    fn temperatures_follow_the_unit() {
        assert_eq!(temperature(32.4, false, 1), "32.4 °C");
        assert_eq!(temperature(32.4, true, 1), "90.3 °F");
        assert_eq!(difference(10.0, true), "18°");
        assert!((to_celsius(from_celsius(41.0, true), true) - 41.0).abs() < 1e-9);
        assert_eq!(speed(2250), "2,250 RPM");
    }

    #[test]
    fn times_are_rough() {
        for (seconds, text) in [
            (0, "less than a minute"),
            (29, "less than a minute"),
            (30, "a minute"),
            (89, "a minute"),
            (90, "2 minutes"),
            (3600, "60 minutes"),
            (90 * 60, "90 minutes"),
            (91 * 60, "2 hours"),
            (10 * 3600, "10 hours"),
        ] {
            assert_eq!(duration(Duration::from_secs(seconds)), text, "{seconds}");
        }
        duration(Duration::MAX);
    }

    #[test]
    fn only_the_cooler_has_tenths() {
        assert_eq!(reading(ids::COOLANT, 32.0, SensorKind::Temperature, false), "32.0 °C");
        assert_eq!(reading(ids::CPU_TEMPERATURE, 48.0, SensorKind::Temperature, false), "48 °C");
        assert_eq!(reading(ids::GPU_POWER, 36.4, SensorKind::Power, false), "36 W");
        assert_eq!(reading("hub:1/coolant", 32.0, SensorKind::Temperature, false), "32.0 °C");
        assert_eq!(reading("psu:1/12v", 12.046, SensorKind::Voltage, false), "12.05 V");
        assert_eq!(reading("mouse:1/battery", 78.0, SensorKind::Battery, false), "78%");
        assert_eq!([0.0, 1.0].map(|now| reading("mouse:1/charging", now, SensorKind::Switch, false)), ["No", "Yes"]);
    }

    #[test]
    fn grouped_speeds_and_dpi_keep_their_magnitude() {
        assert_eq!(nearest(parse("1,200 RPM"), 2000, 300, 6000, 1), 1200);
        assert_eq!(parse(&speed(2250)), Some(2250.0));
        assert_eq!(parse("2.250"), Some(2250.0));
        assert_eq!(parse("12,000 DPI"), Some(12_000.0));
        assert_eq!(parse("0.125"), Some(0.125));
        assert_eq!(parse("1,20,000"), None);
        for thousands in [".", " ", "\u{202f}", "'"] {
            let style = Separators { decimal: ",".into(), thousands: thousands.into() };
            let text = number_with(-1234567.0, 0, &style);
            assert_eq!(parse_with(&text, &style), Some(-1234567.0));
            assert_eq!(parse_with("41.5", &style), Some(41.5));
        }
    }

    #[test]
    fn typed_numbers_are_read_generously() {
        for (text, value) in [("42", 42.0), (" 42 °C", 42.0), ("41,5", 41.5), ("60%", 60.0), ("-3", -3.0)] {
            assert_eq!(parse(text), Some(value), "{text}");
        }
        for text in ["", "ninety", "%", "1.2.3"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn times_are_read_the_way_people_type_them() {
        for (text, minutes) in
            [("22:30", 1350), ("22.30", 1350), ("2230", 1350), ("7", 420), ("730", 450), ("7:30 pm", 1170), ("12 am", 0), ("24:00", 0)]
        {
            assert_eq!(parse_clock(text), Some(minutes.into()), "{text}");
        }
        for text in ["", "noon", "25:00", "7:75", "1:2:3", "123456"] {
            assert_eq!(parse_clock(text), None, "{text}");
        }
        assert_eq!((clock(0), clock(1350), clock(-15), clock(1440)), ("00:00".into(), "22:30".into(), "23:45".into(), "00:00".into()));
    }
}
