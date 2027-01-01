# What OpenLinkHub can do that noCUE still lacks

[USB index by product ID](USB.md) · [Hardware compatibility](COMPATIBILITY.md) · [Report a device](COMPATIBILITY.md#report-a-device)

This comparison covers **the Windows 0.3.0 preview**, checked on 31 December 2026 against [OpenLinkHub at 4bf0a06](https://github.com/jurkovic-nikola/OpenLinkHub/tree/4bf0a064de6a4540d3480e85c2b7d1e39951d601). We tested the [0.3.0 additions](COMPATIBILITY.md#additions-in-030) with simulated devices.

**All 188 Corsair USB product IDs** in the [OpenLinkHub driver registry](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/devices.go#L756) appear in noCUE’s driver lists. Two are deliberate cooling refusals. Some entries only report battery level or identify a display. **There is no measured percentage for full feature support.** In particular, direct motherboard PWM, PSU fan overrides, onboard headset EQ and several model-specific settings remain unavailable.

## Devices added in 0.2.2

| Product | USB product IDs | What noCUE 0.2.2 provides |
| --- | --- | --- |
| Hydro H80i v2, H100i v2, H115i | `0C08`, `0C09`, `0C0A` | Asetek 690LC coolant, pump and fan readings over WinUSB. Older H80i GT, H100i GTX and H110i GTX variants on `0C02`, `0C03` and `0C07` also have monitors. |
| Hydro H150i PRO, H115i PRO, H100i PRO | `0C12`, `0C13`, `0C15` | Asetek PRO coolant, pump and two or three fan readings over WinUSB. OpenLinkHub calls these “PLATINUM”. The USB IDs distinguish them from RGB Platinum models with cooling control. |
| Corsair LINK USB dongle and AXi supplies | `1C00`, `1C02`, `1C11` | [Monitoring](COMPATIBILITY.md#power-supplies) through the serial dongle or AX1500i serial interface. AX1600i uses WinUSB. |
| XENEON EDGE | `1D0D` | Identification and an optional 2560 × 720 [browser dashboard](INTEGRATIONS.md) with preset and custom layouts. The [reference driver](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/xeneonedge/xeneonedge.go) writes persistent panel settings without a verified way for noCUE to read their current values first. noCUE sends no monitor commands. |

**Windows must already have the appropriate WinUSB or serial driver.** noCUE does not install or replace USB drivers. The two Asetek families use different requests and endpoints, documented by [liquidctl’s 690LC driver](https://github.com/liquidctl/liquidctl/blob/292dc561361cfbc0cdee155c26662131fe160989/liquidctl/driver/asetek.py) and [PRO driver](https://github.com/liquidctl/liquidctl/blob/292dc561361cfbc0cdee155c26662131fe160989/liquidctl/driver/asetek_pro.py). Neither Asetek driver changes the fans, pump, alarms or lights. A separate CoolIT driver reads selected older models on `0C04`.

## Where a matching ID still leaves gaps

| Area | What to expect in noCUE |
| --- | --- |
| Cooling | H100i RGB PRO XT `0C2D` and CORSAIR ONE `0C14` are [deliberately refused](../crates/hydro/src/models.rs). The first has reports of pump stops. The second needs coordinated CPU and GPU cooling. User consent never bypasses either refusal. |
| Power supplies | HXi, RMi, AXi and LINK supplies provide readings on supported connections. OpenLinkHub offers PSU fan control on some models. noCUE reports fan mode, fixed requests and +12 V protection on supported USB HXi/RMi devices. It leaves those settings unchanged. |
| iCUE NEXUS | The [six-tile dashboard](COMPATIBILITY.md#nexus-pages-and-touch) has preset pages, custom widgets, swipe navigation, media keys and tap assignments. Display and touch are separate opt-ins. The 0.3.0 editor adds custom labels, tile widths, charts and software dimming. Hardware brightness and import of [OpenLinkHub LCD profiles](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/nexus/nexus.go) are unavailable. |
| Keyboards | [Extra buttons and dials](COMPATIBILITY.md#key-assignments) can run shortcuts and timed sequences. The [keyboard editor](../integrations/keyboard/README.md) exports supported typing-key remaps for PowerToys. FlashTap is available on selected models. Primary [actuation thresholds](../crates/bragi/src/file/actuation.rs) require a wired K70 MAX `1BC0`, K70 PRO TKL `2B14`, VANGUARD 96 PRO `2B0E` or CLIPPER PRO MINI 60 `2B31` in software mode with all four settings tables readable. Wireless keyboard settings remain more limited. |
| Mice | SABRE V2 PRO, MG and CF report battery and charging. They can expose DPI stages, sensor options and sleep after a successful settings read. Polling changes require the cable. Button remapping and profile replacement are unavailable on these models. Wired SCIMITAR RGB ELITE WIRELESS supports a one-time surface calibration action in software mode. DARK CORE RGB SE only reports battery. HARPOON V2 lighting remains off until its DPI button behaviour is verified. |
| Headsets | HS80 RGB USB `0A88` can show its USB device version and microphone button activity. Selected VIRTUOSO and SE models can also report button activity. HS55 WIRELESS and HS80 MAX receivers can expose a wheel press. These depend on the input reports Windows receives. Classic VOID lighting stays restricted where RGB could interfere with mute. The [audio editor](../integrations/audio/README.md) offers local A/B comparisons and exports filters for Equalizer APO. SoundID and hardware surround controls remain unavailable. |
| Motherboard fans | OpenLinkHub provides [motherboard PWM control](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/docs/motherboard-pwm.md). The [Fan Control plugin](../integrations/fan-control/README.md) can map coolant, PSU temperature and the highest fan target to additional case fans. Fan Control owns those motherboard headers. |

### Desktop integrations

Version 0.3.0 adds a [lighting studio and companion tools](INTEGRATIONS.md#companion-tools) and a [local CLI and MCP server](CONTROL.md). The C++ game adapter works with rebuildable games. Supported receivers refresh their pairing lists and show link status. New SLIPSTREAM pairings, native firmware flashing and universal onboard profile editing remain outside the supported paths.

OpenLinkHub documents its [web interface and PWA](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/README.md), [HTTP API](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/api/README.md) and [OpenRGB integration](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/openrgb/README.md). noCUE’s [dashboard, HTTP API, Prometheus metrics and OpenRGB integration](INTEGRATIONS.md) are opt-in and available only over loopback on the same PC. The Windows user session supplies foreground app, running program, lock and display state changes for scenes. Linux UPower and hwmon integrations are platform specific.

OpenLinkHub scripts need changes to use [noCUE’s endpoints](INTEGRATIONS.md#http-and-metrics). The API can change scenes, cooling profiles and lighting. The [OpenRGB bridge](INTEGRATIONS.md#openrgb) accepts one SDK client and exposes lighting zones in Direct mode. It cannot resize zones, edit stored effects or run plugins.

## Beyond the comparison

The [noCUE name table](../crates/known/src/lib.rs) has **301 Corsair IDs**. The service registers **254**, including 66 outside the OpenLinkHub registry. The remaining 47 names include radio-only devices reached via receivers, unsupported devices and bootloaders. Neither inventory covers every Corsair product. Examples without direct registrations include K90 `1B02`, Vengeance K60 `0A60`, HS40 USB `0A06` and HS65 SURROUND USB adapter `0A87`.

The counts use unique USB product IDs under Corsair vendor `1B1C`. A receiver and its wired device can count separately. Memory, fans, pumps and case lights behind a hub are outside the count unless they have their own USB ID. Both projects register four [SCUF ENVISION PRO and V2 IDs](USB.md#scuf) under vendor `2E95`. noCUE monitors battery and charging and leaves controller input, vibration and lighting unchanged.

[OpenLinkHub’s supported devices page](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/docs/supported-devices.md) lists VIRTUOSO SE `0A45` and HS80 receiver `0A6A` without corresponding entries in its driver registry. The [USB index](USB.md) includes `0A45` as an extra row outside noCUE’s 301 names. That ID has no verified driver. Other SE variants use `0A3D` and `0A3F` over USB. noCUE accepts HS80 receivers `0A6A` and `0A6B` only with a matching headset. Four IDs appear only in OpenLinkHub’s registry, `0A6B`, `1B65`, `1BC4` and `2B11`.

## Reproduce the comparison

With an existing Git checkout of OpenLinkHub at the revision above, run these commands from the noCUE source folder. The service test lists the registered roles without enumerating connected devices. The Python check reads the two OpenLinkHub files from the checkout’s HEAD and compares them with the checked-in index.

```powershell
cargo test --locked -p nocue-service usb_registration_report -- --nocapture --test-threads=1
python tools/usb-report.py F:/path/to/OpenLinkHub
```

To refresh [the index](USB.md), append `--write` to the second command, then review the driver restrictions and counts on this page.
