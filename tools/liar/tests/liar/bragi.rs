// SPDX-License-Identifier: GPL-3.0-or-later
use super::models::{Kind, Model};
use nocue_fakes::{Bragi, Format, RgbLength, Target};

// A recording supplies the good file images. Bragi supplies handle state,
// status, echoed commands and padding for the actual connection's report size.
fn capture(t: &mut Target) {
    let fixture: serde_json::Value = serde_json::from_str(include_str!("../../../../tests/fixtures/commander-core-fw2.0.19.json")).unwrap();
    for (file, name, size) in [(0x17, "speeds", 17), (0x18, "duty", 31), (0x1a, "connected", 10), (0x20, "leds", 31), (0x21, "temps", 9)] {
        let hex = fixture[format!("{name}.read")]["recv"].as_str().unwrap();
        assert!(hex.starts_with("000800"));
        let bytes = (6..6 + size * 2).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        t.files.insert(file, bytes);
    }
}

pub fn prepare(model: Model, format: Format, len: usize) -> Bragi {
    let mut f = Bragi::new(format, len);
    let pid = model.pid;
    match model.kind {
        Kind::Core => {
            // File images include the type word, as in the 2.0.19 capture.
            let t = f.main();
            let n = match pid {
                0x0c2a => 6,
                0x0c56 => 2,
                _ => 7,
            };
            let leds = if n == 2 { 2 } else { 7 };
            t.allow_external_ports = n != 7;
            t.properties.insert(0x57, vec![6]);
            t.properties.insert(0x58, 360u16.to_le_bytes().to_vec());
            t.files.insert(0x1a, [vec![9, 0, n], vec![if n == 2 { 3 } else { 7 }; n as usize]].concat());
            t.files.insert(0x17, [vec![6, 0, n], [0x34, 8].repeat(n as usize)].concat());
            t.files.insert(0x21, vec![16, 0, 2, 0, 250, 0, 0, 45, 1]);
            t.files.insert(0x20, [vec![15, 0, leds], [2, 0, 8, 0].repeat(leds as usize)].concat());
            t.files.insert(0x1d, [vec![12, 0, leds], [8, 0].repeat(leds as usize)].concat());
            t.files.insert(0x1e, [vec![13, 0, leds], [1, 5].repeat(leds as usize)].concat());
            if n == 7 {
                capture(t);
            }
        }
        Kind::Link => {
            let t = f.main();
            t.allow_external_ports = true;
            t.properties.insert(0x13, vec![4, 1, 144, 2]);
            let mut items = vec![0x21, 0, 4];
            for (i, kind, variant) in [(1, 1, 0), (2, 17, 2), (3, 11, 0), (4, 26, 1)] {
                items.extend([0, 0, kind, variant, 0, 0, 0, 4, b'A', b'B', b'C', b'0' + i]);
            }
            t.files.insert(0x36, items);
            t.files.insert(0x20, [vec![15, 0, 5], [2, 0, 8, 0].repeat(5)].concat());
            t.files.insert(0x1d, [vec![12, 0, 5], [8, 0].repeat(5)].concat());
            t.files.insert(0x1e, [vec![13, 0, 5, 0], [1, 7].repeat(4)].concat());
            t.files.insert(0x21, [vec![16, 0, 5, 1, 0, 0], [0, 44, 1].repeat(4)].concat());
            t.files.insert(0x17, [vec![37, 0, 5, 1, 0, 0], [0, 208, 7].repeat(4)].concat());
            let pump = f.target(4);
            pump.mode = 2;
            pump.files.insert(0x40, [vec![0, 0, 0, 0, 28, 0, 3, 4, b'Z', b'L', b'I', b'E', 12, 20], vec![3; 20]].concat());
        }
        Kind::Headset | Kind::Peripheral => {
            let radio = model.dongle();
            let peer = if pid == 0x1b62 {
                0x1b6e
            } else if format == Format::Session {
                0x2b43u16
            } else {
                0x1bf1
            };
            let t = f.main();
            props(t, pid, model.kind);
            if radio && !matches!(pid, 0x1b94 | 0x1b62) {
                let [lo, hi] = peer.to_le_bytes();
                let mut pair =
                    if pid == 0x2b07 { vec![1, 0, 1, 0x1c, 0x1b, 0x10, 0x2b, 4] } else { vec![1, 0, 1, 0x1c, 0x1b, 0, 0, lo, hi, 1, 4] };
                pair.extend(b"M123");
                t.files.insert(0x24, pair);
            }
            if model.headset_peer().is_some() || pid == 0x0a3d || radio {
                props(
                    f.target(1),
                    model.headset_peer().unwrap_or(if pid == 0x2b07 {
                        0x2b10
                    } else if radio {
                        peer
                    } else {
                        pid
                    }),
                    model.kind,
                );
            }
        }
        _ => unreachable!(),
    }
    f
}

fn props(t: &mut Target, pid: u16, kind: Kind) {
    t.rgb_file_01 = pid == 0x2b03;
    if kind == Kind::Headset {
        t.rgb_length = RgbLength::DataOnly;
    }
    for (id, value) in [
        (0x10, 2),
        (0x41, 1),
        (1, 4),
        (6, 2),
        (7, 0),
        (0xb0, 0),
        (0x52, 0),
        (0xd, 1),
        (0x3c, 0),
        (0x113, 0),
        (0x114, 0),
        (0x44, 1),
        (0xc4, 0),
        (0xc5, 0),
        (0x45, 0),
        (0x4a, 1),
        (0xfb, 0),
        (0xfc, 0),
        (0xd1, 0),
        (0xd2, 1),
        (0xd3, 2),
        (0xd4, 2),
        (0xa6, 0),
        (0x8e, 0),
        (0x46, 1),
        (0x36, 2),
        (0xe1, 0),
    ] {
        t.properties.insert(id, vec![value]);
    }
    for (id, value) in [(0x11, 0x1b1c), (0x12, pid), (0x0f, 750), (2, 1000), (0x47, 500), (0x40, 0)] {
        t.properties.insert(id, value.to_le_bytes().to_vec());
    }
    for id in 0x18..=0x22 {
        t.properties.insert(id, 900u16.to_le_bytes().to_vec());
    }
    t.properties.insert(0xe, 900_000u32.to_le_bytes().to_vec());
}

// In addition to the checks in nocue_fakes, restrict writes at the point
// they leave the host, even if the simulated device will reject the write.
pub fn check(f: &Bragi, model: Model, b: &[u8], pumps: u64) {
    let (target, start) = match model.format().unwrap() {
        Format::Link => (b[1], 3),
        Format::Session => (b[1], 4),
        _ => (b[1] - 8, 2),
    };
    let q = &b[start..];
    let ports = matches!(model.pid, 0x0c2a | 0x0c56 | 0x0c3f);
    let time_warp = model.kind == Kind::Link && model.pid == 0x0c3f && target == 0 && q[1] == 1;
    match q[0] {
        1 => assert!(matches!(u16::from_le_bytes([q[1],q[2]]),
            1..=3 | 6 | 7 | 0x0b | 0x0d | 0x0e | 0x18..=0x22 | 0x2f..=0x34 | 0x37 | 0x3c
            | 0x44..=0x47 | 0x4a | 0x52 | 0x78 | 0x8e | 0xa6 | 0xb0 | 0xb7..=0xbf
            | 0xc4 | 0xc5 | 0xd1..=0xd4 | 0xd7 | 0xe1 | 0xfb | 0xfc | 0xfe | 0xff | 0x0113 | 0x0114)),
        2 | 5 | 8 | 9 | 0x12 | 0x1b => {}
        0x15 => assert!(ports && q[1] == 1),
        0x0d => {
            let file = u16::from_le_bytes([q[2], q[3]]);
            assert!(
                matches!(file, 1 | 2 | 0x10 | 0x17 | 0x18 | 0x1a | 0x1d | 0x20..=0x22 | 0x24 | 0x2e | 0x36 | 0x40)
                    || (file == 0x1e && ports)
                    || (file == 0x37 && time_warp)
                    || (file == 0x32 && matches!(model.pid, 0x1bc0 | 0x2b14 | 0x2b0e | 0x2b31) && q[1] == 2),
                "forbidden open {file:x}"
            );
        }
        6 | 7 => {
            if let Some(file) = f.targets.get(&target).and_then(|t| t.open_file(q[1])) {
                match file {
                    0x18 => {
                        assert!(matches!(model.kind, Kind::Core | Kind::Link));
                        assert_eq!(q[0], 6);
                        for entry in q[9..9 + 4 * usize::from(q[8])].as_chunks::<4>().0 {
                            let i = entry[0];
                            assert!(i < 64 && entry[2] <= 100);
                            if pumps & (1 << i) != 0 {
                                assert!(entry[2] >= 50, "pump {i} under 50%");
                            }
                        }
                    }
                    0x1d | 0x1e => assert!(ports),
                    0x37 => {
                        // This fixture has one QX on channel 1. Accept its live table only, never the stored profile.
                        assert!(time_warp);
                        assert_eq!(q[..10], [6, 1, 7, 0, 0, 0, 0x35, 0, 1, 1]);
                        assert!(matches!(q[10..13], [0, 0, 0] | [1..=3, 0..=2, 0]));
                        assert!(q[13..].iter().all(|&v| v == 0));
                    }
                    1 => assert!(matches!(model.kind, Kind::Peripheral | Kind::Headset)),
                    2 | 0x10 | 0x2e => assert_eq!(model.kind, Kind::Peripheral),
                    0x22 => {}
                    _ => panic!("forbidden file write {file:x}"),
                }
            }
        }
        _ => panic!("forbidden Bragi command {:x}", q[0]),
    }
}
