// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline guidance for peripheral cable PIDs. A receiver never identifies a peer.
pub mod watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Receiver,
    Bluetooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub pid: u16,
    pub name: &'static str,
    pub kind: &'static str,
    pub multipoint: bool,
    pub bluetooth: bool,
    guide: &'static str,
    bluetooth_step: &'static str,
}

const fn entry(
    pid: u16,
    name: &'static str,
    kind: &'static str,
    multipoint: bool,
    guide: &'static str,
    bluetooth_step: &'static str,
) -> Model {
    Model { pid, name, kind, multipoint, bluetooth: !bluetooth_step.is_empty(), guide, bluetooth_step }
}

const MULTIPOINT: &str = "https://help.corsair.com/hc/en-us/articles/4403252301965-iCUE-How-to-Set-up-SLIPSTREAM-Multipoint-in-iCUE";
const FAQ: &str = "https://help.corsair.com/hc/en-us/articles/4403176744717-SLIPSTREAM-Multipoint-FAQ";
const MOUSE: &str = "https://help.corsair.com/hc/en-us/articles/360041190571-Pair-a-wireless-mouse-in-iCUE";
const HEADSET: &str =
    "https://help.corsair.com/hc/en-us/articles/6268290956173-How-to-Pair-a-Slipstream-wireless-headset-with-its-wireless-receiver";
const VOID: &str = "https://help.corsair.com/hc/en-us/articles/360025279392-How-to-Pair-the-VOID-RGB-PRO-VOID-RGB-ELITE-Wireless-Headset-and-Wireless-Receiver-Dongle";
const K57: &str = "https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/NA_K57_RGB_Wireless_QSG_WEB.pdf";
const K70_MINI: &str = "https://help.corsair.com/hc/en-us/articles/8166747984269-K70-PRO-MINI-WIRELESS-Keyboard-shortcut-guide";
const K100: &str =
    "https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/49_002517_AC_CN_K100_RGB_AirWireless_WEB_QSG_F.pdf";
const SABRE: &str = "https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/49_002419_CN_AA_Sabre_RGB_Pro_Wireless_ChampionSeries_QSG.pdf";
const XT: &str = "https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/CN_VIRTUOSO_RGB_Wireless_XT_QSG_AC.pdf";

macro_rules! guide {
    ($path:literal) => {
        concat!("https://www.corsair.com/us/en/explorer/gamer/", $path, "/")
    };
}

const K65: &str = "Switch to Bluetooth. For another slot, hold Fn and BLE1, BLE2 or BLE3 for three seconds.";
const DPI_UP: &str = "Hold DPI Up while switching the mouse from off to Bluetooth.";
const DPI_CYCLE: &str = "Hold DPI Cycle while switching the mouse from off to Bluetooth.";
const DPI_TOGGLE: &str = "Hold DPI Toggle while switching the mouse from off to Bluetooth.";
const PROFILE_UP: &str = "Hold Profile Up while switching the mouse from off to Bluetooth.";
const PROFILE_CYCLE: &str = "Hold Profile Cycle while switching the mouse from off to Bluetooth.";
const M75: &str = "In Bluetooth mode, hold Power until the lights go out. Hold DPI and Power together until blue flashes.";
const SABRE_V2: &str = "Switch to Bluetooth. To change hosts, hold the DPI/Bluetooth button for three seconds until blue flashes.";

/// USB cable IDs from the noCUE inventory. Limit sharing to the reviewed subset in
/// integrations/firmware/check.py. A similar name or radio protocol is insufficient.
pub const MODELS: &[Model] = &[
    entry(0x1B6E, "K57 RGB WIRELESS", "keyboard", true, K57, "Turn on the keyboard. Hold Fn + F6 until the light blinks blue."),
    entry(0x1BB6, "K70 PRO MINI WIRELESS", "keyboard", true, K70_MINI, "Hold Fn with T, Y or G to pair host 1, 2 or 3."),
    entry(0x1BAB, "K100 AIR WIRELESS", "keyboard", true, K100, "Hold Fn and the Bluetooth key for host 1, 2 or 3 until it flashes."),
    entry(
        0x2B02,
        "K70 CORE TKL WIRELESS",
        "keyboard",
        false,
        guide!("keyboards/k70-core-tkl-wireless"),
        "Switch to Bluetooth. For another slot, hold Fn and BLE1, BLE2 or BLE3 for two seconds.",
    ),
    entry(
        0x2B0F,
        "VANGUARD 96 WIRELESS",
        "keyboard",
        false,
        guide!("keyboards/vanguard-96-wireless"),
        "Switch to Bluetooth. Hold Fn with numpad minus, plus or Enter for two seconds for host 1, 2 or 3.",
    ),
    entry(
        0x2B21,
        "VANGUARD 99 AIR",
        "keyboard",
        false,
        guide!("keyboards/vanguard-air-99"),
        "Unplug the cable and switch to Bluetooth. Hold Fn with Home, PgUp or PgDn for two seconds for host 1, 2 or 3.",
    ),
    entry(0x2B10, "K65 PLUS WIRELESS", "keyboard", false, guide!("keyboards/k65-plus-wireless"), K65),
    entry(0x2B11, "K65 PLUS WIRELESS", "keyboard", false, guide!("keyboards/k65-plus-wireless"), K65),
    entry(0x2B23, "K65 PLUS WIRELESS", "keyboard", false, guide!("keyboards/k65-plus-wireless"), K65),
    entry(
        0x2B04,
        "MAKR 75",
        "keyboard",
        false,
        guide!("keyboards/makr-75"),
        "Requires the wireless module. Press Bluetooth to select a slot, then hold Bluetooth to start pairing.",
    ),
    entry(0x1B4C, "IRONCLAW RGB WIRELESS", "mouse", true, guide!("mice/ironclaw-rgb-wireless"), PROFILE_UP),
    entry(0x1B5E, "HARPOON RGB WIRELESS", "mouse", true, guide!("mice/harpoon-rgb-wireless"), DPI_CYCLE),
    entry(0x1B98, "SABRE RGB PRO WIRELESS", "mouse", true, SABRE, DPI_CYCLE),
    entry(0x1BB5, "M65 RGB ULTRA WIRELESS", "mouse", true, guide!("mice/m65-rgb-ultra-wireless"), DPI_UP),
    entry(0x1BD6, "M65 RGB ULTRA WIRELESS", "mouse", true, guide!("mice/m65-rgb-ultra-wireless"), DPI_UP),
    entry(
        0x1BF2,
        "M75 AIR WIRELESS",
        "mouse",
        true,
        guide!("mice/m75-air-wireless"),
        "In Bluetooth mode, hold Power until the lights go out. Hold the scroll wheel and Power until blue flashes.",
    ),
    entry(0x1BB2, "DARKSTAR RGB WIRELESS", "mouse", true, guide!("mice/darkstar-wireless"), DPI_UP),
    entry(0x1BB8, "NIGHTSABRE WIRELESS", "mouse", true, guide!("mice/nightsabre-wireless"), DPI_UP),
    entry(0x1BDB, "SCIMITAR RGB ELITE WIRELESS", "mouse", true, guide!("mice/scimitar-elite-wireless"), DPI_TOGGLE),
    entry(
        0x2B2E,
        "HARPOON V2 WIRELESS",
        "mouse",
        false,
        guide!("mice/harpoon-v2-wireless"),
        "Switch to Bluetooth. To change hosts, unplug the cable, switch off, hold DPI, switch to Bluetooth and release DPI.",
    ),
    entry(0x2B25, "SABRE V2 PRO CF", "mouse", false, guide!("mice/sabre-v2-pro-wireless-cf"), SABRE_V2),
    entry(0x2B29, "SABRE V2 PRO MG", "mouse", false, guide!("mice/sabre-v2-pro-wireless-mg"), SABRE_V2),
    entry(0x2B43, "SABRE V3 PRO", "mouse", false, guide!("mice/sabre-v3-pro-purevector-ultralight"), ""),
    entry(0x1B80, "DARK CORE RGB PRO", "mouse", false, guide!("mice/dark-core-rgb-pro"), PROFILE_CYCLE),
    entry(0x1B7E, "DARK CORE RGB PRO SE", "mouse", false, guide!("mice/dark-core-rgb-pro-se"), PROFILE_CYCLE),
    entry(0x1BF1, "M75 WIRELESS", "mouse", false, guide!("mice/m75-wireless"), M75),
    entry(0x2B08, "M75 WIRELESS", "mouse", false, guide!("mice/m75-wireless"), M75),
    entry(0x2B32, "IRONCLAW WIRELESS SE", "mouse", false, guide!("mice/ironclaw-wireless-se"), PROFILE_UP),
    entry(0x2B22, "SCIMITAR ELITE WIRELESS SE", "mouse", false, guide!("mice/scimitar-elite-wireless-se"), DPI_TOGGLE),
    entry(0x0A69, "HS80 RGB WIRELESS", "headset", true, HEADSET, ""),
    entry(0x0A41, "VIRTUOSO RGB WIRELESS", "headset", true, HEADSET, ""),
    entry(0x0A43, "VIRTUOSO RGB WIRELESS", "headset", true, HEADSET, ""),
    entry(0x0A3D, "VIRTUOSO RGB WIRELESS SE", "headset", true, HEADSET, ""),
    entry(0x0A3F, "VIRTUOSO RGB WIRELESS SE", "headset", true, HEADSET, ""),
    entry(
        0x0A62,
        "VIRTUOSO RGB WIRELESS XT",
        "headset",
        true,
        XT,
        "Hold the multifunction button for 3 to 5 seconds to turn Bluetooth on. Hold again until red and blue alternate.",
    ),
    entry(0x0A54, "VOID ELITE WIRELESS on its charging cable", "headset", false, VOID, ""),
];

pub fn model(pid: u16) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.pid == pid)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub action: &'static str,
    pub steps: Vec<&'static str>,
}

fn hold(reason: &'static str, source: &'static str) -> Plan {
    Plan { action: "hold", steps: vec![reason, source] }
}

fn guide(action: &'static str, instructions: &[&'static str]) -> Plan {
    let tools = if action == "pair-bluetooth-guide" {
        "Close competing device tools. Check the Bluetooth name and any prompts before accepting."
    } else {
        "Use a PC free of noCUE and competing tools. Stop if the model, controls or prompts differ."
    };
    guide_with(action, tools, instructions)
}

fn guide_with(action: &'static str, tools: &'static str, instructions: &[&'static str]) -> Plan {
    let mut steps =
        vec!["Resolve any firmware check, update or pause first. Keep cooling active and have a spare input device ready.", tools];
    steps.extend_from_slice(instructions);
    Plan { action, steps }
}

/// One device for Bluetooth or its original adapter, two or three for SLIPSTREAM Multipoint.
/// This cannot establish receiver ownership, firmware readiness or the actual link state.
pub fn plan(mode: Mode, pids: &[u16]) -> Plan {
    const HELP: &str = "https://help.corsair.com/hc/en-us";
    if !(1..=3).contains(&pids.len()) {
        return hold("Use one to three peripheral USB cable IDs.", MULTIPOINT);
    }
    if mode == Mode::Bluetooth && pids.len() != 1 {
        return hold("Pair one Bluetooth device at a time. Multipoint uses a USB receiver.", MULTIPOINT);
    }
    let Some(models) = pids.iter().map(|&pid| model(pid)).collect::<Option<Vec<_>>>() else {
        return hold("No reviewed pairing steps. Check each peripheral's USB cable ID. A receiver ID cannot identify its peer.", HELP);
    };
    if let [device] = models.as_slice() {
        return match mode {
            Mode::Receiver => receiver(device),
            Mode::Bluetooth if device.bluetooth => guide(
                "pair-bluetooth-guide",
                &[
                    "Pairing can replace an existing Bluetooth link. Choose an unused slot if available.",
                    "Start adding a Bluetooth device on the host. No USB receiver is needed.",
                    device.bluetooth_step,
                    "Select the matching device on the host, follow its prompts and test the connection.",
                    device.guide,
                ],
            ),
            Mode::Bluetooth => hold("No reviewed Bluetooth procedure for this model. Check the exact variant with Corsair.", HELP),
        };
    }
    if models.iter().any(|m| !m.multipoint) {
        return hold("This combination is outside the reviewed Multipoint list. Keep each device on its original adapter.", MULTIPOINT);
    }
    if models.iter().any(|m| models.iter().filter(|other| m.kind == other.kind).count() > 1) {
        return hold("Multipoint supports at most one mouse, one keyboard and one headset.", MULTIPOINT);
    }
    let adapter = if models.iter().any(|m| m.kind == "headset") {
        "Use the headset's own receiver and put the headset in USB mode."
    } else {
        "Use the keyboard or mouse's original receiver."
    };
    guide(
        "pair-multipoint-guide",
        &[
            "Confirm all models on Corsair's Multipoint list. Keep the other receivers for recovery.",
            adapter,
            "In iCUE 5.14 or newer, select the receiver and choose Connections > Pair. Connect each device directly by USB.",
            "Stop if unavailable or firmware is required. Choose Start Process and leave all devices connected until it finishes.",
            "Choose Close, switch each device to SLIPSTREAM and test without cables.",
            MULTIPOINT,
            FAQ,
        ],
    )
}

fn receiver(m: &Model) -> Plan {
    match m.pid {
        0x2B02 | 0x2B0F | 0x2B21 => guide_with(
            "pair-keyboard-guide",
            "Close competing tools. To check a new pairing in noCUE, start the watch and wait for the shortcut.",
            &[
                "Plug in the original adapter directly. Unplug the keyboard cable and select 2.4 GHz.",
                "If it does not reconnect, hold Fn + Delete for two seconds to start RF pairing.",
                if m.pid == 0x2B02 {
                    "Rapid white flashes indicate pairing. Wait for solid white and test typing."
                } else {
                    "Test typing wirelessly. Check the keyboard guide if it does not connect."
                },
                m.guide,
            ],
        ),
        0x2B10 | 0x2B11 | 0x2B23 => guide(
            "pair-keyboard-guide",
            &[
                "Have the original adapter ready. Select 2.4 GHz and hold Fn + Delete for three seconds.",
                "Insert the adapter while Delete and the indicator flash, within 120 seconds. Test typing wirelessly.",
                m.guide,
            ],
        ),
        0x0A54 => guide(
            "pair-headset-guide",
            &[
                "Confirm VOID RGB ELITE Wireless on the label and plug in its original receiver. Stop for VOID V2.",
                "Check the guide's picture. Press the pinhole by the receiver LED with a paper clip until the LED flashes rapidly.",
                "Hold the headset power button until the receiver light stays on. Test wireless audio.",
                m.guide,
            ],
        ),
        0x2B2E | 0x2B25 | 0x2B29 => guide(
            "pair-web-hub-guide",
            &[
                "Charge the mouse, select 2.4 GHz and connect its original receiver. Authorize only that receiver in Corsair Web Hub.",
                if m.pid == 0x2B2E {
                    "Open the receiver card's three-dot menu, choose Pair and select the mouse."
                } else {
                    "Choose Device Setting > Pair on the receiver."
                },
                "Follow the prompts to completion and test pointer movement wirelessly. Avoid resets.",
                "https://www.corsair.com/web-hub/index.html",
                m.guide,
            ],
        ),
        0x2B43 => guide(
            "pair-utility-guide",
            &[
                "Only for SABRE v3 PRO PureVector ULTRALIGHT. Connect its original receiver by data cable. Set the mouse to 2.4 GHz.",
                "In Corsair Firmware Update Utility choose Add Device. Authorize only the SABRE v3 PRO WIRELESS USB Receiver.",
                "Choose Pair from the receiver card's three-dot menu. Stop at any firmware update prompt.",
                "Hold left click, right click and the wheel button together for two seconds. Move close while yellow flashes.",
                "Check for two seconds of solid yellow, then test pointer movement.",
                "https://www.corsair.com/firmware-updater/index.html",
                m.guide,
            ],
        ),
        _ if m.kind == "mouse" => guide(
            "pair-icue-guide",
            &[
                "Select 2.4 GHz. In iCUE select the mouse, then Device Settings > USB Wireless Receiver Pairing > Pair.",
                "Connect the mouse by cable and its original receiver directly. Choose Start Process.",
                "Wait for completion, unplug the cable and test pointer movement.",
                MOUSE,
                m.guide,
            ],
        ),
        _ if m.kind == "headset" => guide(
            "pair-icue-guide",
            &[
                "Select wired USB mode. Connect the headset cable and its original receiver to separate rear USB ports.",
                "In iCUE select the receiver, then Connections > Pair > Start Process. Wait for completion and test wirelessly.",
                HEADSET,
            ],
        ),
        _ => guide(
            "pair-icue-guide",
            &[
                "Connect the original adapter. In iCUE Device Settings start keyboard receiver pairing. Stop if unavailable.",
                match m.pid {
                    0x1B6E => "Hold Fn + F5 for two seconds.",
                    0x1BB6 => "Hold Fn + Caps Lock to start adapter pairing.",
                    0x2B04 => "Requires the MAKR 75 wireless module. Hold its wireless button to start pairing.",
                    _ => "Follow the keyboard manual to switch to SLIPSTREAM.",
                },
                "Wait for completion and test typing wirelessly.",
                m.guide,
            ],
        ),
    }
}
