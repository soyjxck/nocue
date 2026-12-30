// SPDX-License-Identifier: GPL-3.0-or-later
// Ids, registers, ranges, lights and buttons from OpenLinkHub, src/devices, by Nikola Jurkovic, GPL-3.0-or-later:
// https://github.com/jurkovic-nikola/OpenLinkHub. The comment above each row names the driver there. The names of some lights come from OpenRGB,
// Controllers/CorsairPeripheralV2Controller/CorsairPeripheralV2Devices.cpp, GPL-2.0-or-later, and the published recordings of iCUE.
//! Mice and mats.
use nocue_bragi::File;

use crate::model::{
    Body, Button, Button::*, Dpi, Model, Mouse, Paint, Setting, Setting::*, Speech, StepLight, StepLight::*, Zone, dot, planes, strip,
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

pub(crate) const MATS: &[Model] = &[
    // mm700
    Model { products: &[0x1B9B], name: "MM700 RGB", paint: planes(3), body: Body::Mat(MAT), ..USUAL },
    Model { products: &[0x1BC9], name: "MM700 3XL RGB", paint: planes(3), body: Body::Mat(MAT), ..USUAL },
];
const MAT: &[Zone] = &[dot("left", "Left edge", &[0]), dot("right", "Right edge", &[1]), dot("logo", "Logo", &[2])];

const TO_1000: Setting = PollingRate(&[1, 2, 3, 4]);
const TO_8000: Setting = PollingRate(&[1, 2, 3, 4, 5, 6, 7]);
/// Low, medium and high.
const LIFT: Setting = LiftHeight(&[2, 3, 4]);
/// Also very low.
const LIFT_LOWER: Setting = LiftHeight(&[7, 2, 3, 4]);

const SIDE: &[Button] = &[
    Left,
    Right,
    Middle,
    Dpi,
    Profile,
    Side(1),
    Side(2),
    Side(3),
    Side(4),
    Side(5),
    Side(6),
    Side(7),
    Side(8),
    Side(9),
    Side(10),
    Side(11),
    Side(12),
];

const BOTH: &[u8] = &[0x20];
const EACH: &[u8] = &[0x21, 0x22];

const fn dpi(registers: &'static [u8], lowest: u16, highest: u16) -> Dpi {
    Dpi { registers, lowest, highest, steps: &[400, 800, 1200, 1600, 3200] }
}
const fn dpi_of_three(registers: &'static [u8], lowest: u16, highest: u16) -> Dpi {
    Dpi { registers, lowest, highest, steps: &[800, 1500, 3000] }
}
const fn mouse(zones: &'static [Zone], buttons: &'static [Button], dpi: Dpi, step_light: StepLight) -> Body {
    Body::Mouse(Mouse { zones, buttons, dpi, step_light })
}

const LOGO: Zone = dot("logo", "Logo", &[0]);
const WHEEL: Zone = dot("wheel", "Scroll wheel", &[1]);
const DARK_CORE: Body = mouse(
    &[
        dot("wheel", "Scroll wheel", &[0]),
        strip("side", "Side buttons", &[1, 2, 3, 4]),
        dot("left", "Rear left", &[5]),
        dot("logo", "Logo", &[6]),
        dot("right", "Rear right", &[7]),
    ],
    &[Left, Right, Middle, Forward, Back, DpiUp, DpiDown, Profile],
    dpi_of_three(EACH, 100, 18_000),
    Row([8, 9, 10]),
);
const IRONCLAW: &[Zone] = &[LOGO, WHEEL, dot("front", "Front", &[2])];
const IRONCLAW_BUTTONS: &[Button] = &[Left, Right, Middle, Forward, Back, DpiUp, DpiDown, ProfileUp, ProfileDown, Extra];
const SIX: &[Button] = &[Left, Right, Middle, Forward, Back, Dpi];
const SIX_BACK_FIRST: &[Button] = &[Left, Right, Middle, Back, Forward, Dpi];
const M75: &[Zone] = &[LOGO, dot("bottom", "Underside", &[1])];

pub(crate) const MICE: &[Model] = &[
    // darkcorergbproWU, darkcorergbproW
    Model {
        products: &[0x1B80],
        name: "DARK CORE RGB PRO",
        paint: planes(12),
        settings: &[TO_1000, AngleSnapping, ButtonResponse, SleepTime],
        body: DARK_CORE,
        ..WIRELESS
    },
    // darkcorergbproseWU, darkcorergbproseW
    Model {
        products: &[0x1B7E],
        name: "DARK CORE RGB PRO SE",
        paint: planes(12),
        settings: &[TO_1000, AngleSnapping, ButtonResponse, SleepTime],
        body: DARK_CORE,
        ..WIRELESS
    },
    // darkstarWU, darkstarW. Light 2 belongs to nothing that the reference knows.
    Model {
        products: &[0x1BB2],
        name: "DARKSTAR RGB WIRELESS",
        paint: planes(13),
        settings: &[TO_1000, LIFT_LOWER, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(
            &[strip("front", "Front", &[0, 1]), strip("side", "Side", &[3, 4, 5, 6, 7, 8]), dot("logo", "Logo", &[9])],
            &[
                Left,
                Right,
                Middle,
                WheelLeft,
                WheelRight,
                Side(1),
                Side(2),
                Side(3),
                Side(4),
                Forward,
                Back,
                DpiUp,
                DpiDown,
                ProfileUp,
                ProfileDown,
            ],
            dpi(BOTH, 100, 26_000),
            Row([10, 11, 12]),
        ),
        ..WIRELESS
    },
    // harpoonWU, harpoonW
    Model {
        products: &[0x1B5E],
        name: "HARPOON RGB WIRELESS",
        paint: planes(2),
        settings: &[TO_1000, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(&[dot("logo", "Logo", &[1])], &[Left, Right, Middle, Dpi, Back, Forward], dpi(BOTH, 200, 10_000), Color(0)),
        ..WIRELESS
    },
    // harpoonV2WU, harpoonV2W. The list of buttons there says that bit 3 is the DPI button and bit 5 "forward", but the code that steps the DPI
    // listens to bit 5.
    Model {
        products: &[0x2B2E],
        name: "HARPOON V2 WIRELESS",
        paint: planes(2),
        settings: &[TO_1000, LIFT, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(&[LOGO], &[Left, Right, Middle, Dpi, Back, Forward], dpi(BOTH, 100, 26_000), Color(1)),
        is_nameless: true,
        waits_for: Some("somebody who has one and can say which button is the one for DPI"),
        ..WIRELESS
    },
    // ironclawWU, ironclawW
    Model {
        products: &[0x1B4C],
        name: "IRONCLAW RGB WIRELESS",
        paint: planes(6),
        settings: &[TO_1000, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(IRONCLAW, IRONCLAW_BUTTONS, dpi_of_three(EACH, 200, 18_000), Row([3, 4, 5])),
        ..WIRELESS
    },
    // ironclawSEWU, ironclawSEW
    Model {
        products: &[0x2B32],
        name: "IRONCLAW WIRELESS SE",
        paint: planes(6),
        settings: &[TO_1000, LIFT, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(IRONCLAW, IRONCLAW_BUTTONS, dpi_of_three(EACH, 100, 26_000), Row([3, 4, 5])),
        ..WIRELESS
    },
    // katarpro. OpenRGB counts two lights here and on the XT. OpenLinkHub and ckb-next count one, and an XT went blue that way (PeriHub 539).
    Model {
        products: &[0x1B93],
        name: "KATAR PRO",
        paint: planes(1),
        settings: &[TO_1000, ButtonResponse],
        body: mouse(&[dot("wheel", "Scroll wheel", &[0])], SIX, dpi_of_three(BOTH, 200, 12_400), Flash),
        ..USUAL
    },
    // katarproxt
    Model {
        products: &[0x1BAC],
        name: "KATAR PRO XT",
        paint: planes(1),
        settings: &[TO_1000, ButtonResponse],
        body: mouse(&[dot("wheel", "Scroll wheel", &[0])], SIX_BACK_FIRST, dpi_of_three(EACH, 100, 18_000), Flash),
        ..USUAL
    },
    // m55
    Model {
        products: &[0x2B03],
        name: "M55",
        paint: Paint { file: File::RGB_01, lights: 1, spare: 0 },
        settings: &[TO_1000, AngleSnapping, ButtonResponse],
        body: mouse(&[], SIX, dpi(BOTH, 100, 16_000), Color(0)),
        ..USUAL
    },
    // m55W: only behind a receiver
    Model {
        products: &[0x1BFB],
        name: "M55 WIRELESS",
        paint: planes(1),
        settings: &[AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(&[], SIX, dpi(BOTH, 100, 16_000), Color(0)),
        ..WIRELESS
    },
    // m55rgbpro
    Model {
        products: &[0x1B70],
        name: "M55 RGB PRO",
        paint: planes(2),
        settings: &[TO_1000, LeftHand],
        body: mouse(
            &[dot("logo", "Logo", &[1])],
            &[Left, Right, Middle, LeftBack, LeftForward, RightBack, RightForward, Dpi],
            dpi(BOTH, 200, 12_400),
            Color(0),
        ),
        ..USUAL
    },
    // m65rgbultra
    Model {
        products: &[0x1B9E],
        name: "M65 RGB ULTRA",
        paint: planes(3),
        settings: &[TO_8000, LIFT_LOWER, AngleSnapping, ButtonResponse],
        body: mouse(&[LOGO, WHEEL], &[Left, Right, Middle, Back, Forward, DpiUp, DpiDown, Sniper], dpi(EACH, 100, 26_000), Color(2)),
        ..USUAL
    },
    // m65rgbultraWU, m65rgbultraW
    Model {
        products: &[0x1BB5, 0x1BD6],
        name: "M65 RGB ULTRA WIRELESS",
        paint: planes(2),
        settings: &[TO_1000, LIFT_LOWER, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(&[LOGO], &[Left, Right, Middle, Forward, Back, DpiUp, DpiDown, Sniper], dpi(EACH, 100, 26_000), Color(1)),
        ..WIRELESS
    },
    // m75
    Model {
        products: &[0x1BF0],
        name: "M75",
        paint: planes(2),
        settings: &[TO_8000, LIFT, AngleSnapping, ButtonResponse, LeftHand, SleepTime],
        body: mouse(M75, &[Left, Right, Middle, LeftBack, LeftForward, RightBack, RightForward, Dpi], dpi(EACH, 100, 26_000), Flash),
        ..USUAL
    },
    // m75WU, m75W. The reference offers up to 8000 Hz, Corsair promises 1000.
    Model {
        products: &[0x1BF1, 0x2B08],
        name: "M75 WIRELESS",
        paint: planes(2),
        settings: &[TO_1000, LIFT, AngleSnapping, ButtonResponse, LeftHand, SleepTime],
        body: mouse(M75, &[Left, Right, Middle, LeftForward, LeftBack, RightForward, RightBack, Dpi], dpi(EACH, 100, 26_000), Flash),
        ..WIRELESS
    },
    // m75AirWU, m75AirW. Before a new polling rate the reference sends a command that nobody can explain, so there is no polling rate here.
    Model {
        products: &[0x1BF2],
        name: "M75 AIR WIRELESS",
        paint: planes(1),
        settings: &[LIFT, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(
            &[],
            &[Left, Right, Middle, Forward, Back],
            Dpi { registers: EACH, lowest: 100, highest: 26_000, steps: &[1200] },
            Color(0),
        ),
        ..WIRELESS
    },
    // nightsabreWU, nightsabreW
    Model {
        products: &[0x1BB8],
        name: "NIGHTSABRE WIRELESS",
        paint: planes(15),
        settings: &[TO_1000, LIFT, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(
            &[
                strip("front", "Front", &[0, 1]),
                strip("left", "Left side", &[2, 3, 4]),
                strip("right", "Right side", &[5, 6, 7]),
                dot("logo", "Logo", &[8]),
                strip("rear", "Rear", &[9, 10, 11]),
            ],
            &[Left, Right, Middle, WheelLeft, WheelRight, Forward, Back, DpiUp, DpiDown, ProfileUp, ProfileDown],
            dpi(BOTH, 100, 26_000),
            Row([12, 13, 14]),
        ),
        ..WIRELESS
    },
    // nightswordv2WU, nightswordv2W
    Model {
        products: &[0x2B1C],
        name: "NIGHTSWORD V2 WIRELESS",
        speech: Speech::Session { number: 1, has_login: true },
        paint: planes(3),
        settings: &[TO_8000, LIFT, AngleSnapping, SleepTime, Surface, MotionSync, RippleControl],
        body: mouse(
            &[LOGO, WHEEL, dot("bottom", "Underside", &[2])],
            &[Left, Right, Middle, WheelLeft, WheelRight, Forward, Back, Profile, DpiUp, DpiDown, StreamDeck],
            dpi(BOTH, 100, 26_000),
            Flash,
        ),
        ..WIRELESS
    },
    // sabreprocs
    Model {
        products: &[0x1B7A],
        name: "SABRE PRO CS",
        paint: planes(1),
        settings: &[TO_8000, AngleSnapping, ButtonResponse],
        body: mouse(&[], SIX_BACK_FIRST, dpi(EACH, 100, 18_000), Color(0)),
        ..USUAL
    },
    // sabrergbpro
    Model {
        products: &[0x1B79],
        name: "SABRE RGB PRO",
        paint: planes(5),
        settings: &[TO_8000, AngleSnapping, ButtonResponse],
        body: mouse(&[LOGO, WHEEL], SIX_BACK_FIRST, dpi(EACH, 100, 18_000), Row([4, 3, 2])),
        ..USUAL
    },
    // sabrergbproWU, sabrergbproW. The reference counts four lights, but places the colours as if there were three.
    Model {
        products: &[0x1B98],
        name: "SABRE RGB PRO WIRELESS",
        paint: Paint { file: File::PLANES, lights: 3, spare: 3 },
        settings: &[TO_1000, LIFT, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(&[LOGO], &[Left, Right, Middle, Forward, Back, Dpi, Profile], dpi(BOTH, 100, 26_000), Color(1)),
        ..WIRELESS
    },
    // sabrev3proWU, sabrev3proW
    Model {
        products: &[0x2B43],
        name: "SABRE V3 PRO",
        is_nameless: true,
        speech: Speech::Session { number: 1, has_login: true },
        paint: planes(1),
        settings: &[TO_8000, LIFT, AngleSnapping, SleepTime, Surface, MotionSync, RippleControl],
        body: mouse(&[], &[Left, Right, Middle, Forward, Back], dpi(BOTH, 100, 42_000), Color(0)),
        ..WIRELESS
    },
    // scimitar
    Model {
        products: &[0x1BE3],
        name: "SCIMITAR RGB ELITE",
        paint: planes(5),
        settings: &[TO_1000, AngleSnapping],
        body: mouse(&[LOGO, WHEEL, dot("front", "Front", &[2]), dot("side", "Side buttons", &[3])], SIDE, dpi(EACH, 100, 18_000), Color(4)),
        ..USUAL
    },
    // scimitarWU, scimitarW. The fourth light is the one for the profile.
    Model {
        products: &[0x1BDB],
        name: "SCIMITAR RGB ELITE WIRELESS",
        paint: planes(4),
        settings: &[TO_1000, LIFT, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(&[LOGO, dot("side", "Side buttons", &[1])], SIDE, dpi(BOTH, 100, 26_000), Color(2)),
        ..WIRELESS
    },
    // scimitarSEWU, scimitarSEW
    Model {
        products: &[0x2B22],
        name: "SCIMITAR ELITE WIRELESS SE",
        paint: planes(4),
        settings: &[TO_1000, LIFT, AngleSnapping, ButtonResponse, SleepTime],
        body: mouse(&[LOGO, dot("side", "Side buttons", &[1])], SIDE, dpi(BOTH, 100, 33_000), Color(2)),
        ..WIRELESS
    },
];

/// Its receiver knows no other mouse and gives no list, so there is no id to tell it by.
// katarproW. Changing the polling rate of only the mouse or only the receiver breaks the connection, so there is none here.
pub(crate) const KATAR_PRO_WIRELESS: Model = Model {
    name: "KATAR PRO WIRELESS",
    paint: planes(1),
    settings: &[ButtonResponse, SleepTime],
    body: mouse(&[], SIX, Dpi { registers: BOTH, lowest: 200, highest: 10_000, steps: &[400, 800, 1200] }, Color(0)),
    ..WIRELESS
};
