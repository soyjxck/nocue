# Hardware compatibility

[Back to the README](../README.md) · [Cooling](#cooling) · [Lighting and screens](#lighting-and-screens) · [Sensors](#sensors) · [Peripherals](#peripherals) · [Report a device](#report-a-device)

**noCUE 0.2.0 preview for Windows x64.** On an H150i ELITE LCD XT with a Commander Core `0C32`, the service reported coolant temperature, pump speed and six fan speeds before and after the upgrade. That check covers one PC. The other entries below describe what the drivers implement. Most have only been exercised with simulated devices.

## Check your device

1. Open **Devices**. Select the controller to see its readings, firmware when available, and the controls it offers. A device listed under “can't control … yet” is recognised by name only.
2. For USB devices, match the **product ID** as well as the name on the box. In Windows Device Manager, open the device's **Properties → Details → Hardware Ids**. For example, `VID_1B1C&PID_0C32` means Corsair, product `0C32`. A pump controller, LCD cap and wireless receiver can each have their own ID.
3. For an unconfirmed cooler, **Not now** leaves control with the device or iCUE. **Let noCUE control it** allows noCUE to try the driver. Change this later under **Devices → your controller → Who controls it**. Only Commander Core `0C32` is enabled by default for cooling. A device can still refuse control if its USB interface or replies differ from what the driver expects.

## Cooling

| Controller or cooler | USB product IDs | What to expect |
| --- | --- | --- |
| [Commander Core](../crates/cooler/src/model.rs) | `0C32`, `0C1C` | Pump, up to six fan channels, coolant and lighting. Requires a detected pump. Other Core revisions such as `0C1D` and `0C3C`–`0C3E` have no driver here. |
| Commander Core XT and Commander Duo | `0C2A`, `0C56` | Six and two motor ports respectively, plus lighting. Neither supplies its own coolant reading. |
| [Commander PRO and Obsidian 1000D](../crates/nodes/src/models.rs) | `0C10`, `1D00` | Six fan ports, temperature probes and lighting. These controllers can keep their last speed indefinitely. On a normal stop the driver requests **Fan speed without noCUE** (default 100%). Emergency recovery requests full speed. |
| [iCUE LINK System Hub](../crates/link/src/catalog.rs) | `0C3F` | Supported chains include QX, LX and RX fans, LINK and TITAN AIOs, XD5/XD6 pumps and selected lighting and sensor modules. An unknown device type or variant can prevent control of the whole chain. |
| [Hydro RGB Platinum and Platinum SE](../crates/hydro/src/models.rs) | `0C17`, `0C18`, `0C19` | H115i and H100i variants. Pump, coolant, fan curves and lighting. |
| Hydro RGB PRO XT | `0C20`, `0C21`, `0C22`, `0C29`, `0C30` | H100i, H115i, H150i and two H60i variants. H60i `0C29` exposes two fan outputs in the driver, `0C30` one. |
| Hydro ELITE RGB | `0C35`, `0C36`, `0C37`, `0C40`, `0C41` | H100i, H115i and H150i variants, including the listed white models. |

**Two Hydro IDs are deliberately excluded from control.** The driver declines H100i RGB PRO XT `0C2D` because of reported pump stops. It also declines CORSAIR ONE `0C14` because the CPU and GPU share a cooling system it cannot manage. Approving the device does not override either restriction.

The Hydro driver uses three pump settings and runs fan curves on the cooler's own coolant sensor. Those settings can remain in effect when noCUE exits. Avoid running another controller on the same device. All three Hydro families offer pump lighting. Only the Platinum models expose fan LEDs through this driver.

On controllers with configurable motor ports, identify each connection as **Fan** or **Pump** in **Devices**. An unidentified port keeps a 50% minimum. A fan group describes the layout. It cannot separate motors that share one control signal through a splitter.

## Lighting and screens

| Family | What to expect |
| --- | --- |
| [Lighting controllers](../crates/nodes/src/layout.rs) | Lighting Node PRO `0C0B`, Node CORE `0C1A`, SPEC-OMEGA RGB `1D04`, LS100 `0C1E` and LT100 `0C23`. In **Devices**, set **Connected device** and **Number connected** for the lighting ports. These ports control LEDs only. |
| [Round 480 × 480 LCDs](../crates/lcd/src/model.rs) | ELITE LCD `0C39` and `0C33`, LINK AIO and TITAN LCD `0C4E`, XD5/XD6 `0C43`, XC7 `0C42` and NAUTILUS `0C55` and `0C57`. XC7 adds lighting and a temperature reading but lacks brightness control. NAUTILUS brightness starts at 33% when on. NEXUS and XENEON EDGE are outside this driver. |
| [Corsair RGB memory](../crates/board/src/models.rs) | Selected Vengeance and Dominator DDR4 and DDR5 kits. Requires PawnIO and a matching memory lighting controller. Vengeance RGB RT requires an all-RT DDR4 kit. |

## Sensors

Windows supplies CPU and memory load. [Optional sensor sources](../crates/board/src/sensors.rs) include CPU temperature, CPU package power and memory temperatures through PawnIO, plus GPU readings through NVIDIA, AMD or Intel drivers. Available readings depend on the hardware and installed drivers.

[HXi and RMi USB power supplies](../crates/psu/src/data.rs) provide monitoring only. The PSU keeps control of its fan and protection settings. Some models show estimated input power and efficiency. The AXi serial adapter is outside this driver.

## Peripherals

| Family | What to expect |
| --- | --- |
| [USB and wireless mice and mats](../crates/peripheral/src/mice.rs), [keyboards](../crates/peripheral/src/keyboards.rs) and [receivers](../crates/peripheral/src/receiver.rs) | Selected models expose battery readings, lighting or settings such as DPI. MM700 RGB and MM700 3XL RGB have lighting support. Keyboards connected through a supported receiver are limited to battery monitoring. Check the wired USB ID for additional features. |
| [Older USB peripherals](../crates/legacy/src/model.rs) | Examples include the MM800 RGB POLARIS, ST100 RGB and selected K65, K70, K95 and STRAFE models. Some require a second matching USB input interface. K70 RGB MK.2, STRAFE RGB MK.2 and DARK CORE RGB SE are excluded by this driver. |
| [Headsets and dedicated receivers](../crates/headset/src/model.rs) | Selected VOID, HS and VIRTUOSO models. Battery, microphone status, sidetone and lighting vary by model and connection. Where **Lights by noCUE** is offered, it starts off because turning it on can disable mute and volume controls. |

**Key remapping and macros are unavailable in this preview.** Some devices need software to handle special keys or a dial while controlling RGB. Those devices can keep their own lighting even when noCUE detects them. HARPOON V2 WIRELESS lighting is disabled pending confirmation of its DPI button layout.

## Report a device

Use **Settings → Copy diagnostics** or, where offered, **Devices → your device → Copy a report**. Review the text before posting it in an issue. Include the model, product ID, firmware if known, Windows version, connection type and what worked or failed. For a hub, include the connected devices and port layout. Omit serial numbers, full device paths and personal files.

The [device inventory](../crates/known/devices.csv) records names and protocol research. The [service registration](../crates/service/src/main.rs) and family tables above show which drivers ship in this version.
