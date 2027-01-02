<div align="center">

<a href="https://soyjxck.github.io/nocue/"><img src=".github/project-header.svg" width="100%" alt="noCUE — Corsair hardware control"></a>

**A free, open-source alternative to Corsair iCUE for Windows.**

Control your pump, fan curves, RGB lighting and LCD from one native Rust app.

<p align="center">
  <a href="https://github.com/soyjxck/nocue/releases/download/v0.7.0/noCUE-0.7.0-x64.exe"><img src="docs/images/download.svg" height="44" alt="Download noCUE 0.7.0 preview for Windows x64"></a>
  &nbsp;
  <a href="https://ko-fi.com/soyjack"><img src="docs/images/kofi.svg" height="44" alt="Support noCUE on Ko-fi"></a>
  &nbsp;
  <a href="https://buymeacoffee.com/soyjack"><img src="docs/images/buy-me-a-coffee.svg" height="44" alt="Buy Me a Coffee"></a>
</p>

[Download the Linux x86-64 preview](https://github.com/soyjxck/nocue/releases/download/v0.7.0/noCUE-0.7.0-linux-x86_64.tar.gz) · [Linux and Steam Deck instructions](docs/LINUX.md) · Simulator and read-only monitoring

**[Website](https://soyjxck.github.io/nocue/) · [App tour](https://soyjxck.github.io/nocue/#tour) · [Device lookup](https://soyjxck.github.io/nocue/#devices)**

<p align="center">
  <a href="https://github.com/soyjxck/nocue/releases"><img src="https://img.shields.io/github/v/release/soyjxck/nocue?include_prereleases&amp;label=preview&amp;color=E18B32&amp;labelColor=282C34" alt="Latest preview"></a>
  <a href="https://github.com/soyjxck/nocue/releases"><img src="https://img.shields.io/github/downloads/soyjxck/nocue/total?label=downloads&amp;labelColor=282C34&amp;color=0969DA" alt="Downloads"></a>
  <a href="https://github.com/soyjxck/nocue/stargazers"><img src="https://img.shields.io/github/stars/soyjxck/nocue?style=flat&amp;label=stars&amp;labelColor=282C34&amp;color=F4BB47" alt="GitHub stars"></a>
  <a href="https://github.com/soyjxck/nocue/issues"><img src="https://img.shields.io/github/issues/soyjxck/nocue?label=issues&amp;labelColor=282C34&amp;color=8658BB" alt="Open issues"></a>
  <a href="https://github.com/soyjxck/nocue/commits/main"><img src="https://img.shields.io/github/last-commit/soyjxck/nocue?label=last%20commit&amp;labelColor=282C34&amp;color=52667A" alt="Last commit"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-GPL--3.0--or--later-3478C7?labelColor=282C34" alt="Source licence GPL-3.0-or-later"></a>
  <br>
  <a href="#get-started"><img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D6?labelColor=282C34" alt="Windows 10 and 11 x64"></a>
  <a href="#build-from-source"><img src="https://img.shields.io/badge/Rust-1.95%2B-B7410E?logo=rust&amp;logoColor=white&amp;labelColor=282C34" alt="Rust 1.95 or newer"></a>
  <a href="https://github.com/soyjxck/gpui"><img src="https://img.shields.io/badge/native%20UI-GPUI-007654?labelColor=282C34" alt="Native UI using GPUI"></a>
  <a href="crates/board/README.md"><img src="https://img.shields.io/badge/PawnIO-optional-178272?labelColor=282C34" alt="Optional PawnIO driver"></a>
  <a href="#updates-data-and-feedback"><img src="https://img.shields.io/badge/Updates-opt--in-247A60?labelColor=282C34" alt="Optional in-app updates"></a>
  <a href="docs/FIRMWARE.md"><img src="https://img.shields.io/badge/Firmware-25%20wired%20IDs-9153B2?labelColor=282C34" alt="Browser firmware checks for 25 wired USB IDs"></a>
  <br>
  <a href="#set-up-your-fans"><img src="https://img.shields.io/badge/cooling-4%20profiles-2383C4?labelColor=282C34" alt="Cooling with four built-in profiles"></a>
  <a href="#lighting-and-lcd"><img src="https://img.shields.io/badge/RGB-29%20effects-C33E8D?labelColor=282C34" alt="RGB lighting with 29 effects"></a>
  <a href="docs/COMPATIBILITY.md#lighting-and-screens"><img src="https://img.shields.io/badge/LCD-480%20%C3%97%20480-7856C4?labelColor=282C34" alt="480 by 480 LCD"></a>
  <a href="#lighting-and-lcd"><img src="https://img.shields.io/badge/sensor%20history-5%20min-16836C?labelColor=282C34" alt="Five minutes of sensor history"></a>
  <a href="#scenes-and-preview-limits"><img src="https://img.shields.io/badge/scenes-apps%20%2B%20schedules-446CB3?labelColor=282C34" alt="Scenes with app and time triggers"></a>
  <br>
  <a href="docs/CONTROL.md"><img src="https://img.shields.io/badge/Automation-CLI%20%2B%20MCP-7452AE?labelColor=282C34" alt="CLI and MCP automation"></a>
  <a href="docs/INTEGRATIONS.md"><img src="https://img.shields.io/badge/Local-dashboard%20%2B%20API-3367A0?labelColor=282C34" alt="Local dashboard and HTTP API"></a>
  <a href="docs/INTEGRATIONS.md#http-and-metrics"><img src="https://img.shields.io/badge/Metrics-Prometheus-B84A22?labelColor=282C34" alt="Prometheus metrics"></a>
  <a href="docs/INTEGRATIONS.md#openrgb"><img src="https://img.shields.io/badge/OpenRGB-bridge-C33E8D?labelColor=282C34" alt="OpenRGB bridge"></a>
  <a href="#lighting-and-lcd"><img src="https://img.shields.io/badge/Recording-CSV-11796C?labelColor=282C34" alt="Record sensor readings to CSV"></a>
</p>

### [Get started](#get-started) · [Supported hardware](docs/COMPATIBILITY.md) · [Cooling and recovery](#cooling-and-recovery)

[0.7.0 release notes](https://github.com/soyjxck/nocue/releases/tag/v0.7.0) · [SHA-256](https://github.com/soyjxck/nocue/releases/download/v0.7.0/SHA256SUMS.txt) · [Known limitations](docs/BLOCKERS.md) · [Report an issue](https://github.com/soyjxck/nocue/issues/new) · [Build from source](#build-from-source) · [Technical notes](docs/ARCHITECTURE.md)

</div>

## About

Give your radiator fans a curve based on coolant temperature, let your case fans follow your GPU and put both readings on the pump screen. A Windows service keeps the settings active when you close the app or sign out. No account or internet connection is needed for everyday use.

> [!IMPORTANT]
> **Windows hardware control is a preview.** An [earlier hardware check](docs/COMPATIBILITY.md) verified coolant temperature, pump RPM and six fan readings on an H150i ELITE LCD XT with a Commander Core `0C32`. Most other models have only been tested in simulation. [Check your exact controller](docs/COMPATIBILITY.md) before enabling control.

**Windows upgrades from versions earlier than 0.6.0** · After installing, reselect any SSD temperature used by a curve, display or scene. See the [Windows upgrade instructions](docs/releases/0.7.0.md#install-or-upgrade-on-windows).

<a href="docs/images/home.png"><picture><source media="(prefers-color-scheme: light)" srcset="docs/images/home-light.png"><img src="docs/images/home.png" alt="Liquid Glass Home with the pump and fans, five minutes of coolant history, CPU and GPU readings and cooling profiles"></picture></a>

*Home in Liquid Glass, with simulated devices* · [Light](docs/images/home-light.png) · [Dark](docs/images/home.png)

| [Cooling](#set-up-your-fans) | [Lighting](#lighting-and-lcd) | [Pump screen](#lighting-and-lcd) |
| :---: | :---: | :---: |
| <a href="docs/images/cooling.png"><picture><source media="(prefers-color-scheme: light)" srcset="docs/images/cooling-light.png"><img src="docs/images/cooling.png" alt="Custom fan curve"></picture></a> | <a href="docs/images/lighting.png"><picture><source media="(prefers-color-scheme: light)" srcset="docs/images/lighting-light.png"><img src="docs/images/lighting.png" alt="LED effect previews and colour controls"></picture></a> | <a href="docs/images/screen.png"><picture><source media="(prefers-color-scheme: light)" srcset="docs/images/screen-light.png"><img src="docs/images/screen.png" alt="Coolant gauge and LCD face choices"></picture></a> |
| [Light](docs/images/cooling-light.png) · [Dark](docs/images/cooling.png) | [Light](docs/images/lighting-light.png) · [Dark](docs/images/lighting.png) | [Light](docs/images/screen-light.png) · [Dark](docs/images/screen.png) |

## What’s new in 0.7.0

**Liquid Glass** is the new default on Windows and Linux. On **Home**, compare five minutes of coolant history with the CPU and GPU temperature graphs. Switch between built-in and custom cooling profiles just below the readings. A tick marks the active profile.

For the previous look, choose **Classic** in **Settings → Appearance**. Both themes follow your desktop by default (**System**). Choose **Light** or **Dark** to keep one colour mode. noCUE saves these choices per user. Demo changes last until you quit. Windows high contrast takes priority.

The [Linux preview](docs/LINUX.md) offers the same interface on Wayland and X11, including SteamOS Desktop Mode. Try the controls in the simulator. Physical monitoring is read-only, so keep your existing cooling setup in place.

**Help test a device.** Open **Settings → Copy readings → Open reviewer**. Choose one device, check the file and decide whether to share it. The [community guide](integrations/community/README.md) explains how to compare reports and replay them without a service. Nothing is uploaded automatically. See [what still needs hardware](docs/BLOCKERS.md).

## Cooling profiles and integrations

On Windows, [create a profile](docs/DEVELOPMENT.md#set-up-three-radiator-fans-and-three-case-fans) that runs radiator fans from coolant temperature and case fans from the hotter of the CPU and GPU. You can [measure a single fan](docs/DEVELOPMENT.md#measure-one-fan) and [set a target RPM](docs/DEVELOPMENT.md#hold-a-target-speed). Setup updates the app, service and [CLI and MCP server](docs/CONTROL.md) together. Use the matching [Fan Control plugin](integrations/fan-control/README.md) for protocol 4.

| Want to… | Start here |
| --- | --- |
| Ask an assistant why the fans sped up | [Connect noCUE over MCP](docs/CONTROL.md) or run `nocuectl diagnose`. The 16 read-only tools include fan group diagnostics and firmware lookup. Each optional MCP change requires confirmation on the desktop. |
| Match your lighting to a game, display or audio | Use the [lighting studio](docs/INTEGRATIONS.md#lighting-studio) to arrange strips, grids and rings on a canvas. Layer effects and choose a screen or tab to sample. |
| See how each fan responds | Expand **Cooling → Fan calibration**. It learns RPM at steady duties during normal use, keeps 30 minutes of readings and leaves the curve in your hands. |
| Change several settings together | Combine weekdays, windows of time, alerts and sensor thresholds with **any** or **all** conditions. Add supported device options to a scene. |
| Move to a new installation | Open **Settings → Backups and migration**. Save a private backup, [convert selected iCUE lighting and keys](integrations/migration/README.md) if desired, then review before replacing settings. Restoring key assignments is a separate choice. |
| Check a receiver | In **Devices**, select a supported receiver to see paired slots and connection status. See the [pairing guide](integrations/firmware/README.md) for model-specific steps. |
| Check PSU fan settings | Select a supported USB HXi or RMi for automatic or manual fan mode, requested duty and +12 V overcurrent protection mode when reported. |
| Run extra motherboard fans | Set coolant and PSU curves in the [offline editor](integrations/fan-control/index.html). The [Fan Control plugin](integrations/fan-control/README.md) supplies requests for supplemental case fans. |
| Personalize headset sound | Compare five pairs with a local file in the [EQ editor](integrations/audio/index.html). Preview in the browser and export for Equalizer APO. |
| Connect another tool | **Settings → Local connections → Open guide** opens the [companion guide](integrations/index.html). It covers Home Assistant, Stream Deck, smart lights, Fan Control, the C++ game adapter, keyboard and audio editors, displays and [firmware checks](integrations/firmware/README.md). |

The [feature guide](docs/DEVELOPMENT.md#device-control-and-recovery) also covers [single-output Windows EQ](integrations/audio/README.md#single-output-eq-on-windows), [Bluetooth pairing and receiver checks](docs/CONTROL.md#wireless-pairing), [experimental IRONCLAW link repair](integrations/slipstream/README.md), [onboard keyboard and mouse profiles](integrations/keyboard/README.md#onboard-lighting) and [PSU fan curves and boosts](crates/psu/README.md). Check the [device limits](docs/COMPATIBILITY.md) first. Several tools need separate software. Opening the guide installs nothing.

## Get started

On Linux, follow the [desktop and Steam Deck instructions](docs/LINUX.md). The steps below are for Windows.

1. **Check your hardware.** You need Direct3D 11 and Windows 10 x64 build 19041 or later, or Windows 11 x64. For USB devices, look for `VID_1B1C` and the four digits after `PID_` in Device Manager → Properties → Details → Hardware Ids. Compare them with the [compatibility tables](docs/COMPATIBILITY.md).
2. **Right-click the iCUE tray icon and choose Quit** so iCUE can return control to your devices. Close other tools controlling the same channels. You can keep iCUE installed. While iCUE is running, noCUE suspends normal control.
3. **Run the [x64 installer](https://github.com/soyjxck/nocue/releases/download/v0.7.0/noCUE-0.7.0-x64.exe).** It installs the desktop app and an automatic Windows service. The installer has a detached noCUE signature. Windows may show “Unknown publisher” because the preview has no Authenticode certificate. The service installation needs administrator approval.
4. **Choose the optional components.** Setup can disable iCUE at sign-in. It also offers [PawnIO](https://pawnio.eu/), a separate driver for supported CPU temperature, package power, memory sensors and memory lighting. Installing it requires an internet connection. You can skip it for USB cooling, supported LCDs and USB lighting.
5. **Open Home and Devices.** Check the coolant reading and the RPM of each connected motor. Commander Core `0C32` is enabled by default. Other supported cooler models ask for permission. Choose **Not now** if you're unsure. You can change this under **Devices → your controller → Who controls it**.
6. **Keep warnings visible.** In **Settings**, enable **Start with Windows**, then select **Show a test** next to **Warnings**. The service can run without the tray app, but the tray app delivers notifications.

<details>
<summary>Check the installer download in PowerShell</summary>

For a manual signature check, download the [installer signature](https://github.com/soyjxck/nocue/releases/download/v0.7.0/noCUE-0.7.0-x64.exe.sig) beside the installer. From a trusted copy of the source, run the following in PowerShell using your download path.

```powershell
.\tools\verify-update.ps1 -Installer "$HOME\Downloads\noCUE-0.7.0-x64.exe"
```

Download [SHA256SUMS.txt](https://github.com/soyjxck/nocue/releases/download/v0.7.0/SHA256SUMS.txt) alongside the installer. In that folder, run the following before installing.

```powershell
$file = 'noCUE-0.7.0-x64.exe'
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
| [Corsair cases](docs/COMPATIBILITY.md#cases) | Obsidian 1000D, SPEC-OMEGA RGB, 5000T and 9000D AIRFLOW lighting through their controllers. Fan speed control depends on the motor connections. |
| [HXi and RMi power supplies](docs/COMPATIBILITY.md#power-supplies) | USB monitoring. On eligible models, noCUE can [raise an existing manual fan request or return control to the supply](crates/psu/README.md). Supported LINK supplies report through their System Hub. |
| Selected headsets, mice, keyboards, mats and receivers | Monitoring, lighting or device settings vary by model, connection and firmware. |

The [compatibility guide](docs/COMPATIBILITY.md) also covers AXi and older Hydro monitoring, NEXUS touch controls, SCUF battery readings and extra button assignments. The [local dashboard, HTTP API, Prometheus metrics and OpenRGB bridge](docs/INTEGRATIONS.md) are optional Windows features.

Find your model in the [USB product index](docs/USB.md) or see [what OpenLinkHub can do that noCUE still lacks](docs/OPENLINKHUB.md).

| [Obsidian 1000D case lighting](docs/COMPATIBILITY.md#cases) | [HX1000i power monitoring](docs/COMPATIBILITY.md#power-supplies) |
| :---: | :---: |
| [![Demo showing the 1000D front-panel port selection and six case fans](docs/images/case.png)](docs/images/case.png) | [![Demo showing 431 W output, 43% load and three output rails](docs/images/power.png)](docs/images/power.png) |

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

**Moving from iCUE?** Go to **Settings → Coming from iCUE** to preview the custom curves and pictures noCUE found. Choose what to bring over. The importer leaves the originals in place. noCUE imports fixed-RPM fan rules from 300 to 6,000 RPM as **Target RPM**. Pumps use percentages or curves.

## Lighting and LCD

- **Lighting** shows 29 effects with previews. Select a device or zone, then adjust colours, brightness, speed or direction where available. The temperature effect maps a sensor reading to a colour range.
- **Screen** can show one reading, two readings, a clock or a picture. Choose the sensor, turn the display to suit the pump mounting and overlay a reading on an image. Drag in a PNG, JPEG, WebP or GIF up to 32 MB. Decoded size and animation limits also apply.
- **Sensors** shows current, low and high readings with a five-minute history. In **Settings**, turn on **Record to CSV** to save up to 200 readings every five seconds. CPU and GPU readings depend on the available drivers. See [how the sensors work](crates/board/README.md).

## Scenes and preview limits

A scene changes the cooling profile, lighting or display together. For example, create a **Night** scene with Quiet cooling and dimmed lights. Choose it on Home or from the tray, or set a time range. The strip above each editor tells you whether you are editing the active scene or the usual settings. Select **Same as usual** to remove a scene override.

In addition to manual selection and time ranges, noCUE can watch for the foreground program, running programs, Windows locking and displays switching off. Keep the app in the tray for those triggers. The scene editor also offers reversible device settings. Calibration, firmware and persistent hardware changes stay out of scenes.

**Extra buttons and macros** are available on selected devices. Open **Devices → your device → Key assignments**. Choose an extra button or dial, then pick a media or lighting action or enter a shortcut such as `Ctrl+Shift+S`. A sequence such as `Ctrl+C, 200ms, Ctrl+V` plays once. [See supported keys and limits](docs/COMPATIBILITY.md#key-assignments).

## Cooling and recovery

The service monitors temperatures and motor speeds independently of the window. The default critical coolant limit is 52 °C. When that limit is reached, the service requests full cooling across controlled devices. It also watches for lost readings, stalled pumps and commands the controller did not follow. Software cannot guarantee that a disconnected or faulty device responds.

On stop, sleep or update, the service tries to return control to the cooler. Commander PRO uses an exit duty because it can retain the last speed. Compatible Hydro devices follow coolant curves onboard. The [cooling rules](docs/ARCHITECTURE.md#cooling-safety-rules) describe the different recovery paths.

| If you see… | What to check |
| --- | --- |
| iCUE is running | Quit iCUE from the tray. Check its sign-in setting if it keeps returning. |
| A missing temperature | Check the sensor source and optional driver. For a missing coolant reading, check the controller and its connection. |
| A pump warning or unexpected full speed | Stop demanding work and check Home for the exact alert. Verify pump operation and coolant temperature before resuming. |
| A missing cooler | Check its connection. If noCUE is still trying to return control, select the cooler in **Devices**. Choose **Forget it → I removed this cooler** only if you physically removed it. |
| Setup cannot confirm onboard cooling | Cancel the update and check the active service and cooler before retrying. Do not force the handover. |

## Updates, data and feedback

- **Device firmware** is under **Devices → select a wired keyboard or mouse → Check with Corsair**. noCUE pauses that device while cooling stays active. Corsair checks and installs firmware in your browser with your approval. When finished, close the tab and choose **Resume control**. See [eligible models and recovery](docs/FIRMWARE.md). The handoff has simulated tests only.
- **Before upgrading**, finish any firmware update and resume control. Cancel if Setup cannot confirm the cooling handover. Check the [upgrade notes](docs/releases/0.7.0.md#install-or-upgrade-on-windows) for older versions and SSD sensors.
- **Updating from 0.2.1 or earlier** requires one manual upgrade. Quit the tray app and run the [new installer](https://github.com/soyjxck/nocue/releases/download/v0.7.0/noCUE-0.7.0-x64.exe) over the existing installation. Setup updates the app and service together and preserves settings and media.
- **To check for a new version of noCUE**, open **Settings → Updates → Check for updates**. Select **Install** when a newer version appears. **Include previews** is on by default for 0.x builds because the current releases are previews. Turning it off limits checks to stable releases.
- **Automatic updates are optional.** Manual is the default. Notify checks GitHub daily while the app is running. Automatic also downloads the installer and opens Setup the next time you choose **Quit noCUE** after the download finishes. Closing the window to the tray or signing out does not start Setup. You can install sooner from Settings. Windows still asks for administrator approval.
- **Downloads** use HTTPS and the official GitHub release. The app requires a matching [noCUE signature](docs/RELEASING.md#update-signatures), file size, SHA-256 and installer version before starting Setup. The verification key is built into noCUE. Preferences and cached downloads live under `%LOCALAPPDATA%\noCUE`. A failed check leaves the installed version alone. Automatic checks retry after an hour if GitHub is unavailable.
- **Uninstall** through Windows Installed apps. Setup keeps settings and pictures by default. **No** removes shared settings and pictures plus the two noCUE folders shown in the prompt. Those folders belong to the account running the uninstaller as administrator and include key assignments, recording preferences and downloaded installers. Other Windows accounts keep their own files and sign-in settings. PawnIO is installed separately and may be in use by other programs.
- **Local data** includes service settings, pictures and logs under `%ProgramData%\noCUE`. noCUE stores button assignments separately in `%APPDATA%\noCUE\keys.json` for each Windows account. The app communicates with the local service over a Windows named pipe. It has no account system or usage analytics.
- **Report a problem** with [a GitHub issue](https://github.com/soyjxck/nocue/issues/new). Include your Windows version, model, USB product ID, connection type, port layout and steps to reproduce. **Settings → Copy diagnostics** prepares a short report. Review it for personal details before posting. Keep serial numbers and private files out of public issues.

## Build from source

For Linux, follow the [Linux build and test instructions](docs/LINUX.md#build-and-test).

On Windows x64, use a stable Rust MSVC toolchain (Rust 1.95 or newer), Visual Studio C++ Build Tools and a Windows SDK. The installer also requires Inno Setup 6. Run these commands from the repository root.

```powershell
cargo build --locked -p nocue-app
cargo run --locked -p nocuectl -- --demo diagnose
cargo run --locked -p nocue-app -- --demo
cargo run --locked -p nocue-app -- --demo --full
cargo run --locked -p nocue-app --features demo -- --render-demo artifacts/screens
```

The demo uses simulated devices. Close it before starting the next demo. The Windows installer omits the demo switches. To exercise the desktop app, cooling logic and service without connecting to hardware, run the focused test suites below.

```powershell
cargo test --locked -p nocue-app -p nocue-engine -p nocue-custody -p nocue-host -p nocue-service -p fake-pc -p nocue-liar -- --test-threads=2
.\tools\package.ps1 -Development
```

The unsigned installer, corresponding source and checksums go to `artifacts\package\development`. See [release checks](docs/RELEASING.md), [architecture](docs/ARCHITECTURE.md), [driver development](docs/DRIVERS.md) and [Commander Core measurements](docs/COMMANDER-CORE.md). The separate [hardware-check utility](tools/hardware-check/src/main.rs) communicates with real devices. It is unnecessary for building, testing or installing noCUE.

## Credits and licence

noCUE is an independent project and has no affiliation with Corsair. Thanks to [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub), [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) and [liquidctl](https://github.com/liquidctl/liquidctl) for their protocol research.

The project source is [GPL-3.0-or-later](LICENSE). The desktop app uses [our GPUI fork](https://github.com/soyjxck/gpui/tree/v0.3.0-hibiki.1). See [third-party licences and source references](THIRD-PARTY.md) for the complete breakdown.
