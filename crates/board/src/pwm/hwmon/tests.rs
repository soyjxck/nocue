// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::io::Cursor;

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

#[test]
fn the_driver_name_alone_does_not_authorize_other_chips_or_the_i2c_path() {
    let platform = Path::new("/sys/bus/platform/drivers/dme1737");
    assert!(supported(platform, "sch311x"));
    for name in ["sch5127", "sch5027", "dme1737", "SCH311X", "sch311x "] {
        assert!(!supported(platform, name));
    }
    assert!(!supported(Path::new("/sys/bus/i2c/drivers/dme1737"), "sch311x"));
}

#[test]
fn only_the_selected_automatic_point_is_written_and_the_minimum_must_follow_it() {
    let attr = |name: &str| {
        Ok(match name {
            "pwm2_enable" | "pwm2_auto_channels_zone" => "2",
            "pwm2_ramp_rate" => "0",
            "pwm2_auto_pwm_min" => "102",
            "pwm2_auto_point2_pwm" => "255",
            _ => return Err(Error::Access),
        }
        .to_owned())
    };
    let mut point = Cursor::new(b"102\n".to_vec());
    let original = profile(2, &mut point, attr).unwrap();
    assert_eq!(original.check(), Ok(()));
    assert_eq!(profile(1, &mut point, attr), Err(Error::Access));
    write_point(&mut point, 192).unwrap();
    assert_eq!(profile(2, &mut point, attr).unwrap().check(), Err(Error::Profile));
    let read = |name: &str| if name == "pwm2_auto_pwm_min" { Ok("192".into()) } else { attr(name) };
    assert_eq!(profile(2, &mut point, read).unwrap(), original.raised(192));
    write_point(&mut point, original.low).unwrap();
    assert_eq!(profile(2, &mut point, attr).unwrap(), original);
}

#[test]
fn only_exact_local_names_and_explicit_bounded_boosts_are_accepted() {
    assert_eq!(parse(&args("inspect dme1737.752 pwm1")), Ok(Selection { device: 752, channel: 1, boost: None }));
    assert_eq!(
        parse(&args("boost dme1737.752 pwm3 75 30 --supplemental-case-fan --verified-full-speed-curve")),
        Ok(Selection { device: 752, channel: 3, boost: Some((75, 30)) })
    );
    for bad in [
        "boost dme1737.752 pwm2 75 30",
        "boost dme1737.752 pwm2 75 30 --yes",
        "boost dme1737.752 pwm2 75 30 --supplemental-case-fan",
        "boost dme1737.752 pwm2 75 30 --verified-full-speed-curve",
        "boost dme1737.752 pwm2 75 30 --supplemental-case-fan --verified-full-speed-curve extra",
        "boost dme1737.752 pwm2 59 30 --supplemental-case-fan --verified-full-speed-curve",
        "boost dme1737.752 pwm2 60 301 --supplemental-case-fan --verified-full-speed-curve",
        "boost dme1737.752 pwm2 +65 30 --supplemental-case-fan --verified-full-speed-curve",
        "inspect dme1737.0 pwm1",
        "inspect dme1737.65536 pwm1",
        "inspect dme1737.0752 pwm1",
        "inspect dme1737.752/../dme1737.752 pwm2",
        "inspect /sys/class/hwmon/hwmon1 pwm2",
        "inspect dme1737.752 pwm4",
        "inspect dme1737.752 pwm02",
        "inspect dme1737.752 pwm2_enable",
        "inspect dme1737.752 pwm2 --supplemental-case-fan",
    ] {
        assert!(parse(&args(bad)).is_err(), "{bad}");
    }
    // No valid device request ever reaches the platform adapter in tests.
    assert_eq!(run(&[]), Err(Error::Unsupported));
}

#[test]
fn sysfs_values_are_bounded_complete_lines_and_one_write_carries_the_entire_number() {
    assert_eq!(line(&b"sch311x\n"[..]).unwrap(), "sch311x");
    for bad in ["", "\n", "1", "9\n0\n", "123\0\n", "9\r\n", &"0".repeat(64)] {
        assert_eq!(line(bad.as_bytes()), Err(Error::Access));
    }
    for raw in ["-1", "+1", "1 ", " 1", "01", "256", "3.0", "0x80"] {
        assert_eq!(decimal::<u8>(raw), None);
    }
    let mut file = Cursor::new(Vec::new());
    write_point(&mut file, 255).unwrap();
    write_point(&mut file, 102).unwrap();
    assert_eq!(file.into_inner(), b"102\n");
    let mut short = Cursor::new([0u8; 2]);
    assert_eq!(write_point(&mut short, 255).unwrap_err().kind(), io::ErrorKind::WriteZero);
    assert_eq!(short.into_inner(), *b"25");
}

fn fields(name: &str) -> Result<i32, Error> {
    Ok(match name {
        "fan2_alarm" | "temp1_alarm" | "temp3_alarm" | "temp1_fault" | "temp3_fault" => 0,
        "fan2_input" => 1520,
        "pwm2" => 205,
        "zone1_auto_channels_temp" => 1,
        "zone2_auto_channels_temp" | "zone3_auto_channels_temp" => 4,
        "temp1_input" | "temp3_input" => 35_000,
        "zone1_auto_point1_temp" | "zone2_auto_point1_temp" | "zone3_auto_point1_temp" => 30_000,
        "zone1_auto_point2_temp" | "zone2_auto_point2_temp" | "zone3_auto_point2_temp" => 50_000,
        "zone1_auto_point3_temp" | "zone2_auto_point3_temp" | "zone3_auto_point3_temp" => 75_000,
        _ => return Err(Error::Access),
    })
}

#[test]
fn automatic_zones_follow_the_driver_mapping_and_fail_closed_on_missing_or_bad_sensors() {
    for zones in [1, 2, 4, 6, 7] {
        assert_eq!(feedback(2, zones, fields), Ok(Feedback { duty: 205, rpm: 1520 }));
    }
    for (field, bad) in [
        ("fan2_alarm", 1),
        ("temp1_fault", 1),
        ("temp3_alarm", 1),
        ("zone2_auto_channels_temp", 3),
        ("zone2_auto_point2_temp", 15_000),
        ("zone3_auto_point3_temp", 40_000),
        ("zone1_auto_point1_temp", -1),
        ("temp3_input", 75_000),
        ("temp3_input", 50_000),
        ("temp1_input", 0),
        ("fan2_input", -1),
        ("pwm2", 256),
    ] {
        let read = |name: &str| if name == field { Ok(bad) } else { fields(name) };
        assert_eq!(feedback(2, 7, read), Err(Error::Feedback), "{field}");
    }
    assert_eq!(feedback(2, 2, |name| if name == "temp3_input" { Err(Error::Access) } else { fields(name) }), Err(Error::Access));
    let hot = |name: &str| match name {
        "temp3_input" => Ok(50_000),
        "pwm2" => Ok(255),
        _ => fields(name),
    };
    assert_eq!(feedback(2, 7, hot), Ok(Feedback { duty: 255, rpm: 1520 }));
}
