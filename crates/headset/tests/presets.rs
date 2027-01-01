// SPDX-License-Identifier: GPL-3.0-or-later
//! The public PCM API should accept the same EQ-only files the offline editor exports.
use nocue_headset::equalizer::Equalizer;

fn preset(bands: &str, trim: &str, commands: &str) -> String {
    format!(
        "# noCUE headset v1 {{\"name\":\"A B-1\",\"bands\":[{bands}],\"trim\":{trim},\"mix\":\"off\"}}\r\n\
         # Include last under your headset playback Device selector in Equalizer APO.\r\n{commands}\r\n"
    )
}

#[test]
fn flat_and_trim_only_exports_need_no_graphic_eq_line() {
    let flat = "0,0,0,0,0,0,0,0,0,0";
    let mut signal = [[0.5, -0.5]; 10];
    let bypass = preset(flat, "0", "# Bypass. No filters are active.");
    Equalizer::from_preset(44_100, &bypass).unwrap().process(&mut signal);
    assert_eq!(signal, [[0.5, -0.5]; 10]);
    let trimmed = preset(flat, "2.5", "Stage: post-mix\r\nChannel: all\r\nPreamp: -2.5 dB");
    Equalizer::from_preset(44_100, &trimmed).unwrap().process(&mut signal);
    let level = 0.5 * 10_f32.powf(-2.5 / 20.);
    assert!(signal.iter().all(|[l, r]| (l - level).abs() < 1e-6 && *l == -*r));
}

#[test]
fn fine_tuning_round_trips_half_steps_with_boost_and_extra_reduction() {
    let exported = preset(
        "-12,12,3,-2,1,0,-0.5,1.5,2,0",
        "2.5",
        "Stage: post-mix\r\nChannel: all\r\nPreamp: -14.5 dB\r\n\
         GraphicEQ: 32 -12; 64 12; 125 3; 250 -2; 500 1; 1000 0; 2000 -0.5; 4000 1.5; 8000 2; 16000 0",
    );
    let mut actual = [[0.1, 0.2]; 512];
    let mut expected = actual;
    Equalizer::from_preset(48_000, &exported).unwrap().process(&mut actual);
    Equalizer::new(48_000, [-12., 12., 3., -2., 1., 0., -0.5, 1.5, 2., 0.], 2.5).unwrap().process(&mut expected);
    assert_eq!(actual, expected);
    for invalid in [
        exported.replace("1.5", "1.25"),
        exported.replace("-12", "-13"),
        exported.replace("14.5 dB", "0 dB"),
        exported.replace("A B-1", "../file"),
        exported.replace("Channel: all", "Channel: L"),
        exported.replace("post-mix", "pre-mix"),
    ] {
        assert!(Equalizer::from_preset(48_000, &invalid).is_err());
    }
}
