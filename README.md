<div align="center">

<img src="docs/images/nocue.svg" alt="noCUE icon" width="112">

# noCUE

**A free, open-source alternative to Corsair iCUE for Windows.**

Control your pump, fan curves, RGB lighting and LCD from one native Rust app.

<a href="https://github.com/soyjxck/nocue/releases/download/v0.2.0/noCUE-0.2.0-x64.exe"><img src="docs/images/download.svg" height="44" alt="Download noCUE 0.2.0 preview for Windows x64"></a>
&nbsp;
<a href="https://ko-fi.com/soyjack"><img src="docs/images/kofi.svg" height="44" alt="Support noCUE on Ko-fi"></a>

[![Latest preview](https://img.shields.io/github/v/release/soyjxck/nocue?include_prereleases&label=preview&color=E18B32)](https://github.com/soyjxck/nocue/releases)
[![Downloads](https://img.shields.io/github/downloads/soyjxck/nocue/total?label=downloads)](https://github.com/soyjxck/nocue/releases)
[![GitHub stars](https://img.shields.io/github/stars/soyjxck/nocue?style=flat&label=stars)](https://github.com/soyjxck/nocue/stargazers)
[![Source licence GPL-3.0-or-later](https://img.shields.io/badge/licence-GPL--3.0--or--later-3478C7)](LICENSE)
[![Last commit](https://img.shields.io/github/last-commit/soyjxck/nocue?label=last%20commit)](https://github.com/soyjxck/nocue/commits/main)
[![Open issues](https://img.shields.io/github/issues/soyjxck/nocue?label=issues)](https://github.com/soyjxck/nocue/issues)

[![Windows 10 and 11 x64](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D6)](#get-started)
[![Rust 1.95 or newer](https://img.shields.io/badge/Rust-1.95%2B-B7410E?logo=rust&logoColor=white)](#build-from-source)
[![Native UI using Slint](https://img.shields.io/badge/native%20UI-Slint-6E57CF)](docs/ARCHITECTURE.md)
[![Optional PawnIO driver](https://img.shields.io/badge/PawnIO-optional-178272)](crates/board/README.md)

[![Cooling with four built-in profiles](https://img.shields.io/badge/cooling-4%20profiles-2383C4)](#set-up-your-fans)
[![RGB lighting with 29 effects](https://img.shields.io/badge/RGB-29%20effects-C33E8D)](#lighting-and-lcd)
[![480 by 480 LCD](https://img.shields.io/badge/LCD-480%20%C3%97%20480-7856C4)](docs/COMPATIBILITY.md#lighting-and-screens)
[![Five minutes of sensor history](https://img.shields.io/badge/sensor%20history-5%20min-16836C)](#lighting-and-lcd)
[![Manual and timed scenes](https://img.shields.io/badge/scenes-manual%20%2B%20timed-446CB3)](#scenes-and-preview-limits)

### [Get started](#get-started) · [Supported hardware](docs/COMPATIBILITY.md) · [Cooling and recovery](#cooling-and-recovery)

[Release notes](https://github.com/soyjxck/nocue/releases/tag/v0.2.0) · [SHA-256](https://github.com/soyjxck/nocue/releases/download/v0.2.0/SHA256SUMS.txt) · [Report an issue](https://github.com/soyjxck/nocue/issues/new) · [Build from source](#build-from-source) · [Technical notes](docs/ARCHITECTURE.md)

</div>

## About

Give your radiator fans a curve based on coolant temperature, let your case fans follow your GPU and put both readings on the pump screen. A Windows service keeps the settings active when you close the app or sign out. No account or internet connection is needed for everyday use.

> [!IMPORTANT]
> **This is a hardware-control preview.** The real PC used to check 0.2.0 has an H150i ELITE LCD XT, a Commander Core `0C32` and six fans. We verified coolant, pump RPM and all six fan readings on that setup. Most other models have only been tested in simulation. [Check your exact controller](docs/COMPATIBILITY.md) before enabling control.

[![Home showing the pump, three radiator fans, three case fans, RGB memory, temperatures and five minutes of coolant history](docs/images/home.png)](docs/images/home.png)

*The screenshots use the built-in demo. Click any image for the full-size view.*

| [Cooling](#set-up-your-fans) | [Lighting](#lighting-and-lcd) | [Pump screen](#lighting-and-lcd) |
| :---: | :---: | :---: |
| [![Custom fan curve at 40 degrees](docs/images/cooling.png)](docs/images/cooling.png) | [![LED effect previews and colour controls](docs/images/lighting.png)](docs/images/lighting.png) | [![Coolant gauge and LCD face choices](docs/images/screen.png)](docs/images/screen.png) |

## Get started

1. **Check your hardware.** You need 64-bit Windows 10 build 19041 or newer, or Windows 11, on x64. For USB devices, look for `VID_1B1C` and the four digits after `PID_` in Device Manager → Properties → Details → Hardware Ids. Compare them with the [compatibility tables](docs/COMPATIBILITY.md).
2. **Quit iCUE from its tray menu** and close other tools controlling the same channels. You can keep iCUE installed. While iCUE is running, noCUE suspends normal control.
3. **Run the [x64 installer](https://github.com/soyjxck/nocue/releases/download/v0.2.0/noCUE-0.2.0-x64.exe).** It installs the desktop app and an automatic Windows service. The preview is unsigned, so Windows may show “Unknown publisher”. The service installation needs administrator approval.
4. **Choose the optional components.** Setup can disable iCUE at sign-in. It also offers [PawnIO](https://pawnio.eu/), a separate driver for supported CPU temperature, package power, memory sensors and memory lighting. Installing it requires an internet connection. You can skip it for USB cooling, supported LCDs and USB lighting.
5. **Open Home and Devices.** Check the coolant reading and the RPM of each connected motor. Commander Core `0C32` is enabled by default. Other supported cooler models ask for permission. Choose **Not now** if you're unsure. You can change this under **Devices → your controller → Who controls it**.
6. **Keep warnings visible.** In **Settings**, enable **Start with Windows** and **Warnings**, then select **Show a test**. The service can run without the tray app, but the tray app delivers notifications.

<details>
<summary>Check the installer download in PowerShell</summary>

Download [SHA256SUMS.txt](https://github.com/soyjxck/nocue/releases/download/v0.2.0/SHA256SUMS.txt) alongside the installer. In that folder, run the following before installing.

```powershell
$file = 'noCUE-0.2.0-x64.exe'
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
if ((Get-Content -LiteralPath .\SHA256SUMS.txt) -notcontains "$hash  $file") {
    throw 'The installer does not match this release.'
}
'Installer matches the release checksum.'
```

</details>

## Hardware at a glance

| Family | What you can use |
| --- | --- |
| Commander Core, Core XT, Duo, PRO and iCUE LINK | Fan channels, lighting and sensors. Pump control and coolant readings depend on the connected hardware. |
| Selected Hydro Platinum and PRO XT coolers | Pump presets and fan curves stored on the cooler. Check the product ID for exclusions. |
| Lighting Node, LS100 and LT100 | Lighting effects. A lighting port alone cannot regulate motor speed. |
| Compatible 480 × 480 round LCDs | Sensor displays, clocks, pictures and animation. |
| Selected Vengeance and Dominator DDR4/DDR5 | Memory lighting and supported sensor readings through PawnIO. |
| Selected PSUs, headsets, mice, keyboards, mats and receivers | Monitoring, lighting or device settings vary by model, connection and firmware. PSU monitoring is read-only. |

A recognised name alone does not guarantee that a device can be controlled. The [hardware list](docs/COMPATIBILITY.md) covers product IDs, model-specific restrictions, wireless connections and devices deliberately left in hardware mode.

## Set up your fans

**Example with three radiator and three case fans on one controller**

1. On Home, check the proposed radiator ports. noCUE initially suggests the first three. **Flash selected** identifies the LEDs. Trace the **motor cables** as well, since the lighting order can differ from the fan port order.
2. Select the fans physically mounted on the radiator and confirm. If you have fans on both sides, select both sets. **Not now** leaves the ports together until you decide.
3. Open **Devices → Fan groups** to change membership, split intake from exhaust or combine ports across controllers. A fan belongs to one group at a time. Several fans sharing a splitter appear as a single controllable channel.
4. In **Cooling**, select a group and choose a curve or a fixed percentage. For example, select coolant for the radiator and GPU temperature for the case fans if both readings are available. A group's location controls how the app draws it. The sensor selected for its curve determines what changes its speed.
5. Individual fan overrides take priority over the group. Clear an override to follow the group again. The pump has its own control.

| Built-in profile | Behaviour |
| --- | --- |
| Quiet | Lets the coolant warm up a little more before increasing fan speed. |
| Balanced | Ramps up sooner for everyday use. |
| Performance | Increases pump and fan speed earlier under load. |
| Max | Requests full speed. |

**Moving from iCUE?** Go to **Settings → Coming from iCUE** to preview the custom curves and pictures noCUE found. Choose what to bring over. The importer leaves the originals in place. Fixed-RPM rules need to be recreated as percentages.

## Lighting and LCD

- **Lighting** shows 29 effects with previews. Select a device or zone, then adjust colours, brightness, speed or direction where available. The temperature effect maps a sensor reading to a colour range.
- **Screen** can show one reading, two readings, a clock or a picture. Choose the sensor, turn the display to suit the pump mounting and overlay a reading on an image. Drag in a PNG, JPEG, WebP or GIF up to 32 MB. Decoded size and animation limits also apply.
- **Sensors** shows current, low and high readings with a five-minute history. CPU and GPU readings depend on the available drivers. See [how the sensors work](crates/board/README.md).

## Scenes and preview limits

A scene changes the cooling profile, lighting or display together. For example, create a **Night** scene with Quiet cooling and dimmed lights. Choose it on Home or from the tray, or set a time range. The strip above each editor tells you whether you are editing the active scene or the usual settings. Select **Same as usual** to remove a scene override.

In this preview, manual selection and time ranges work. The editor also shows triggers for programs, locking the PC and switching off displays, but the desktop app does not send those events yet. It can clear existing scene-specific device options but cannot add new ones. Key remapping and macros are unavailable. Features in the source tree can be ahead of the app.

## Cooling and recovery

The service monitors temperatures and motor speeds independently of the window. The default critical coolant limit is 52 °C. When that limit is reached, the service requests full cooling across controlled devices. It also watches for lost readings, stalled pumps and commands the controller did not follow. Software cannot guarantee that a disconnected or faulty device responds.

On stop, sleep or update, the service tries to return control to the cooler. Commander PRO uses an exit duty because it can retain the last speed. Compatible Hydro devices follow coolant curves onboard. The [cooling rules](docs/ARCHITECTURE.md#cooling-safety-rules) describe the different recovery paths.

| If you see… | What to check |
| --- | --- |
| iCUE is running | Quit iCUE from the tray. Check its sign-in setting if it keeps returning. |
| A missing temperature | Check the sensor source and optional driver. For a missing coolant reading, check the controller and its connection. |
| A pump warning or unexpected full speed | Stop demanding work and check Home for the exact alert. Verify pump operation and coolant temperature before resuming. |
| Setup cannot confirm onboard cooling | Cancel the update and check the active service and cooler before retrying. Do not force the handover. |

## Updates, data and feedback

- **Update** by running the new installer over the existing installation. Quit the tray app first, especially on early builds. Keep the app and service on the same version. Setup preserves settings and media.
- **Uninstall** through Windows Installed apps. Setup asks whether to keep settings and pictures. PawnIO is installed separately and may be in use by other programs.
- **Local data** stays under `%ProgramData%\noCUE`, including settings, pictures and service logs. The app communicates with the local service over a Windows named pipe. It has no account system or usage analytics.
- **Report a problem** with [a GitHub issue](https://github.com/soyjxck/nocue/issues/new). Include your Windows version, model, USB product ID, connection type, port layout and steps to reproduce. **Settings → Copy diagnostics** prepares a short report. Review it for personal details before posting. Keep serial numbers and private files out of public issues.

## Build from source

Use Windows x64, a stable Rust MSVC toolchain (Rust 1.95 or newer), Visual Studio C++ Build Tools and a Windows SDK. The installer also requires Inno Setup 6. Run these commands from the repository root.

```powershell
cargo build --locked -p nocue-app
cargo run --locked -p nocue-app -- --demo
cargo run --locked -p nocue-app -- --demo --full
```

The demo uses simulated devices. Close it before starting the next demo. The packaged release omits the demo switches. To exercise the desktop app, cooling logic and service without connecting to hardware, run the focused test suites below.

```powershell
cargo test --locked -p nocue-app -p nocue-engine -p nocue-custody -p nocue-host -p nocue-service -p fake-pc -p nocue-liar -- --test-threads=2
.\tools\package.ps1
```

The installer, corresponding source and checksums go to `artifacts\package`. See [release checks](docs/RELEASING.md), [architecture](docs/ARCHITECTURE.md), [driver development](docs/DRIVERS.md) and [Commander Core measurements](docs/COMMANDER-CORE.md). The separate [hardware-check utility](tools/hardware-check/src/main.rs) communicates with real devices. It is unnecessary for building, testing or installing noCUE.

## Credits and licence

noCUE is an independent project and has no affiliation with Corsair. Thanks to [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub), [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) and [liquidctl](https://github.com/liquidctl/liquidctl) for their protocol research.

The project source is [GPL-3.0-or-later](LICENSE). The desktop executable as a whole uses GPLv3 because it includes Slint. See [third-party licences and source references](THIRD-PARTY.md) for the complete breakdown. [Support development on Ko-fi](https://ko-fi.com/soyjack).
