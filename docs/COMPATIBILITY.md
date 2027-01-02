# Hardware compatibility

[Back to the README](../README.md) · [Cooling](#cooling) · [Cases](#cases) · [Power supplies](#power-supplies) · [Lighting and screens](#lighting-and-screens) · [Sensors](#sensors) · [Peripherals](#peripherals) · [Report a device](#report-a-device)

**Windows x64 · [0.7.0 preview](DEVELOPMENT.md).** Changes since 0.3.0 have only been tested in simulation. On an H150i ELITE LCD XT with a Commander Core `0C32`, the service reported coolant temperature, pump speed and six fan speeds before and after the 0.2.1 upgrade. That check covers one PC. The 0.2.2 and 0.3.0 additions have only been tested with simulated devices.

Search the [USB product index](USB.md) for an exact ID or check the [OpenLinkHub comparison](OPENLINKHUB.md) for gaps and limitations.

For device versions, browser-based updates and the limits on cooling hardware, see [Device firmware without iCUE](FIRMWARE.md) and [known limitations](BLOCKERS.md). noCUE's own updater only installs the Windows app and service.

The 0.4.0 service registers 271 of 302 named Corsair product IDs (254 in 0.3.0), including all 188 in OpenLinkHub’s registry. The count includes devices that only report readings and two deliberately refused coolers. Four SCUF IDs are counted separately.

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

**0.2.2 · [Older CoolIT Hydro models](../crates/hydro/src/coolit.rs)** — H80i, H100i, H100i GT, H110i GT and H110i on `0C04` can report coolant and firmware. A matching model code and exactly one temperature sensor are required. They appear under **Devices** as monitors. The driver leaves the fans, pump and lights alone. Other hardware with this ID, including Commander Mini, is excluded. The Asetek models with similar names use a different USB protocol.

**[Asetek Hydro models](../crates/hydro/src/asetek/control.rs)** require an existing WinUSB connection and fresh permission to control cooling. The 690LC driver programs one six-point coolant curve and a stepped pump. PRO uses seven points per fan and three pump modes. The cooler follows its own curves after handoff. There is no fan curve readback. Alarms and lighting stay unchanged.

| Family | Models and USB product IDs | Fan speeds available |
| --- | --- | --- |
| Asetek 690LC | H80i GT `0C02`, H100i GTX `0C03`, H110i GTX `0C07`, H80i v2 `0C08`, H100i v2 `0C09`, H115i `0C0A` | One |
| Asetek PRO | H150i PRO `0C12`, H115i PRO `0C13`, H100i PRO `0C15` | Three on H150i PRO, two on the others |

On controllers with configurable motor ports, identify each connection as **Fan** or **Pump** in **Devices**. An unidentified port keeps a 50% minimum. A fan group describes the layout. It cannot separate motors that share one control signal through a splitter.

## Cases

Open **Devices**, choose the controller that the case is wired to, then open **Case lighting**. This section and the individual case zones below are new in 0.2.2 and have been tested with simulated controllers. The 0.2.1 preview has generic port settings and whole-case presets for the 5000T and 9000D.

| Case | Controller | Setup |
| --- | --- | --- |
| [Obsidian 1000D](../crates/nodes/src/layout.rs) | Built-in Commander PRO `1D00` | Choose **RGB port 1** for the factory wiring, or port 2 if moved. The logo and front panel get separate zones. Count only extra accessories after the panel in the port settings. Leave **Not connected** selected if the panel is unplugged. |
| SPEC-OMEGA RGB | Built-in lighting controller `1D04` | With stock wiring, set port 1 to one **SPEC-OMEGA front strip** and port 2 to two **HD RGB fans**. The controller handles lighting only. |
| [5000T RGB](../crates/cooler/src/ports.rs) | Commander Core XT `0C2A` | A connected 160-LED external header is recognised automatically. For manual setup, choose **5000T RGB case** under **External RGB port**. Optionally enable **Control each strip separately**. Flash the strips to identify sides 1 and 2. |
| [5000T or 9000D AIRFLOW](../crates/link/src/lighting.rs) | LINK System Hub `0C3F` with LINK adapter | Choose the case on the correct adapter. The 5000T offers six strips and the 9000D offers separate logo and I/O zones. A model hint alone leaves the adapter settings untouched. Identify every attached adapter before using hub lighting. |

Open **Lighting** to choose effects for the resulting zones. The LINK 5000T preset uses a 204-LED layout from OpenLinkHub. References disagree on the count, so check your controller and wiring before selecting it. The XT and LINK presets are specific to their respective controllers.

Other cases can use supported controllers for attached fans or strips. For motor speeds, use **Devices → Fan groups** and **Cooling**. A motherboard fan header or a standalone case button does not appear as a USB controller.

## Power supplies

Version 0.4.0 adds optional [rail voltage and current limits](../crates/psu/README.md) and a fixed-duty RPM check on supported USB HXi and RMi supplies. These checks leave the limits and fan mode unchanged.

The PSU normally controls its own fan. Supported USB HXi and RMi models expose [fan recovery](../crates/psu/README.md) only after confirming an existing manual request. Protection settings remain read-only. A reported fan speed of 0 RPM is shown as a reading and does not trigger a case-fan alarm. A USB data connection or a supported LINK connection is required.

In 0.4.0, USB HXi, RMi and AXi can preview a custom curve using the hottest PSU temperature. [Curve boost](../crates/psu/README.md) can only raise a verified manual request on an eligible HXi or RMi. AXi is preview-only. The last manual duty can persist after a disconnect or crash.

| Connection | Supported models and USB product IDs |
| --- | --- |
| [USB HXi](../crates/psu/src/data.rs) | HX550i `1C03`, HX650i `1C04`, HX750i `1C05`, HX850i `1C06`, HX1000i `1C07` or `1C1E`, HX1200i `1C08`, `1C23` or `1C27`, HX1500i `1C1F` |
| USB RMi | RM550i `1C09`, RM650i `1C0A`, RM750i `1C0B`, RM850i `1C0C`, RM1000i `1C0D` |
| [iCUE LINK System Hub](../crates/link/src/supply.rs) | HX1000i, HX1200i and HX1500i on hub `0C3F`. Select the hub in **Devices**. |
| **0.2.2** · [AXi serial bridge](../crates/psu/src/axi.rs) | Corsair LINK USB dongle `1C00` with AX760i, AX860i, AX1200i or AX1500i. AX1500i also has a serial connection on `1C02`. |
| **0.2.2** · AXi over WinUSB | AX1600i `1C11` |

Use **Sensors** to see available USB output power, rail readings, input voltage and current, temperatures and fan speed. Wall power and efficiency are estimates on models with a known efficiency curve. LINK supplies can report temperature through the hub.

**0.2.2** · Home shows USB output wattage where available. Choose an HXi or RMi supply in **Devices** for rated power, load, the +12 V, +5 V and +3.3 V rails and other live readings. The LINK driver also reads fan RPM and can estimate output from three pairs of voltage and current readings. Home marks this estimate with ≈. Missing or ambiguous data, urgent cooling conditions or a short polling window can leave the estimate unavailable. These additions have only been tested with simulated supplies.

AXi monitoring requires a compatible serial or WinUSB driver already installed in Windows. noCUE does not install or replace either driver. AXi readings include input voltage, VRM and case temperatures and fan RPM. On AX1500i, the rail sum is shown separately and excluded from total output and load. Other serial models can report total output power. AX1600i adds input current and power. Its optional **Reported output power** can differ from the sum of the rails, so noCUE keeps it separate and does not use it to calculate efficiency.

## Lighting and screens

| Family | What to expect |
| --- | --- |
| [Lighting controllers](../crates/nodes/src/layout.rs) | Lighting Node PRO `0C0B`, Node CORE `0C1A`, SPEC-OMEGA RGB `1D04`, LS100 `0C1E` and LT100 `0C23`. In **Devices**, set **Connected device** and **Number connected** for the lighting ports. These ports control LEDs only. |
| [Round 480 × 480 LCDs](../crates/lcd/src/model.rs) | ELITE LCD `0C39` and `0C33`, LINK AIO and TITAN LCD `0C4E`, XD5/XD6 `0C43`, XC7 `0C42` and NAUTILUS `0C55` and `0C57`. XC7 adds lighting and a temperature reading but lacks brightness control. NAUTILUS brightness starts at 33% when on. |
| **0.2.2** · [iCUE NEXUS](../crates/lcd/src/nexus/mod.rs) `1B8E` | Turn on **Devices → iCUE NEXUS → Show dashboard** for a 640 × 48 page updated once a second. The strip starts off and works independently of round screens. See [NEXUS pages and touch](#nexus-pages-and-touch). |
| **0.2.2** · [XENEON EDGE](../crates/lcd/src/edge.rs) `1D0D` | Choose **Dashboard layout** in **Devices** and enable **Follow XENEON EDGE** in the [local browser dashboard](INTEGRATIONS.md#dashboard-and-xeneon-edge). Options for the 2560 × 720 display are Off (default), System, Cooling, Performance and Custom. noCUE leaves brightness, contrast and other panel settings untouched. |
| [Corsair RGB memory](../crates/board/src/models.rs) | Selected Vengeance and Dominator DDR4 and DDR5 kits. Requires PawnIO and a matching memory lighting controller. Vengeance RGB RT requires an all-RT DDR4 kit. |

### NEXUS pages and touch

**0.2.2** · Choose **Starting page** to open System, Cooling, Performance, Media controls or Custom. Each of the six Custom tiles can show a sensor, the lowest connected battery, a clock, the date or a preset button label. Unavailable readings show dashes. A blank tile ignores taps.

Turn on **Allow taps, swipes and media controls** separately to swipe between pages and use the media buttons. Keep noCUE running and use [Key assignments](#key-assignments) to choose actions for the six shared status positions and the six media buttons. Touch requires a compatible input interface. Use the [display editor](../integrations/displays/README.md) to prepare six custom pages and import compatible OpenLinkHub layouts. Software dimming leaves hardware brightness unchanged.

## Sensors

Version 0.4.0 can show [motherboard fan RPM](../crates/board/README.md#motherboard-fan-speeds) through selected WMI providers. The optional [Windows AIMB-788 inspector](../integrations/board-pwm/README.md) also reports firmware settings and temperature through SUSI4. Changing motherboard fan speeds on Windows requires a separate controller such as [Fan Control](../integrations/fan-control/README.md).

Windows supplies CPU and memory load. The [sensor guide](../crates/board/README.md) covers GPU fallback, SSDs and optional external temperatures. Choose **Hotter of CPU and GPU** for a combined fan curve. [Optional sensor sources](../crates/board/src/sensors.rs) include CPU temperature, CPU package power and memory temperatures through PawnIO, plus GPU readings through NVIDIA, AMD or Intel drivers. Available readings depend on the hardware and installed drivers.

**0.2.2** · The [dashboard, HTTP API, Prometheus and OpenRGB integrations](INTEGRATIONS.md) are optional and listen only on this PC’s loopback interface. Scenes can respond to the foreground app, running programs, session lock and display state.

## Peripherals

| Family | What to expect |
| --- | --- |
| [USB and wireless mice and mats](../crates/peripheral/src/mice.rs), [keyboards](../crates/peripheral/src/keyboards.rs) and [receivers](../crates/peripheral/src/receiver.rs) | Selected models expose battery readings, lighting or settings such as DPI. MM700 RGB and MM700 3XL RGB have lighting support. Wireless keyboard features depend on the receiver. Check the wired USB ID for additional features. |
| [Older USB peripherals](../crates/legacy/src/model.rs) | Examples include the MM800 RGB POLARIS, ST100 RGB and selected K65, K70, K95 and STRAFE models. Some require a second matching USB input interface. |
| [Headsets and dedicated receivers](../crates/headset/src/model.rs) | Selected VOID, HS and VIRTUOSO models. Battery, microphone status, sidetone and lighting vary by model and connection. Where **Lights by noCUE** is offered, it starts off because turning it on can disable mute and volume controls. |

### Additions in 0.4.0

The [new controls by model](DEVELOPMENT.md#device-controls) include secondary actuation on four wired keyboards, Rapid Trigger on the wired VANGUARD 96 PRO, extra button assignments on selected wireless keyboards, SABRE V2 mouse remaps and five more legacy device IDs. The versioned lists below describe earlier releases.

- M65 RGB ULTRA, its wireless variant and DARKSTAR RGB WIRELESS add four configurable tilt gestures. Test the front and back directions before assigning important actions.
- Twelve more headset or receiver IDs, including HS40 USB `0A06`, HS65 SURROUND `0A87` and the older [Gaming H2100 `1B1B` and H1500 `1B1D`](https://www.driverscloud.com/en/drivers/manufacturercat/557-23-1/corsair), can expose USB version and button activity through a matching input-only HID collection. The [HS35 v3 receiver report](https://github.com/Sapd/HeadsetControl/issues/594) documents one example. For the other eleven, the product ID alone identifies a candidate. Windows must provide a Consumer Control collection with no output or feature reports. An audio interface on its own is insufficient. None of these entries grants audio or firmware control.
- **Devices → Pairing guide** offers Bluetooth pairing through Windows. [Start watch](CONTROL.md#wireless-pairing) checks new links after a physical shortcut on K70 CORE TKL WIRELESS `2B02`, VANGUARD 96 WIRELESS `2B0F` and VANGUARD AIR 99 `2B21`. A separate [experimental Windows tool](../integrations/slipstream/README.md) can repair an existing link between a wired IRONCLAW RGB WIRELESS `1B4C` and its original receiver `1B66`. It refuses replacements and Multipoint. An interrupted write may require vendor recovery.
- The [onboard editor](../integrations/keyboard/README.md#onboard-lighting) supports names and static colours on K65 `1B17`, `1B37`, `1B39`, K70 `1B13`, `1B33`, `1B38`, original K95 `1B11` (three slots), K68 `1B4F` and original STRAFE `1B20` RGB keyboards. K63 `1B40`, K68 `1B3F` and STRAFE `1B15` and `1B44` have per-key red brightness. M65 `1B12`, M65 PRO RGB `1B2E`, original SCIMITAR RGB `1B1E` and SABRE RGB `1B14`, `1B19`, `1B2F` and `1B32` support per-stage colours, X/Y DPI and, with a fresh backup, a default enabled stage, lift distance and angle snapping. Check the firmware and layout restrictions before saving.
- [noCUE Audio](../integrations/audio/README.md#single-output-eq-on-windows) supports one playback device through an existing Equalizer APO installation or a compatible stereo driver EQ. Driver adjustments last until you stop and restore them. A forced exit or disconnection can leave them in place.
- The Windows [firmware helper](FIRMWARE.md) can audit historical packages for KATAR PRO XT, SABRE RGB PRO and SABRE PRO CS. It can prepare and verify one wired SABRE PRO CS `1B7A` upgrade. Only the separate Linux helper can request installation of that package through fwupd.

### Additions in 0.3.0

The [current USB index](USB.md) is generated from service registration. These new paths require a matching interface and device response. A receiver entry can provide readings without granting control of the paired product.

| Area | Support in 0.3.0 |
| --- | --- |
| Legacy lighting | M65 RGB `1B12`, SABRE RGB `1B2F`, SABRE RGB OPTICAL `1B32`, HARPOON RGB `1B3C`, first-generation red STRAFE `1B15` and wired K63 `1B40`. Single-colour keyboards remain single-colour. |
| Wireless receivers | Supported SLIPSTREAM receivers show connected and paired slots, including unsupported products when identifiable. noCUE checks again on wake and periodically while connected. New pairings still require iCUE. |
| PSU status | [USB HXi and RMi](../crates/psu/README.md) can show manual or automatic fan mode and single- or multi-rail +12 V protection. Requested duty is shown only for a stable manual setting. RPM is measured separately. AXi and LINK do not expose these new readings. |
| Firmware | The [browser updater](FIRMWARE.md#eligible-wired-models) adds wired VANGUARD 96 and 96 PRO. Recovery explains missing devices, changed identities and USB interface mismatches. |
| Wireless readings | DARK CORE RGB `1B35` and receiver `1B64`, K63 WIRELESS `1B45`, `1B8C` and receivers `1B50`, `1B8F` can report battery and charging. Pairing and radio key changes are unavailable. |
| Mouse settings | Vertical DPI on selected dual-axis models, plus brightness and one-shot surface calibration on wired SCIMITAR RGB ELITE WIRELESS `1BDB` in software mode. Calibration times out after 120 seconds. Cancellation is a request and has no physical confirmation. Reconnection, restore and scene changes cannot restart it. |
| Keyboards | K100 AIR wireless sleep can be disabled. The [keyboard editor](../integrations/keyboard/README.md) prepares supported remaps for PowerToys. Normal typing keys are handled outside the noCUE service. |
| Screens | [NEXUS tiles and EDGE dashboard](../integrations/displays/README.md) add custom widths, ASCII labels up to 32 characters and graph options on NEXUS, and column count, charts, brightness and contrast on EDGE. These are software rendering settings. |
| Cooling | Passive RPM observations appear under **Cooling → Fan calibration**. A [Fan Control plugin](../integrations/fan-control/README.md) exposes temperatures and configurable requests for supplemental motherboard fans. [Supported power supplies](../crates/psu/README.md) can supply temperature readings while managing their own fans. |
| Audio | The [EQ and downmix editor](../integrations/audio/README.md) offers five A/B comparisons with local audio and exports files for Equalizer APO. This is independent of SoundID. Headset firmware stays unchanged. |

### Additions in 0.2.2

- **Older keyboards.** K70 RGB MK.2 `1B49`, Low Profile `1B55`, SE `1B6B` and STRAFE RGB MK.2 `1B48` have lighting and special key handling with a matched input interface and supported ANSI or ISO layout. K68 Red `1B3F`, K68 Shadow `1BA5` and K95 Platinum SE `1B82` gain key lighting only. Windows delivery of the input reports still needs hardware tests.
- **Wireless keyboards.** Selected K57, K65 PLUS, K70 CORE TKL, K70 PRO MINI, K100 AIR, MAKR 75 and VANGUARD 96 and 99 AIR models on supported receivers can change brightness and adjust an already enabled sleep timer when the device confirms the setting. The original K57 receiver `1B62` reports battery and charging only. Wireless key assignments and live RGB effects remain unavailable on these keyboards.
- **[Key actuation](../crates/bragi/src/file/actuation.rs).** K70 MAX `1BC0`, K70 PRO TKL `2B14`, VANGUARD 96 PRO `2B0E` and CLIPPER PRO MINI 60 `2B31` can expose per-key thresholds in 0.1 mm steps over USB. **Key actuation** requires active software mode and a complete, consistent read of the current settings. Only mapped keys with known limits appear.
- **Mice.** [DARK CORE RGB SE](../crates/legacy/src/dark_core.rs) `1B4B` and receiver `1B51` report battery in 25% steps only. HARPOON V2 WIRELESS `2B2E` advertises its meter and settings. Lighting stays disabled pending confirmation of the DPI button layout.
- **[SABRE V2 PRO, MG and CF](../crates/peripheral/src/sabre.rs).** The cable and receiver IDs are `2B28` / `2B2A`, `2B29` / `2B34` and `2B25` / `2B35` respectively. Readings include battery, charging and receiver connection state. Available settings include five DPI stages with matching X and Y values, active stage, lift-off height, motion sync, angle snapping, ripple control and sleep. Polling rates from 1,000 to 8,000 Hz require the cable. noCUE checks the current value before changing an individual setting and verifies the result. It leaves profiles and button mappings alone.
- **Headsets.** VOID, VOID PRO and VOID ELITE Surround `0A30`, `0A31`, `0A18`, `0A1E`, `0A1F`, `0A53` and `0A57` can report microphone boom position and firmware. Selected wireless VOID and HS70 models gain low battery indicators. HS80 RGB USB `0A88` can report the device version from its USB descriptor. It and selected VIRTUOSO and SE models can report microphone button activity. Neither a button press nor boom position confirms Windows mute status.
- **Headset controls.** HS55 WIRELESS receiver `0A8F` and HS80 MAX and V2 receivers `0A97`, `2A0F`, `2A0C` and `2A1A` can offer a wheel-press assignment when Windows exposes the matching input interface and the headset sends events. VIRTUOSO XT, HS80 WIRELESS and HS80 MAX can light the microphone when unmuted during live lighting. A reported mute keeps it red. Headset EQ is unavailable.
- **[SCUF ENVISION PRO](../crates/peripheral/src/scuf.rs).** Under vendor `2E95`, the original model uses cable `434D` or receiver `434E`. V2 uses cable `3A05` or receiver `3A08`. Both report battery and charging. The receiver must identify a matching controller on each read. Settings and button assignments are unavailable pending confirmation of the controller mode and handback sequence.

### Key assignments

**0.2.2** In **Devices**, choose a device with a **Key assignments** section. Select an extra key, mouse button or dial. Choose a media or lighting action, **Do nothing**, or the pencil to enter a shortcut or macro. **Original action** removes the override. Keep noCUE running in the tray. The app stores the assignments for your Windows account and never writes macros to device memory.

[![Demo keyboard with the Mute button selected in Key assignments](images/key-assignments.png)](images/key-assignments.png)

Use `+` for simultaneous keys and commas for separate steps. For example, `Ctrl+Shift+S` holds a shortcut until release and `Ctrl+C, 200ms, Ctrl+V` plays once. Letters refer to physical US keyboard positions. You can also use digits, F1–F24, arrows, Ctrl, Shift, Alt, Win, Esc, Enter, Tab, Space, Backspace, Insert, Delete, Home, End, PageUp and PageDown. A combination can contain eight distinct keys. A sequence can have 256 steps, up to one minute per pause and five minutes of pauses in total.

Only extra buttons exposed by the driver can trigger actions. Ordinary typing is never recorded. Windows can block media keys on a locked desktop or over an administrator window. If a required input interface or the per-user worker is unavailable, devices that depend on it can stay in hardware lighting mode. The demo keeps assignments in memory and never presses keys.

## Report a device

Use **Settings → Copy diagnostics** or, where offered, **Devices → your device → Copy a report**. Review the text before posting it in an issue. Include the model, product ID, firmware if known, Windows version, connection type and what worked or failed. For a hub, include the connected devices and port layout. Omit serial numbers, full device paths and personal files.

The [device inventory](../crates/known/devices.csv) records names and protocol research. The [service registration](../crates/service/src/main.rs) and family tables above show which drivers ship in this version.
