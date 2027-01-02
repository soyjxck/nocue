# Device firmware without iCUE

**Windows preview 0.7.0.** In **Devices**, noCUE can release selected wired keyboards and mice to Corsair’s browser updater while the cooling service continues running. Corsair’s page checks for firmware, requests permission and performs any update you approve. The installed iCUE app is unnecessary for this route. **Settings → Updates** only updates noCUE itself.

**Test status** · The Windows handoff has simulated tests only. A spare wired KATAR PRO XT with another input device available is the first hardware test candidate. There is no native flasher. Commander CORE, ELITE LCD, wireless devices and receivers remain read-only for firmware.

## Development tools

The [Windows fwupdtool review](../integrations/firmware/README.md#review-saved-windows-fwupdtool-reports) reads saved inventories and local evidence. It never launches an updater. Run `nocuectl firmware 2B0C` or `nocuectl firmware 2B31` for [GALLEON 100 SD and CLIPPER PRO MINI 60 instructions](../integrations/firmware/README.md#wired-web-hub-keyboards). These models require a login, so noCUE cannot use its automatic post-update check.

## Comparing versions in 0.4.0

The [firmware image audit](../integrations/firmware/README.md#audit-the-firmware-image-inside-a-cabinet) covers historical KATAR PRO XT (`1BAC`), SABRE RGB PRO (`1B79`) and SABRE PRO CS (`1B7A`) releases. Run it offline with signed LVFS metadata and a matching local cabinet to check the archive and the image inside. On Windows, the optional live check verifies the USB identity before and after two service readings. An audit leaves the device unchanged.

For the wired SABRE PRO CS (`1B7A`), the [firmware companion](../integrations/firmware/README.md#sabre-pro-cs-updater) checks one upgrade from 1.9.23 to 1.15.25 against signed LVFS data. Windows supports saved reports and live readiness checks. With one eligible mouse connected, `--prepare` saves verified metadata, the pinned cabinet and a salted identifier in a private `.nocupd` file. On Linux, `--install --prepared` rechecks eligibility and identity before asking system fwupd to install. Back on Windows, `--verify` checks the package and the original mouse’s reported version twice. The Windows browser updater selects its own firmware and cannot use this file. This workflow is experimental, with simulated tests only and no automatic rollback.

Use **Devices → Copy firmware report** before and after a handoff to save redacted JSON. The [offline checker](../integrations/firmware/README.md) can compare those files. The most recent resume result lasts only for this service connection. Save it before starting another check.

On **Resume control**, you can enter the final version shown by Corsair. The service first checks the device identity, mode and reported version. The app then compares that verified version with your optional entry. A mismatch at this point can appear after control has resumed. Review **Check the firmware result** before attempting another update. noCUE has no direct view of the browser or proof of what was installed.

## Offline checks in 0.4.0

The [firmware and recovery guide](../integrations/firmware/README.md) covers model lookup, reviewing a saved handoff and checking local LVFS packages for supported mice. The tool can run without a connected device. Successful package checks alone do not establish the board revision, bootloader behaviour or a reliable recovery path. The only in-app update route for devices remains the vendor handoff below.

## Check or update a device

1. Close iCUE and connect one supported device of that model directly by USB. Avoid hubs and docks. Use Chrome or Edge for the vendor page. Have a second input device available.
2. Open **Devices**, select the keyboard or mouse, choose **Check with Corsair**, then **Pause and open Corsair**. noCUE saves a pause, releases its controls and lighting, and confirms that the device is in onboard mode. Only a successful handoff opens the page in your default browser.
3. Select the same device in the browser. Review the version offered and decide whether to update. **Keep the device connected and the PC awake until the update finishes.** Closing noCUE does not signal completion.
4. After the check or update finishes, close Corsair’s tab. In **Devices**, choose **Resume control → Verify and resume**. noCUE reads the version again and reports whether it changed. This step is also needed if you skipped an update.

If the browser failed to open, resume the device before trying again. If your default browser lacks USB support, close that tab and open [the same Corsair utility](https://www.corsair.com/firmware-updater/index.html) in Chrome or Edge while noCUE confirms the device is paused.

If an update was interrupted or the page reports an error, follow [Corsair’s recovery guidance](https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware) before resuming. An unknown mode, a missing or changed identity or an older firmware version keeps the device paused. A pause survives app and service restarts.

While a device is paused, noCUE blocks launching its own installer from Settings and skips automatic installation on exit. If you launched noCUE Setup and then cancelled it, quit and reopen noCUE before starting a firmware check.

**Clear pause** is for a permanently removed device only. It becomes available after at least a minute of successful scans without the model or matching serial, if there are no indications of an unknown, inaccessible or bootloader device. noCUE checks again on confirmation. Never disconnect a device to clear a pause during a firmware update.

When verification fails, Devices shows the last reason until you try again. A missing device, a different serial number, duplicate command interfaces or an unexpected interface shape all leave the pause in place. Do not disconnect anything during an update.

## Eligible wired models

| Product | USB product IDs under vendor `1B1C` |
| --- | --- |
| KATAR PRO XT, SABRE PRO CS, SABRE RGB PRO | `1BAC`, `1B7A`, `1B79` respectively |
| M65 RGB ULTRA, M55 | `1B9E`, `2B03` respectively |
| K100 RGB | `1B7C`, `1B7D`, `1BC5` |
| K55 CORE RGB | `1BFE`, `2B05` |
| K65 RGB MINI | `1BAF`, `1BC3`, `1BCF` |
| K70 CORE RGB | `1BFD`, `1BFF`, `2B0A` |
| K70 CORE TKL, K70 MAX, K70 PRO TKL | `2B01`, `1BC0`, `2B14` respectively |
| K70 RGB PRO | `1BB3`, `1BC4`, `1BD4` |
| K70 RGB TKL CHAMPION SERIES | `1BB9` |
| VANGUARD 96, VANGUARD 96 PRO (0.3.0) | `2B0D`, `2B0E` respectively |

Version 0.3.0 adds two wired VANGUARD models to the 23 USB IDs in 0.2.2. Both require matching 1,025-byte reports. Verification uses session zero and reads mode, version and mode again, without login or settings writes. Wireless variants remain excluded.

These 25 IDs match noCUE’s wired Bragi driver and names on [Corsair’s published list](https://www.corsair.com/us/en/explorer/gamer/accessories/corsair-firmware-update-utility-everything-you-need-to-know/). The service also checks for one matching command interface, a matching input collection, a usable serial, a runtime firmware version and no conflicting control session. The browser makes the final compatibility decision. A variant with a different descriptor may remain read-only. K70 RGB PRO `1BC6` has a second driver path, so noCUE cannot reserve it exclusively.

## Sources and limits

| Route | Evidence and limits |
| --- | --- |
| [Corsair Firmware Update Utility](https://www.corsair.com/firmware-updater/index.html) | [Corsair lists selected peripherals and receivers](https://www.corsair.com/us/en/explorer/gamer/accessories/corsair-firmware-update-utility-everything-you-need-to-know/). A compatible browser asks the user to choose the device. The page checks versions and performs the update. The desktop iCUE app is optional for those models. |
| [Corsair Web Hub](https://www.corsair.com/web-hub) | A separate [model list](https://help.corsair.com/hc/en-us/articles/41336737122961-Corsair-Web-Hub) covers browser configuration. Require explicit firmware support for each model before directing anyone there to update. |
| [fwupd Corsair plugin](https://github.com/fwupd/fwupd/tree/main/plugins/corsair) | The [device table](https://github.com/fwupd/fwupd/blob/main/plugins/corsair/corsair.quirk) covers three wired mice and receivers `1B94` and `1BA6`. Its [protocol notes](https://fwupd.github.io/libfwupdplugin/corsair-README.html) describe bootloader transitions and separate receiver and child identities. This is a reference for an independent Windows implementation. |
| Older keyboards and mice | [ckb-next's firmware list](https://github.com/ckb-next/ckb-next/blob/master/FIRMWARE) includes historical versions and explicitly warns they may be stale. Treat these as research leads. |
| Coolers, fan controllers, power supplies and displays | No verified independent update and recovery procedure was established here. Do not select images by model name, a shared USB ID or a similar device's protocol. |

[Corsair's instructions](https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware) call for a direct USB connection, closing iCUE, explicit browser permission and an uninterrupted connection. A wireless update can also require its receiver. noCUE does not yet reserve receiver and child devices as a group.

## What the signed catalogue contains

These are the three matching records in the [LVFS stable catalogue](https://cdn.fwupd.org/downloads/firmware.xml.xz) inspected on 30 December 2026. None establishes the latest version available from Corsair.

| Corsair USB ID | Wired mouse | LVFS component | Release date | Listed version |
| --- | --- | --- | --- | --- |
| `1B1C:1BAC` | KATAR PRO XT | `com.corsair.bora.firmware` | 2022-05-26 | 1.6.26 |
| `1B1C:1B7A` | SABRE PRO CS | `com.corsair.tongs.firmware` | 2022-05-26 | 1.15.25 |
| `1B1C:1B79` | SABRE RGB PRO | `com.corsair.vise.firmware` | 2022-08-25 | 1.15.30 |

The compressed catalogue had SHA-256 `c9d3c2c46869d7ad74cda8239b19e4c8a3f05cd60f7414431ed29d3747fde237`. The detached CMS signature verified against the [LVFS CA distributed with fwupd](https://github.com/fwupd/fwupd/blob/main/data/pki/LVFS-CA.pem) with code-signing certificate checks enabled. There were no Corsair receiver or cooler records in that snapshot. An empty result leaves update status unknown.

The [fwupd driver](https://github.com/fwupd/fwupd/blob/main/plugins/corsair/fu-corsair-device.c#L778-L785) flags the device payload as unsigned. An LVFS signature authenticates the catalogue to LVFS. It does not establish a Corsair signature on an image, its suitability for a board revision or a recovery path. No firmware packages or payloads were downloaded or verified.

### Reproduce the lookup

Run from the repository root with Python 3.11+ and OpenSSL with CMS and `codesign` support. On Windows the tool can use Git for Windows' bundled OpenSSL. The offline tests use the Python standard library.

```powershell
python -B tools/test_firmware_report.py
python -B tools/firmware_report.py --online
python -B tools/firmware_report.py --online --pid 0C32
```

The [research tool](../tools/firmware_report.py) fetches only the index, its Jcat metadata and the pinned CA. It never opens a device, sends a device list or follows package links. Use `--snapshot FOLDER` instead of `--online` with a saved `firmware.xml.xz`, `firmware.xml.xz.jcat` and `LVFS-CA.pem`. The tool creates a folder in Python's temporary directory for verification and removes it afterwards.

The tool checks the SHA-256 and an LVFS code-signing signature before parsing the index. It matches the [noCUE USB inventory](../crates/known/devices.csv) to [fwupd instance GUIDs](https://fwupd.github.io/libfwupd/func.guid_hash_string.html), the Corsair vendor requirement, the `com.corsair.bp` protocol and triplet versions. It deliberately omits radio children and other protocols. It has no freshness or rollback history and checks one pinned LVFS trust path. It cannot authorize installations.

## How the handoff works

The [service](../crates/host/src/api.rs) accepts firmware actions only from the active console session. The [driver](../crates/peripheral/src/firmware.rs) rechecks live USB descriptors and saves the product ID, logical device ID (which can include its serial) and previous version in a [protected record](../crates/store/src/firmware.rs) outside backups. It holds the whole product ID while paused, including after a reset or path change. It stops normal commands, releases keys and lighting, waits for handles and in-flight transfers, then reads back mode and version before acknowledging the pause.

The [desktop app](../crates/app/src/firmware.rs) opens a fixed vendor URL with no identifiers or query parameters. It cannot see the outcome of a browser update. A saved pause alone never opens a browser. Resume checks identity, onboard mode and version before normal control can return. The dashboard, OpenRGB bridge and automatic noCUE updater cannot initiate a firmware handoff.

For a later native updater, use a maintained [package and metadata verifier](https://fwupd.github.io/libfwupdplugin/only-trusted.html). Verify the exact package, its contents, applicable hardware revisions, bootloader requirements and version policy before entering update mode. Require a verified recovery image and procedure for that revision. Keep firmware writes out of the ordinary service, local dashboard and automatic app updater.

**Test before enabling any writes.** Simulate duplicate models, missing serials, stale or mismatched images, active input, a stalled worker, rescan races, app or service restart, re-enumeration with a new path, and loss of power at each stage. Assert zero normal traffic to reserved devices while an unrelated simulated cooler continues to run. Then demonstrate update, failure recovery and version readback on a spare device with independent input available.

## Why the H150i ELITE LCD XT stays read-only

The [Commander CORE measurements](COMMANDER-CORE.md) document firmware `2.0.19` on one `0C32` controller with six fans. That is a historical observation. Its onboard cooling behavior was measured in normal operation. Pump and fan behavior during bootloader entry, erasure or recovery is unknown. [Corsair treats the cooler and ELITE LCD as separate firmware targets](https://help.corsair.com/hc/en-us/articles/4412131516813-ELITE-LCD-How-to-set-up-your-ELITE-LCD-in-iCUE-4-or-newer), and [its recovery guidance](https://help.corsair.com/hc/en-us/articles/4418659064077-ELITE-LCD-What-do-these-error-icons-on-my-iCUE-ELITE-CPU-Cooler-LCD-mean) still uses iCUE. Never use a controller cooling a live CPU as the first test unit.

The [public iCUE SDK](https://github.com/CorsairOfficial/cue-sdk/blob/master/src/include/iCUESDK.h) exposes no documented firmware-update call. Static file and version inspection of iCUE 5.54.46 found separate updater programs for different device families. No helper was run or decompiled. Knowing the command sequence alone would still leave image provenance, cooling continuity and recovery unproven.
