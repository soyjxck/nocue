# noCUE 0.7.0 upgrade and feature guide

See the [0.7.0 release notes](releases/0.7.0.md) for downloads and installation. On Windows, use matching versions of the service, desktop app, CLI and Fan Control plugin. They still use pipe protocol 4. Finish any firmware update and resume control before upgrading. Cancel if Setup cannot confirm the cooling handover.

**Upgrading from before 0.6.0 on Windows?** Reselect any SSD temperature used by a curve, display or scene. Older versions used disk numbers that Windows can reassign. After any upgrade, check coolant temperature, pump speed and fan speeds on **Home** before putting the PC under load.

## Appearance and Home

In **Settings → Appearance**, choose a **Theme** and **Colour mode**. The default **Liquid Glass** theme uses the same layout in light and dark modes. The temperature panel on **Home** shows coolant history alongside CPU and GPU readings when available. The profile bar below it marks the active cooling profile with a tick. If a scene sets the profile, its name appears in the bar.

Choose **Classic** to switch back to the previous interface. **System** follows the desktop colour scheme with either theme. Choose **Light** or **Dark** to override it. Windows high contrast temporarily takes priority. Appearance changes apply immediately, even when the service is unavailable.

The app saves both choices per user in `%LOCALAPPDATA%\noCUE\appearance.json` on Windows or `$XDG_CONFIG_HOME/noCUE/appearance.json` (usually `~/.config/noCUE/appearance.json`) on Linux. The demo keeps changes only for the session.

The [Linux preview](LINUX.md) offers simulated controls and read-only hardware monitoring. The hardware controls below are for Windows unless otherwise noted. Most models have only been tested in simulation. Check [compatibility](COMPATIBILITY.md) and [remaining limitations](BLOCKERS.md) before enabling control.

## Set up three radiator fans and three case fans

1. In **Devices → Fan groups**, check the **motor ports**. LED order can differ. Set **Location** to the correct radiator for its three fans and **Case** for the other three. The same steps work for different counts and multiple radiators.
2. Under **Case and radiator profile**, choose **Create profile**. Check the fan counts and name the copy. Each radiator group follows its own coolant. Each case group follows **Hotter of CPU and GPU**. You need readings for both, coolant for each radiator and all assigned fans present.
3. Select the new profile in **Cooling** when you want to use it. Creating the copy leaves the current profile active. The copy replaces individual rules on grouped fans and keeps the pump and ungrouped rules.

Both curves use the same five fan duties. For example, 40 °C coolant requests 65% on the radiator. At the same time, a CPU at 54 °C and a GPU at 70 °C request 65% on the case fans. Each group follows its own sensor. Response smoothing and emergency cooling can change the actual duty.

| Fan duty | Radiator coolant | Hotter of CPU and GPU |
| ---: | ---: | ---: |
| 30% | 30 °C | 45 °C |
| 42% | 35 °C | 57.5 °C |
| 65% | 40 °C | 70 °C |
| 90% | 45 °C | 82.5 °C |
| 100% | 48 °C | 90 °C |

To use different sensors, edit a group manually under **Cooling → Follow a temperature**. Check the curve points when changing sources. An individual fan rule takes priority until you choose **Same as its group**. **Hotter of CPU and GPU** uses the maximum of the CPU and all available GPU core sensors. GPU hot spots, memory and SSDs have separate sensors.

The combined reading requires a CPU temperature and at least one GPU core sensor. If a listed component stops reporting, noCUE withdraws the reading and follows its ordinary sensor-loss rules. See [Windows sensors](../crates/board/README.md) for GPU fallback, SSDs and the optional local temperature feed.

### Measure one fan

Expand **Cooling → Fan calibration → Details** and select **Measure** for a fan running a percentage or temperature rule. Confirm the fan name. The service starts at 100%, then steps down by ten percentage points at a time. Each level needs at least 11 seconds of confirmed feedback. **Stop test** ends it early. A two-minute deadline applies even if the window closes.

The sweep never commands a speed below the current profile or 20%. It leaves the other fans and pump on their own rules. A warning, missing readings, loss of control or a session change can end it early. A stopped fan is asked for full speed. The app retains stable observations for 30 minutes. The lowest measured value is not a certified stall threshold.

### Hold a target speed

Choose **Target RPM** on an individual fan or group. Each fan uses its own speed measurement. The allowed target is 300–6,000 RPM. The controller starts at full power, then adjusts within 20–100% and allows small variations around the target. A low target may be unreachable. If a fan stops, noCUE requests full power and raises the lower bound for the current run. Lost speed feedback requests full power on that channel. Emergency cooling overrides every target.

Pumps retain percentage and curve controls. Coolers that run their own onboard profiles use a coolant curve instead of RPM feedback. The iCUE cooling importer accepts valid fixed-RPM fan profiles.

### Temperature actions

Under **Settings → High temperature actions**, select coolant, CPU, GPU or the hotter of CPU and GPU. Choose Windows shutdown or a local program, then type **ARM** to confirm a one-time action. This optional desktop feature requires a matching installed release service and a non-elevated app. A program must be an unchanged local `.exe` of at most 64 MB. It runs without arguments.

The chosen sensor must stay hot for ten seconds, followed by a cancellable 30-second warning. Keep the warning in focus. Lost readings, disconnection, transfers and updates can disarm the action. The service's automatic emergency cooling stays active independently.

## Device controls

| Device | What to try |
| --- | --- |
| Legacy Hydro | Nine [Asetek WinUSB models](COMPATIBILITY.md#cooling) have separate permission for autonomous coolant curves and stepped pumps. An old monitoring permission does not enable control. Fan table readback and physical response still need verification. |
| iCUE LINK | QX Time Warp speed, direction and colour start off. Supported rings, adapter fans, strips and LC100 triangles have separate zones. |
| HXi and RMi | Under **Power supply monitoring**, enable [rail limits and fixed-duty RPM checks](../crates/psu/README.md) to see voltage margins, current load and zero RPM at a confirmed fixed duty. A confirmed existing manual request can be raised to 100%, raised by a [custom curve](#device-control-and-recovery) or returned to firmware. noCUE cannot enter manual mode, lower duty or change protection settings. |
| Motherboard fans | [Fan speed readings](../crates/board/README.md#motherboard-fan-speeds) are available from compatible HP, Dell and Lenovo WMI providers and selected LibreHardwareMonitor 0.9.4 or Open Hardware Monitor installations. The sensor list shows RPM only. |
| SCUF ENVISION PRO and V2 | Monitor battery and charging over USB or a paired receiver. Firmware handles all controller input. |
| Magnetic keyboards | Wired K70 MAX, K70 PRO TKL, CLIPPER PRO MINI 60 and VANGUARD 96 PRO can adjust secondary actuation and existing reset distances on supported keys. On VANGUARD 96 PRO in Game Mode, verified Rapid Trigger records allow separate press and release sensitivity from 0.1 to 1.0 mm. Secondary action assignment is unavailable. |
| Wireless keyboards | Assign K57 and K100 AIR media and G keys, VANGUARD 96 WIRELESS G1–G5, VANGUARD 99 AIR S1–S6 and AI, or supported MAKR 75, K70 CORE TKL and K65 PLUS dial actions. K100 AIR and MAKR 75 support temporary lock-light colour. |
| FlashTap and indicators | Choose mapped physical keys on supported boards, including arrows, function keys and the keypad where available. Selected wired boards have local Windows-lock colours. |
| M65 RGB ULTRA, ULTRA WIRELESS and DARKSTAR RGB WIRELESS | Assign a click to each of four tilt directions, choose a threshold from 10° to 80° and enable each direction separately. Check orientation before relying on an assignment. M65 also has a local sniper indicator colour. |
| SABRE V2 PRO, MG and CF | Reassign right, middle, back and forward buttons over USB or a supported receiver. Left click stays unchanged. The original PRO also supports debounce adjustment. |
| Legacy mice and keyboards | Added SABRE 1B14 and 1B19, KATAR 1B22, red K70 RAPIDFIRE 1B3A and polling-only K66 1B41. DARK CORE SE has optional software DPI and extra keys. Model, firmware, layout and connection checks still apply. |
| Single-colour lighting | Set brightness on supported K63, red K68, K70 LUX, red K70 RAPIDFIRE, STRAFE and KATAR models. These LEDs keep their physical colour. |
| Headsets | VIRTUOSO XT adds sidetone with mute checks. Twelve more USB IDs, including H1500, H2100, HS40 USB and HS65 SURROUND, can report USB version and passive button activity if Windows exposes the required HID input. This cannot confirm mute status. |
| ELITE LCD | [Prepare a 480 × 480 startup GIF](../integrations/displays/index.html#elite) from a PNG, JPEG or GIF. Preview it before saving. iCUE still writes the file to the cooler. |
| NEXUS and EDGE | The [display editor](../integrations/displays/README.md) imports supported OpenLinkHub NEXUS layouts, creates six custom page codes and designs EDGE dashboard widgets. Imported macros are excluded. Keyboard artwork export produces a PNG. |

## Desktop tools

- [Keyboard editor](../integrations/keyboard/README.md) records timed input on a visible, focused pad. Playback supports counted repeats, hold, toggle and relative movement. The native typing-key map is temporary and shared across keyboards for the selected foreground application.
- [Migration](../integrations/migration/README.md) supports batch import, explicit mappings and portable JSON round trips. Compare iCUE cooling XML with `--curves`, then use `--cooling` to link an inactive scene to an existing matching profile. Restore checks matched rules again before changing any settings. Review the sensor and pump adjustments before selecting the scene.
- [Headset EQ](../integrations/audio/README.md) saves A/B listening profiles and exports filters to CamillaDSP or Equalizer APO. Use `nocue-eq PRESET.txt INPUT.wav OUTPUT.wav` for stereo WAV files or `nocue-eq --stream PRESET.txt f32le 48000` for a playback host with binary PCM pipes.
- [CLI, MCP and HTTP controls](../crates/ctl/README.md) cover profiles, LCD settings, units and individual lighting zones. MCP starts read-only. [Remote dashboard access](../integrations/home-assistant/README.md) uses an authenticated tunnel to the loopback server.
- [OpenRGB](INTEGRATIONS.md#openrgb) accepts up to four local clients. Each zone has one writer at a time. Protocol v5 adds Static mode with brightness, Saved mode and device list updates.
- [Game lighting](../integrations/game-sdk/README.md) supports selected iCUE lighting calls for rebuildable games or authorised extensions. The [PC RGB bridge](../integrations/smart-lights/README.md) uses a separate local OpenRGB server for third-party controllers.
- **Devices → Pairing guide** gives receiver instructions for 36 cabled USB IDs, including 18 eligible for Multipoint. [CLI and MCP](CONTROL.md#wireless-pairing) report new and confirmed slots when a receiver supplies the necessary evidence.
- [Firmware checks](../integrations/firmware/README.md) show readiness and recovery steps for 25 wired USB IDs. Use **Copy firmware report** to save redacted results for offline comparison. The optional final version from the browser is compared after the service verifies the returning device and resumes control.

## Device control and recovery

| Goal | How to try it and what to expect |
| --- | --- |
| Pair over Bluetooth | Under **Devices → Pairing guide**, choose Bluetooth and a supported model. The app can scan for 29 model IDs. Check the nearby device and any code shown by Windows before confirming. |
| Check a new SLIPSTREAM link | For keyboard IDs `2B02`, `2B0F` and `2B21`, select **Start watch** in the [Pairing guide](CONTROL.md#wireless-pairing). Use the keyboard shortcut when prompted. noCUE checks for a new receiver entry and waits for the same keyboard to come online. |
| Repair an existing mouse link | The [experimental IRONCLAW tool](../integrations/slipstream/README.md) checks an original `1B4C` mouse and `1B66` receiver over USB. Repair replaces both radio credentials after confirmation. A failed write can require Corsair’s wizard. |
| Inspect a firmware package | The [offline audit](../integrations/firmware/README.md#audit-the-firmware-image-inside-a-cabinet) supports historical releases for wired KATAR PRO XT, SABRE RGB PRO and SABRE PRO CS. It can check both the cabinet and its inner image. |
| Try a power supply curve | In **Devices**, choose a direct USB HXi, RMi or AXi and set a curve such as `30:40,45:65,60:100`. The target reading shows the calculated percentage. For a preview without hardware, use the HX1000i in the full demo. |
| Raise the PSU fan | [Eligible HXi and RMi units](../crates/psu/README.md) offer **Start curve boost** only for a verified, existing manual request with a running fan and valid temperature readings. Stopping the boost leaves the higher duty in place. Select automatic control to hand it back. A disconnect or crash can leave the last duty in effect. |
| Edit onboard profiles | Under **Settings → Audio and onboard profiles**, choose **Edit profiles**. Try a sample in the [profile editor](../integrations/keyboard/README.md#onboard-lighting). The editor covers 13 keyboard IDs and seven mouse IDs. Red-only keyboards have a brightness control per key. The mice support X/Y sensitivity, stage colours, default DPI, lift distance and angle snapping. Saving requires the Python utility, exclusive access, a verified backup, confirmation and readback. |
| Equalize Windows playback | Under **Settings → Audio and onboard profiles**, choose **Edit EQ** to make a preset or **Open noCUE Audio** to use one. [noCUE Audio](../integrations/audio/README.md#single-output-eq-on-windows) supports persistent EQ on a single output through Equalizer APO and temporary stereo driver EQ with restoration on Enter. A spare output also lets you route a filtered copy of the shared Windows mix. |
| Check one firmware upgrade | For the wired [SABRE PRO CS](../integrations/firmware/README.md#sabre-pro-cs-updater) `1B7A`, Windows can prepare a verified package for `1.9.23` → `1.15.25` and check the original mouse on return. Installing that package requires Linux with system fwupd. **Devices → Check with Corsair** opens a separate browser update route on Windows. |
| Inspect a Windows system fan | The optional [AIMB-788 inspector](../integrations/board-pwm/README.md) uses Advantech’s SUSI4 SDK. It can list fan sensor and control labels and compare RPM with four independent readings. This can flag ambiguous assignments. It cannot change PWM. |
| Raise a case fan minimum | The [standalone Linux helper](../crates/board/README.md#motherboard-pwm-on-linux) supports SCH3112, SCH3114 and SCH3116. Test with the simulator first. The helper requires a verified firmware curve and supplemental case fan. Keep essential cooling independent. |

## Still unavailable

- Windows motherboard fan headers still require [Fan Control](../integrations/fan-control/README.md). PSU automatic-to-manual switching, duty reductions, onboard curve uploads and protection changes are unavailable.
- The service streams ELITE LCD images while running. It cannot save them to onboard memory. EDGE adjustments affect the dashboard rendering only. NEXUS hardware brightness remains unavailable.
- Windows firmware installation still uses Corsair’s updater. New SLIPSTREAM associations still require a model-specific shortcut or a vendor tool. Onboard macros and universal profile editing remain unavailable.
- Some older devices still lack a direct driver, including Vengeance K60 and K90. Keyboard support varies by connection and firmware.
- Full iCUE profile migration, unmodified third-party games and SoundID remain unavailable. Single-output EQ requires an enabled Equalizer APO installation or a compatible driver. Exclusive playback may bypass system effects.

## How to read the coverage numbers

The [USB index](USB.md) counts distinct Corsair product IDs advertised by the service. It includes monitoring-only roles and two explicit cooling refusals. The [simulation catalogue](../tools/liar/tests/liar/models.rs) counts test cases by driver family. It includes SCUF products and cases that check whether a driver refuses a device. Some USB paths have separate driver tests. These totals cannot be divided to calculate a coverage percentage.

The [extended fault test](RELEASING.md) exercises discovery, connection failures, running devices and malformed replies. To repeat the January development run, use 12 rounds with `NOCUE_LIAR_SEED=20270120`. Check [compatibility](COMPATIBILITY.md) for the controls available on a particular model.
