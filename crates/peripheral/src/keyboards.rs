// SPDX-License-Identifier: GPL-3.0-or-later
// Ids, key maps, lights and jobs of keys from OpenLinkHub, src/devices and database/keyboard, by Nikola Jurkovic, GPL-3.0-or-later:
// https://github.com/jurkovic-nikola/OpenLinkHub. The comment above each row names the driver there. facts/make.py reads the same numbers once
// more for the tests.
//! Keyboards.
use nocue_bragi::{File, Handle};
use nocue_core::{color::Rgb, key::Press::*};

use crate::{
    board::*,
    model::{
        Body, Dial,
        Duty::{self, Brighter, Darker, Lock},
        Job::{self, Press as Hand},
        Key::{self, *},
        KeyMap, Keyboard, Level, MapKind, Model, Paint,
        Setting::{self, *},
        Speech, planes, ring, strip,
    },
};

const USUAL: Model = Model {
    products: &[],
    name: "",
    speech: Speech::First,
    has_battery: false,
    paint: planes(1),
    settings: &[],
    body: Body::Mat(&[]),
    is_nameless: false,
    waits_for: None,
    is_tested: false,
};
const WIRELESS: Model = Model { has_battery: true, ..USUAL };

/// Red, green and blue of each light in turn. Every handle works for that, but each model gets the one that it is known to work with.
const fn colors(handle: Handle, lights: u8) -> Paint {
    Paint { file: File::RGB.on(handle), lights, spare: 0 }
}

const TO_1000: Setting = PollingRate(&[1, 2, 3, 4]);
const TO_8000: Setting = PollingRate(&[1, 2, 3, 4, 5, 6, 7]);
const BRIGHTNESS: Setting = Brightness(Level::Thousandths);

const RED: Rgb = Rgb::new(255, 0, 0);
const WHITE: Rgb = Rgb::WHITE;

const fn own(key: Key, duty: Duty) -> (Key, Job) {
    (key, Job::Own(duty))
}

const F1: u8 = 58;
const F3: u8 = 60;
const F4: u8 = 61;
const F5: u8 = 62;
const F6: u8 = 63;
const F7: u8 = 64;
const F8: u8 = 65;
const WINDOWS: u8 = 108;
const X: u8 = 27;

/// The brightness key and the lock key.
const TWO_KEYS: &[(Key, Job)] = &[own(Alone(113), Duty::Brightness), own(Alone(114), Lock)];
const COMPACT: &[(Key, Job)] = &[own(WithFn(X), Duty::Brightness), own(WithFn(WINDOWS), Lock)];
const K60: &[(Key, Job)] = &[
    own(WithFn(F1), Lock),
    own(WithFn(F3), Darker),
    own(WithFn(F4), Brighter),
    (WithFn(F5), Hand(Mute)),
    (WithFn(F7), Hand(VolumeDown)),
    (WithFn(F8), Hand(VolumeUp)),
    (WithFn(66), Hand(StopMedia)),
    (WithFn(67), Hand(PreviousTrack)),
    (WithFn(68), Hand(PlayPause)),
    (WithFn(69), Hand(NextTrack)),
];

const MEDIA_KEYS: &[u8] = &[102, 103, 104, 123, 124, 125, 126, 128];
const MEDIA_AND_G_KEYS: &[u8] = &[102, 103, 104, 123, 124, 125, 126, 128, 131, 132, 133, 134, 135, 136];
/// With a key for recording macros, and no profile key.
const KEYS_OF_K55: &[u8] = &[102, 103, 104, 123, 124, 125, 126, 127, 131, 132, 133, 134, 135, 136];

const BESIDE_THE_DIAL: &[(u8, &str, &str)] = &[(124, "beside.dial", "Key beside the dial")];

const fn plain(len: u8, handle: Handle) -> KeyMap {
    KeyMap { len, handle, kind: MapKind::Plain, with_fn: &[], renamed: &[] }
}
const fn layers(len: u8, handle: Handle, with_fn: &'static [(u8, u8)]) -> KeyMap {
    KeyMap { len, handle, kind: MapKind::Layers { empty: 1, function: 0x3F }, with_fn, renamed: &[] }
}
/// The keyboards with the newer wrapping.
const fn newest(len: u8, function: u8, with_fn: &'static [(u8, u8)]) -> KeyMap {
    KeyMap { len, handle: Handle::Two, kind: MapKind::Layers { empty: 0, function }, with_fn, renamed: &[] }
}

const BASE: Keyboard =
    Keyboard { keys: &[], zones: &[], map: plain(125, Handle::Two), specials: &[], names: &[], jobs: &[], dial: Dial::None, locked: &[] };

const FULL: &[&[Run]] = &[ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, PAD, LONG_SHIFT, BAR, BOTTOM];
/// With G1 to G6 on the left.
const FULL_WITH_G_KEYS: &[&[Run]] = &[ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, PAD, LONG_SHIFT, BAR, BOTTOM, COLUMN];
const FULL_K70: &[&[Run]] = &[TOP_OF_K70, MEDIA, ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, PAD, LONG_SHIFT, LONG_BAR_OF_K70, BOTTOM];
const SMALL: &[&[Run]] = &[LOW_ESCAPE, LETTERS, LONG_SHIFT, LONG_BAR, BOTTOM];
const VANGUARD_96: &[&[Run]] = &[ESCAPE, F_KEYS, LETTERS, SHORT_SHIFT, BAR, RIGHT_OF_VANGUARD_96];

const K100: Keyboard = Keyboard {
    keys: &[TOP_OF_K100, MEDIA, ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, PAD, LONG_SHIFT, BAR, BOTTOM, COLUMN],
    zones: &[
        strip("logo", "Logo", &[190, 191, 192]),
        strip(
            "bar",
            "Light bar",
            &[138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154, 155, 156, 157, 158, 159],
        ),
        strip("left", "Left side", &[160, 161, 162, 163, 164, 165, 166, 167, 168, 169, 170]),
        strip("right", "Right side", &[171, 172, 173, 174, 175, 176, 177, 178, 179, 180, 181]),
        ring("dial", "Control wheel", &[182, 183, 184, 185, 186, 187, 188]),
    ],
    map: plain(138, Handle::Two),
    specials: &[102, 103, 104, 123, 124, 125, 126, 128, 131, 132, 133, 134, 135, 136, 137],
    names: &[(137, "wheel.press", "Press on the control wheel")],
    jobs: &[own(Alone(114), Lock)],
    dial: Dial::Turns,
    locked: &[(0, WHITE), (114, RED)],
};
const K70_TKL: Keyboard = Keyboard {
    keys: &[TOP_OF_K70_TKL, ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, LONG_SHIFT, BAR, BOTTOM],
    zones: &[strip("logo", "Logo", &[1, 3])],
    map: plain(129, Handle::One),
    specials: MEDIA_KEYS,
    jobs: TWO_KEYS,
    locked: &[(114, RED)],
    ..BASE
};
const VANGUARD: Keyboard = Keyboard {
    keys: VANGUARD_96,
    map: newest(137, 0x39, &[(19, 19), (60, 68), (89, 89), (91, 91), (95, 95), (97, 98)]),
    specials: &[131, 132, 133, 134, 135, 136],
    names: &[(136, "stream.deck", "Stream Deck key")],
    jobs: &[own(Alone(130), Lock), own(WithFn(F3), Darker), own(WithFn(F4), Brighter)],
    dial: Dial::TurnsAndClicks(129),
    locked: &[(130, RED)],
    ..BASE
};
const WITHOUT_LOGIN: Speech = Speech::Session { number: 0, has_login: false };
const WITH_LOGIN: Speech = Speech::Session { number: 1, has_login: true };

pub(crate) const KEYBOARDS: &[Model] = &[
    // k100. The reference also writes the brightness to a second register that nobody can explain.
    Model {
        products: &[0x1B7C, 0x1B7D, 0x1BC5],
        name: "K100 RGB",
        paint: colors(Handle::One, 193),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock],
        body: Body::Keyboard(K100),
        ..USUAL
    },
    // k100airWU
    Model {
        products: &[0x1BAB],
        name: "K100 AIR WIRELESS",
        paint: colors(Handle::One, 137),
        settings: &[TO_8000, BRIGHTNESS, AutoBrightness, SleepTime, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: &[TOP_OF_K100_AIR, ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, PAD, LONG_SHIFT, BAR, BOTTOM],
            zones: &[strip("logo", "Logo", &[135, 136])],
            map: layers(135, Handle::Two, &[]),
            specials: &[102, 103, 104, 124, 125, 126, 128, 131, 132, 133, 134],
            jobs: TWO_KEYS,
            locked: &[(2, WHITE), (114, RED)],
            ..BASE
        }),
        ..WIRELESS
    },
    // k55core. The first light shows the lock.
    Model {
        products: &[0x1BFE, 0x2B05],
        name: "K55 CORE RGB",
        paint: colors(Handle::One, 11),
        settings: &[TO_1000, WindowsLock],
        body: Body::Keyboard(Keyboard {
            zones: &[strip("keys", "Keys", &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10])],
            specials: &[102, 103, 104, 124],
            jobs: TWO_KEYS,
            locked: &[(0, WHITE)],
            ..BASE
        }),
        ..USUAL
    },
    // k55coretkl
    Model {
        products: &[0x2B20],
        name: "K55 CORE TKL RGB",
        paint: colors(Handle::One, 9),
        settings: &[TO_1000, WindowsLock],
        body: Body::Keyboard(Keyboard {
            zones: &[strip("keys", "Keys", &[1, 2, 3, 4, 5, 6, 7, 8])],
            specials: &[102, 103, 104, 124],
            jobs: TWO_KEYS,
            locked: &[(0, WHITE)],
            ..BASE
        }),
        ..USUAL
    },
    // k55pro. Its map in the reference leaves the menu key to the program, which then does nothing.
    Model {
        products: &[0x1BA4],
        name: "K55 RGB PRO",
        paint: planes(6),
        settings: &[TO_1000, WindowsLock],
        body: Body::Keyboard(Keyboard {
            zones: &[strip("keys", "Keys", &[1, 2, 3, 4, 5])],
            map: plain(137, Handle::One),
            specials: KEYS_OF_K55,
            jobs: TWO_KEYS,
            locked: &[(0, WHITE)],
            ..BASE
        }),
        ..USUAL
    },
    // k55proXT
    Model {
        products: &[0x1BA1],
        name: "K55 RGB PRO XT",
        paint: planes(137),
        settings: &[TO_1000, Brightness(Level::Steps(5)), WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: FULL_WITH_G_KEYS,
            map: plain(137, Handle::One),
            specials: KEYS_OF_K55,
            jobs: TWO_KEYS,
            locked: &[(0, WHITE)],
            ..BASE
        }),
        ..USUAL
    },
    // k57rgbWU
    Model {
        products: &[0x1B6E],
        name: "K57 RGB WIRELESS",
        paint: planes(137),
        settings: &[TO_1000, Brightness(Level::Steps(3)), SleepTime, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: FULL_WITH_G_KEYS,
            map: plain(137, Handle::One),
            specials: KEYS_OF_K55,
            jobs: TWO_KEYS,
            locked: &[(1, WHITE)],
            ..BASE
        }),
        ..WIRELESS
    },
    // k60rgbpro
    Model {
        products: &[0x1BA0],
        name: "K60 RGB PRO",
        paint: planes(137),
        settings: &[TO_1000, Brightness(Level::Steps(10)), WindowsLock],
        body: Body::Keyboard(Keyboard { keys: FULL, map: plain(123, Handle::One), jobs: K60, ..BASE }),
        ..USUAL
    },
    // Only OpenRGB and ckb-next know this one. Both treat it like the one above, and the number of lights is theirs.
    Model {
        products: &[0x1B8D],
        name: "K60 RGB PRO SE",
        paint: planes(123),
        settings: &[TO_1000, Brightness(Level::Steps(10)), WindowsLock],
        body: Body::Keyboard(Keyboard { keys: FULL, map: plain(123, Handle::One), jobs: K60, ..BASE }),
        ..USUAL
    },
    // k60rgbprolp
    Model {
        products: &[0x1BAD],
        name: "K60 RGB PRO LOW PROFILE",
        paint: planes(137),
        settings: &[TO_1000, Brightness(Level::Steps(10)), WindowsLock],
        body: Body::Keyboard(Keyboard { keys: FULL, map: plain(123, Handle::One), jobs: K60, ..BASE }),
        ..USUAL
    },
    // k65plusWU. The reference counts two bytes too many here, on the K65 PRO MINI and on the K70 CORE. Its other drivers, ckb-next and OpenRGB do
    // not. It also keeps light 1 dark, although its map gives it to the space bar.
    Model {
        products: &[0x2B10, 0x2B11, 0x2B23],
        name: "K65 PLUS WIRELESS",
        paint: colors(Handle::Zero, 123),
        settings: &[BRIGHTNESS, SleepTime, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: &[ESCAPE, CLOSE_F_KEYS, LETTERS, SHORT_SHIFT, BAR, RIGHT_OF_K65_PLUS],
            map: layers(123, Handle::One, &[(18, 19), (47, 48), (55, 56), (58, 61), (64, 69)]),
            jobs: &[own(WithFn(F5), Darker), own(WithFn(F6), Brighter), own(WithFn(15), Lock)],
            dial: Dial::TurnsAndClicks(137),
            ..BASE
        }),
        ..WIRELESS
    },
    // k65pm
    Model {
        products: &[0x1BD7],
        name: "K65 PRO MINI",
        paint: colors(Handle::Zero, 130),
        settings: &[TO_8000, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: &[LOW_ESCAPE, LETTERS, SHORT_SHIFT, LONG_BAR, RIGHT_OF_K65_PRO],
            map: layers(
                130,
                Handle::Two,
                &[
                    (4, 4),
                    (7, 9),
                    (15, 15),
                    (19, 22),
                    (26, 26),
                    (30, 39),
                    (41, 41),
                    (43, 43),
                    (45, 48),
                    (51, 52),
                    (75, 76),
                    (78, 78),
                    (129, 129),
                ],
            ),
            specials: &[129],
            jobs: &[
                own(WithFn(X), Duty::Brightness),
                own(WithFn(WINDOWS), Lock),
                (WithFn(55), Hand(Mute)),
                (WithFn(56), Hand(PlayPause)),
                (WithFn(82), Hand(VolumeUp)),
                (WithFn(81), Hand(VolumeDown)),
                (WithFn(80), Hand(PreviousTrack)),
                (WithFn(79), Hand(NextTrack)),
            ],
            locked: &[(WINDOWS, RED)],
            ..BASE
        }),
        ..USUAL
    },
    // k65rm. Its map there calls the right Ctrl key 80, which is an arrow, but lights it as 109.
    Model {
        products: &[0x1BAF, 0x1BC3, 0x1BCF],
        name: "K65 RGB MINI",
        paint: colors(Handle::One, 123),
        settings: &[TO_8000, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: SMALL,
            map: layers(
                123,
                Handle::Two,
                &[(4, 4), (7, 9), (11, 22), (24, 24), (26, 26), (30, 39), (41, 43), (45, 48), (51, 52), (54, 56)],
            ),
            jobs: COMPACT,
            locked: &[(WINDOWS, RED)],
            ..BASE
        }),
        ..USUAL
    },
    // k70core. The key beside the dial does nothing by itself, and has no light of its own in the reference.
    Model {
        products: &[0x1BFD, 0x1BFF, 0x2B0A],
        name: "K70 CORE RGB",
        paint: colors(Handle::One, 123),
        settings: &[TO_1000, BRIGHTNESS, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: FULL,
            map: layers(125, Handle::Two, &[]),
            names: BESIDE_THE_DIAL,
            jobs: &[
                own(WithFn(F1), Lock),
                own(WithFn(F3), Darker),
                own(WithFn(F4), Brighter),
                (WithFn(F5), Hand(StopMedia)),
                (WithFn(F6), Hand(PreviousTrack)),
                (WithFn(F7), Hand(PlayPause)),
                (WithFn(F8), Hand(NextTrack)),
                (Alone(124), Hand(Mute)),
            ],
            dial: Dial::Turns,
            ..BASE
        }),
        ..USUAL
    },
    // k70coretkl
    Model {
        products: &[0x2B01],
        name: "K70 CORE TKL",
        paint: colors(Handle::One, 125),
        settings: &[TO_1000, BRIGHTNESS, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: &[PLAY_OF_K70_CORE, ESCAPE, F_KEYS, LETTERS, PAGES, ARROWS, LONG_SHIFT, BAR, BOTTOM],
            map: layers(125, Handle::Two, &[]),
            specials: &[124],
            names: BESIDE_THE_DIAL,
            jobs: &[
                own(WithFn(F3), Darker),
                own(WithFn(F4), Brighter),
                (WithFn(F5), Hand(StopMedia)),
                (WithFn(F6), Hand(PreviousTrack)),
                (WithFn(F7), Hand(PlayPause)),
                (WithFn(F8), Hand(NextTrack)),
            ],
            dial: Dial::Turns,
            ..BASE
        }),
        ..USUAL
    },
    // k70coretklWU. The map gives Fn + F5 to F8 to the keyboard, but the reference presses them as well. One of the two is too much.
    Model {
        products: &[0x2B02],
        name: "K70 CORE TKL WIRELESS",
        paint: colors(Handle::One, 123),
        settings: &[TO_1000, BRIGHTNESS, SleepTime, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: &[TOP_OF_K70_CORE_WIRELESS, ESCAPE, F_KEYS, LETTERS, PAGES, ARROWS, LONG_SHIFT, BAR, BOTTOM],
            map: KeyMap { renamed: &[1], ..layers(123, Handle::Two, &[(40, 40), (58, 65), (69, 69), (76, 76), (108, 108)]) },
            jobs: &[own(Alone(0), Lock), own(WithFn(F3), Darker), own(WithFn(F4), Brighter)],
            dial: Dial::Turns,
            locked: &[(1, RED)],
            ..BASE
        }),
        ..WIRELESS
    },
    // k70max. It has settings for how far a key has to go down, which are not offered: nobody knows whether they are kept.
    Model {
        products: &[0x1BC0],
        name: "K70 MAX",
        paint: colors(Handle::One, 142),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock, FlashTap],
        body: Body::Keyboard(Keyboard {
            keys: FULL_K70,
            zones: &[strip("logo", "Logo", &[137, 138])],
            map: plain(129, Handle::Two),
            specials: MEDIA_KEYS,
            jobs: TWO_KEYS,
            locked: &[(2, WHITE), (114, RED)],
            ..BASE
        }),
        ..USUAL
    },
    // k70pmWU. The first light of the edge has the number of the eleventh there. 1BD3 is the white one (OpenRGB).
    Model {
        products: &[0x1BB6, 0x1BD3],
        name: "K70 PRO MINI WIRELESS",
        paint: colors(Handle::One, 123),
        settings: &[TO_8000, BRIGHTNESS, SleepTime, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: SMALL,
            zones: &[ring(
                "edge",
                "Edge",
                &[58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85],
            )],
            map: layers(
                123,
                Handle::Two,
                &[(4, 4), (7, 9), (11, 22), (24, 24), (26, 26), (30, 39), (41, 43), (45, 48), (51, 52), (54, 56)],
            ),
            jobs: COMPACT,
            locked: &[(WINDOWS, RED)],
            ..BASE
        }),
        ..WIRELESS
    },
    // k70protkl. The reference and iCUE tell it about 131 lights, and an owner reports that it hangs until nobody writes any more. With 125 it works
    // on two keyboards (PeriHub 508, OpenRGB-K70-PRO-TKL), so the light for the game mode stays dark.
    Model {
        products: &[0x2B14],
        name: "K70 PRO TKL",
        paint: colors(Handle::One, 125),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock, FlashTap],
        body: Body::Keyboard(Keyboard {
            keys: &[PLAY_OF_K70_PRO, ESCAPE, F_KEYS, LETTERS, PAGES, ARROWS, LONG_SHIFT, BAR, BOTTOM],
            map: layers(125, Handle::Two, &[]),
            specials: &[124],
            names: BESIDE_THE_DIAL,
            jobs: &[
                own(Alone(130), Lock),
                own(WithFn(F3), Darker),
                own(WithFn(F4), Brighter),
                (WithFn(F5), Hand(StopMedia)),
                (WithFn(F6), Hand(PreviousTrack)),
                (WithFn(F7), Hand(PlayPause)),
                (WithFn(F8), Hand(NextTrack)),
            ],
            dial: Dial::TurnsAndClicks(129),
            ..BASE
        }),
        ..USUAL
    },
    // k70pro
    Model {
        products: &[0x1BB3, 0x1BC4, 0x1BC6, 0x1BD4],
        name: "K70 RGB PRO",
        paint: colors(Handle::One, 142),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: FULL_K70,
            zones: &[strip("logo", "Logo", &[137, 138])],
            map: layers(129, Handle::Two, &[]),
            specials: MEDIA_KEYS,
            jobs: TWO_KEYS,
            locked: &[(2, WHITE), (114, RED)],
            ..BASE
        }),
        ..USUAL
    },
    // k70rgbtklcs
    Model {
        products: &[0x1B73],
        name: "K70 RGB TKL",
        paint: colors(Handle::Zero, 129),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock],
        body: Body::Keyboard(K70_TKL),
        ..USUAL
    },
    Model {
        products: &[0x1BB9],
        name: "K70 RGB TKL CHAMPION SERIES",
        paint: colors(Handle::Zero, 129),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock],
        body: Body::Keyboard(K70_TKL),
        ..USUAL
    },
    // k95platinumXT
    Model {
        products: &[0x1B89],
        name: "K95 RGB PLATINUM XT",
        paint: planes(156),
        settings: &[TO_1000, Brightness(Level::Steps(3)), WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: &[TOP_OF_K70, MEDIA, ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, PAD, LONG_SHIFT, BAR, BOTTOM_OF_K95, COLUMN],
            zones: &[strip(
                "bar",
                "Light bar",
                &[137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154, 155],
            )],
            map: plain(137, Handle::One),
            specials: MEDIA_AND_G_KEYS,
            jobs: TWO_KEYS,
            locked: &[(114, RED)],
            ..BASE
        }),
        ..USUAL
    },
    // makr75WU
    Model {
        products: &[0x2B04],
        name: "MAKR 75",
        paint: colors(Handle::One, 146),
        settings: &[TO_8000, BRIGHTNESS, SleepTime, WindowsLock],
        body: Body::Keyboard(Keyboard {
            keys: &[ESCAPE, CLOSE_F_KEYS, LETTERS, SHORT_SHIFT, BAR, RIGHT_OF_MAKR],
            zones: &[ring("dial", "Dial", &[140, 141, 142, 143, 144, 145])],
            map: layers(123, Handle::Two, &[(22, 22), (58, 61), (64, 69)]),
            jobs: &[own(WithFn(F5), Darker), own(WithFn(F6), Brighter), own(WithFn(WINDOWS), Lock)],
            dial: Dial::Turns,
            locked: &[(0, WHITE), (WINDOWS, RED)],
            ..BASE
        }),
        ..WIRELESS
    },
    // clipperpromini60
    Model {
        products: &[0x2B31],
        name: "CLIPPER PRO MINI 60",
        speech: WITH_LOGIN,
        paint: colors(Handle::One, 137),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock, FlashTap],
        body: Body::Keyboard(Keyboard {
            keys: &[LOW_ESCAPE, LETTERS, LONG_SHIFT, LONG_BAR, BOTTOM_OF_CLIPPER],
            map: newest(137, 0x3F, &[(8, 8), (12, 12), (15, 21), (23, 23), (26, 26), (30, 43), (45, 49), (51, 52), (54, 56), (101, 101)]),
            jobs: &[own(WithFn(X), Duty::Brightness), own(WithFn(17), Darker), own(WithFn(16), Brighter), own(WithFn(WINDOWS), Lock)],
            locked: &[(WINDOWS, RED)],
            ..BASE
        }),
        ..USUAL
    },
    // galleon100sd. The dials and the screen on its right are a Stream Deck of their own.
    Model {
        products: &[0x2B0C],
        name: "GALLEON 100 SD",
        speech: Speech::Session { number: 0, has_login: true },
        paint: colors(Handle::One, 146),
        settings: &[PollingRate(&[1, 4, 7]), BRIGHTNESS, WindowsLock, FlashTap],
        body: Body::Keyboard(Keyboard {
            keys: &[ESCAPE, F_KEYS, PRINT, LETTERS, PAGES, ARROWS, LONG_SHIFT, BAR, BOTTOM_OF_GALLEON],
            zones: &[strip("bar", "Light bar", &[139, 140, 141, 142, 143, 144, 145])],
            map: newest(132, 0x39, &[(62, 68)]),
            specials: &[129],
            names: &[(129, "ai", "AI key")],
            jobs: &[own(WithFn(F3), Darker), own(WithFn(F4), Brighter), own(WithFn(WINDOWS), Lock)],
            locked: &[(WINDOWS, RED)],
            ..BASE
        }),
        ..USUAL
    },
    // vanguard96
    Model {
        products: &[0x2B0D],
        name: "VANGUARD 96",
        speech: WITHOUT_LOGIN,
        paint: colors(Handle::One, 137),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock, FlashTap],
        body: Body::Keyboard(VANGUARD),
        ..USUAL
    },
    // vanguard96pro
    Model {
        products: &[0x2B0E],
        name: "VANGUARD 96 PRO",
        speech: WITHOUT_LOGIN,
        paint: colors(Handle::One, 137),
        settings: &[TO_8000, BRIGHTNESS, WindowsLock, FlashTap],
        body: Body::Keyboard(VANGUARD),
        ..USUAL
    },
    // vanguard96WU
    Model {
        products: &[0x2B0F],
        name: "VANGUARD 96 WIRELESS",
        is_nameless: true,
        speech: WITHOUT_LOGIN,
        paint: colors(Handle::One, 137),
        settings: &[TO_8000, BRIGHTNESS, SleepTime, WindowsLock, FlashTap],
        body: Body::Keyboard(Keyboard {
            map: newest(139, 0x39, &[(19, 19), (60, 68), (89, 89), (91, 91), (95, 95), (97, 98)]),
            ..VANGUARD
        }),
        ..WIRELESS
    },
    // vanguard99airWU. Its map there leaves the Delete key to the program, which then does nothing.
    Model {
        products: &[0x2B21],
        name: "VANGUARD 99 AIR",
        is_nameless: true,
        speech: WITH_LOGIN,
        paint: colors(Handle::One, 144),
        settings: &[TO_8000, BRIGHTNESS, SleepTime, WindowsLock, FlashTap],
        body: Body::Keyboard(Keyboard {
            keys: &[ESCAPE, F_KEYS, LETTERS, SHORT_SHIFT, BAR, RIGHT_OF_VANGUARD_99, COLUMN],
            zones: &[ring("dial", "Dial", &[139, 140, 141, 142])],
            map: newest(141, 0x39, &[(12, 12), (18, 19), (56, 56), (58, 69), (89, 89), (91, 91), (95, 95), (97, 98)]),
            specials: &[131, 132, 133, 134, 135, 136, 137, 138],
            names: &[
                (131, "s1", "S1"),
                (132, "s2", "S2"),
                (133, "s3", "S3"),
                (134, "s4", "S4"),
                (135, "s5", "S5"),
                (136, "s6", "S6"),
                (137, "ai", "AI key"),
                (138, "stream.deck", "Stream Deck key"),
            ],
            ..VANGUARD
        }),
        ..WIRELESS
    },
];
