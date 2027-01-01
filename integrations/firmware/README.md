# Firmware checks, recovery and wireless pairing

In the Windows 0.4.0 preview, open **Devices** to find eligible wired devices, check a model with Corsair or review a pending firmware pause. **Settings > Updates** is for noCUE itself. The [read-only command](../../docs/CONTROL.md#firmware-checks) `nocuectl firmware` shows the service’s handoff state. Use `nocuectl firmware 1BAC 1.6.26` for an offline lookup.

The Python checker (`integrations.firmware.check`) can review saved reports, compare firmware with signed LVFS records and find [pairing steps for your model](#pair-a-wireless-device). It cannot open a device, contact a service, launch a browser, modify a pause, install firmware or change pairings. You can also [review saved Windows fwupdtool reports](#review-saved-windows-fwupdtool-reports) offline. A separate [SABRE PRO CS updater](#sabre-pro-cs-updater) can ask Linux fwupd to install one reviewed upgrade.

Run the Python commands from the repository root or installation folder with Python 3.11 or newer. The basic check needs only the standard library.

## Check and verify a wired device in the app

1. Under **Devices**, open a matching wired keyboard or mouse. The overview lists a matching model or a count. **Check with Corsair** requires a current service report with one matching USB identity, model and version. Read-only guidance can also appear for a device that reports no version. A known name alone never enables the button.
2. Use a direct USB connection, have another input device ready and close iCUE. Choose **Check with Corsair > Pause and open Corsair**. The service reserves the device before the app opens [Corsair’s updater](https://www.corsair.com/firmware-updater/index.html). In Chrome or Edge, authorize only the original device. Keep it connected, the PC awake and the updater open until it finishes.
3. Record the final firmware version shown by Corsair. If the check finished normally, close its tab and choose **Resume control**. Optionally enter that final version, for example `1.6.26`. If it is older than the starting version, keep the pause and [contact Corsair](https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware). If no check started, close any updater tabs and leave the field blank.
4. **Verify and resume** asks the service to check identity, mode and runtime version. An older or unreadable version fails verification. The optional entry stays in the app for comparison **after** the service resumes. A difference here means control may have resumed with a version you did not expect. Review **Last firmware check** or **Check the firmware result** under **Devices** before attempting another update.

The app compares the service reading with the next eligible reading for the same product and private device ID. It shows whether the versions agree, the original device is still missing or a different device or version appeared. It withholds another check for a conflicting target. These readings cannot establish what happened in the browser, whether firmware was installed or whether a newer version exists.

**If interrupted**, keep power connected, leave the pause in place and contact Corsair. Do not force a retry, load a file or clear a pause to regain control. **Clear pause** is only for a permanently retired device after the updater closes and the service confirms sustained absence. A pending pause survives restarts. The last resume result is kept only for the current service connection and is replaced by the next pause. Save it with **Copy firmware report** before closing the app or starting another check.

## Look up a device

~~~powershell
python -B -m integrations.firmware.check --pid 1BAC
python -B -m integrations.firmware.check --hardware-id 'USB\VID_1B1C&PID_1BAC&REV_0100'
python -B -m integrations.firmware.check --pid 0C32 --json
~~~

Use the four hexadecimal digits following `PID_` in a Corsair `VID_1B1C` hardware ID. The hardware ID form accepts an optional revision and interface number. Omit the instance path and serial. A revision in that string does not prove board compatibility.

| Result | What to do |
| --- | --- |
| `nocue-handoff` | For the [25 wired USB IDs](../../docs/FIRMWARE.md#eligible-wired-models), use **Devices > Check with Corsair** only when offered. Close iCUE, use one direct USB connection and have a spare input device ready. Choose **Pause and open Corsair**. Let noCUE release the device and Corsair confirm compatibility before approving an update in Chrome or Edge. |
| `vendor-list` | An additional 19 IDs correspond to families on [Corsair's utility list](https://www.corsair.com/us/en/explorer/gamer/accessories/corsair-firmware-update-utility-everything-you-need-to-know/). Exact variant support is unconfirmed. noCUE cannot reserve these devices. Ask Corsair about an independent update and recovery procedure. |
| `web-hub-guide` | For the models below, check the exact variant against the vendor guide. Only use [Corsair Web Hub](https://www.corsair.com/web-hub/index.html) on a PC free of noCUE and competing device tools, with no unresolved update or pause. These devices stay read-only in noCUE. |
| `read-only` | No reviewed route in noCUE. Keep cooling active. The Commander controller and ELITE LCD are separate targets. See [the cooler limitations](../../docs/FIRMWARE.md#why-the-h150i-elite-lcd-xt-stays-read-only). |

The second group includes K70 RGB PRO `1BC6` with overlapping driver paths, MAKR 75, selected wireless keyboards and mice on USB, and selected receivers. A receiver ID never selects its radio child. The [local inventory](../../crates/known/devices.csv) supplies the product names for this cross-reference. Corsair must confirm each individual variant. Never run another updater alongside a noCUE session controlling the same device.

For a Commander CORE cooler, record the controller and ELITE LCD versions separately. [Corsair’s error icon guide](https://help.corsair.com/hc/en-us/articles/4418659064077) distinguishes a missing pump speed signal from a general LCD fault. Never reseat a pump cap while powered. Keep cooling active and contact support before attempting recovery.

### Wired Web Hub keyboards

These keyboards require a login that noCUE’s firmware readback does not support. **Guide only.** Resolve any previous update or pause first. Use a PC free of noCUE and competing device tools. Have another input device ready and connect one matching keyboard directly by USB. In [Web Hub](https://www.corsair.com/web-hub/index.html), confirm the exact keyboard before allowing access.

| Keyboard and local USB ID | Corsair’s instructions |
| --- | --- |
| [GALLEON 100 SD](https://www.corsair.com/us/en/explorer/gamer/keyboards/galleon-100-sd/) `2B0C` | Check for keyboard firmware under **Device Settings**. The guide lists a separate Stream Deck update step and a recovery procedure specific to GALLEON. |
| [CLIPPER PRO MINI 60](https://www.corsair.com/us/en/explorer/gamer/keyboards/clipper-pro-mini-60/) `2B31` | Select the keyboard and look for a firmware update. Follow only the prompts for this model. |

Keep the tab open, the PC awake and the keyboard connected until the process finishes. If interrupted, keep power connected and [contact Corsair](https://help.corsair.com/hc/en-us) with the model, version and last Web Hub step. noCUE cannot verify the result.

~~~powershell
python -B -m integrations.firmware.check --pid 2B0C
python -B -m integrations.firmware.check --pid 2B31 --json
~~~

### Wireless Web Hub models

For an independent Web Hub check, charge the device, use direct USB connections and confirm the selected target in the browser. Follow only instructions shown for the exact product. Leave the tab open, the PC awake and the devices connected until complete. If interrupted, keep power connected and [contact Corsair](https://help.corsair.com/hc/en-us).

| Product and local USB ID | Where to check in Web Hub |
| --- | --- |
| [HARPOON v2 WIRELESS](https://www.corsair.com/us/en/explorer/gamer/mice/harpoon-v2-wireless/) `2B2E` | Use the mouse’s data cable and look for **Update Firmware**. |
| [SABRE v2 PRO Ultralight](https://www.corsair.com/us/en/p/gaming-mouse/ch-931g000-ww/sabre-v2-pro-ultralight-wireless-gaming-mouse-ch-931g000-ww) `2B28` | Confirm the exact variant and check **Device Settings > Firmware Update**. |
| SABRE v2 PRO WIRELESS [CF](https://www.corsair.com/us/en/explorer/gamer/mice/sabre-v2-pro-wireless-cf/) `2B25` or [MG](https://www.corsair.com/us/en/explorer/gamer/mice/sabre-v2-pro-wireless-mg/) `2B29` | Select the matching receiver and use **Device Setting > Check for Updates**. |
| [SABRE v3 PRO PureVector](https://www.corsair.com/us/en/explorer/gamer/mice/sabre-v3-pro-purevector-ultralight/) family, mouse `2B43` or receiver `2B42` | Verify the variant first. Check the cabled mouse and its receiver separately via **Add Device > Device Settings > Check for Updates**. Finish each check before changing connections. |
| [VANGUARD 96 WIRELESS](https://www.corsair.com/us/en/p/keyboards/ch-91f901e-na/vanguard-96-wireless-mechanical-gaming-keyboard-ch-91f901e-na) `2B0F` | Look under **Device Settings**. |

## Handle an interrupted or completed check

Use the **original** product ID. Use `--installed` for the firmware shown before the handoff. If you already have a later version reading from the original device, include `--readback` after a finished or skipped check. Versions use canonical decimal `major.minor.build`.

~~~powershell
python -B -m integrations.firmware.check --pid 1BAC --recover interrupted --installed 1.5.22
python -B -m integrations.firmware.check --pid 1BAC --recover finished --installed 1.5.22 --readback 1.6.26
python -B -m integrations.firmware.check --pid 1BAC --recover skipped
~~~

- **running** means keep the PC awake and leave the updater open and the device connected.
- **interrupted**, **missing**, **bootloader** or **changed** means leave the pause in place. Use **changed** for an uncertain identity or mode. Do not try another image, force an update or clear the pause to retry. Follow [Corsair's guidance](https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware) and contact support.
- **finished** or **skipped** can direct you to **Devices > Resume control > Verify and resume** after the updater has ended and its tab is closed. A lower version or a change after a skipped check keeps the recommendation on hold. Only the noCUE service can confirm the original identity, onboard mode and runtime version. If verification fails, keep the device paused.

### Review a saved noCUE report

In **Devices**, choose **Copy firmware report** and paste the JSON into a text file. The overview can include several candidates. Selecting a device narrows the report to that candidate. A pending pause takes priority even when you open a different device. The report excludes private device IDs, serial numbers, USB paths and service error text. It includes any optional version you entered. Review the file before sharing.

Save one report while paused as `paused.json`. After resuming and allowing the original device to report again, save another as `resumed.json`. You can check the second report alone or compare both.

~~~powershell
python -B -m integrations.firmware.check --pid 1BAC --nocue resumed.json
python -B -m integrations.firmware.check --pid 1BAC --nocue paused.json --after resumed.json --json
~~~

**readback-report** means the app recorded matching readings for this product, including the entered version if provided. **hold** means evidence is missing or conflicting, the device has yet to return or another problem needs review. A pair of redacted files cannot prove device identity, report order or that both came from the same check. The second file must include the app’s resume result. A new candidate list alone cannot confirm a return. Use `--after` separately from `--recover` and `--readback`.

Save a fresh report in a writable folder. The first command reads the service. The Python commands work offline. Replace the ID, outcome and version with your observations. Use a full path for the report if you run the checker from another folder.

~~~powershell
nocuectl --json firmware > firmware-state.json
python -B -m integrations.firmware.check --pid 1BAC --nocue firmware-state.json
python -B -m integrations.firmware.check --pid 1BAC --nocue firmware-state.json --recover finished --readback 1.6.26 --json
~~~

The checker also accepts a saved `nocuectl --json devices` report containing `firmwareCheck`. The limit is 4 MiB per report. Use the original export, without a PID argument to `nocuectl`. Never share or import the service’s private pause file. For a pause or a resume result, `installed` is the version **before** the check. A saved report can be stale. It cannot establish device identity, current ownership or whether a browser finished.

- **review-in-nocue** means the device was a candidate. Confirm that **Devices** still offers the check.
- **hold** means check the current state in **Devices**. A blocked session, a different target or a candidate without a matching pause cannot support recovery. A pause without an outcome also stays on hold.
- **review-removal** is for a permanently retired device only. Use `--nocue firmware-state.json --recover retired` only after the updater has ended and its tab is closed. It requires the matching pause and a saved `canReviewRemoval` flag. Review **Clear pause** in **Devices** only if still offered. The service checks absence again. Never unplug a device to make this option appear.

The service drops stale candidates on failed scans. Both USB collections must remain stable through version verification. Conflicting serials, an inaccessible collection or a changed saved reservation leave the device paused. A later verification can accept a new USB path for the same original device.

Add `--json` to make a support summary. It contains the model, USB ID, action, instructions and any supplied versions or catalogue results. It excludes file paths, fwupd device identifiers and serial numbers. Review the output before sharing it. Exit code **3** means hold, **1** means missing or invalid evidence, **2** means argument error, and **0** means the report was produced. No exit code permits a write.

## Pair a wireless device

For an already paired **IRONCLAW RGB WIRELESS** with a broken link, see the separate [experimental Windows repair tool](../slipstream/README.md). It requires the original receiver and the matching mouse. It cannot undo a partial write.

For a supported Bluetooth model, choose **Devices → Pairing guide → Bluetooth** in the Windows 0.4.0 preview. Select the model, put just that device into pairing mode, scan and check the selected name and any code Windows shows. The scan uses the name as a hint. Cancel if the match is uncertain. The [read-only CLI and MCP report](../../docs/CONTROL.md#wireless-pairing) can also verify newly observed SLIPSTREAM slots. Receiver setup still follows the model-specific instructions below.

Use each **peripheral’s cable PID**. A dongle ID alone cannot tell you which mouse, keyboard or headset belongs to it. Supply just `--pair` for one device. For SLIPSTREAM Multipoint, add the other one or two peripheral IDs after `--pair`.

~~~powershell
python -B -m integrations.firmware.check --pid 2B02 --pair
python -B -m integrations.firmware.check --pid 2B2E --pair
python -B -m integrations.firmware.check --pid 1B6E --pair 1B98 0A69 --json
~~~

**Before changing a pairing**, resolve any firmware pause or update first. Keep cooling active. Have another input device ready. Stop if a model, receiver or vendor prompt differs from the guide. For Web Hub or iCUE, use a separate PC free of noCUE and competing tools.

For the K70 CORE TKL and the two VANGUARD shortcuts below, noCUE can watch the original adapter while the keyboard pairs. Keep the service active and close competing tools. Connect only the original receiver, unplug the keyboard cable and select 2.4 GHz. If the keyboard stays disconnected, choose **Devices → Pairing guide → Start watch** or run `nocuectl pairing watch 2B02` with the matching cable ID. Wait for the prompt. The watch allows two minutes for a new receiver entry and a fresh online confirmation. A wake or an existing connection cannot confirm a new pairing.

The [K65 PLUS WIRELESS](https://www.corsair.com/us/en/explorer/gamer/keyboards/k65-plus-wireless/) (`2B10`, `2B11`, `2B23`) has its own 2.4 GHz sequence. Start with the receiver unplugged. Select 2.4 GHz, hold **Fn + Delete** for three seconds and insert the original adapter while Delete and the indicator flash, within 120 seconds. Look for solid white for three seconds and test typing. The live watch needs an initial receiver reading, so it cannot check this sequence.

| Method | What to do |
| --- | --- |
| Keyboard shortcut | With the original adapter connected and the keyboard in 2.4 GHz mode, hold **Fn + Delete** for two seconds to enter RF pairing on [K70 CORE TKL WIRELESS](https://www.corsair.com/us/en/explorer/gamer/keyboards/k70-core-tkl-wireless/) (`2B02`), [VANGUARD 96 WIRELESS](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-96-wireless/) (`2B0F`) or [VANGUARD AIR 99](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-air-99/) (`2B21`). Check that typing works wirelessly. |
| Web Hub | For HARPOON v2 and SABRE v2 CF or MG, authorize the original receiver in [Web Hub](https://www.corsair.com/web-hub/index.html). HARPOON v2 uses **… > Pair** on the receiver card. SABRE v2 CF and MG use **Device Setting > Pair**. Follow the prompts, then check wireless movement. |
| iCUE | Use the [mouse](https://help.corsair.com/hc/en-us/articles/360041190571-Pair-a-wireless-mouse-in-iCUE) or [headset](https://help.corsair.com/hc/en-us/articles/6268290956173-How-to-Pair-a-Slipstream-wireless-headset-with-its-wireless-receiver) wizard, or the keyboard manual linked in the report. Check that iCUE offers pairing for this exact device. |
| Multipoint | Review [Corsair’s compatible models](https://help.corsair.com/hc/en-us/articles/4403252301965-iCUE-How-to-Set-up-SLIPSTREAM-Multipoint-in-iCUE). Use one of each type at most. With a headset, use [its receiver](https://help.corsair.com/hc/en-us/articles/4403176744717-SLIPSTREAM-Multipoint-FAQ) and put the headset in USB mode. Connect each device directly by cable. In iCUE 5.14 or newer, select the receiver and choose **Connections > Pair**. If the combination needs new firmware, resolve that separately. Otherwise follow the wizard to completion, switch each device to SLIPSTREAM and test without the cables. |

The Multipoint guide covers a subset of older models with distinct cable IDs. [Newer dedicated receivers](https://www.corsair.com/uk/en/explorer/gamer/keyboards/understanding-the-difference-between-slipstream-multipoint-and-the-new-slipstream-wireless/) cannot be assumed to support sharing. A missing or unsupported selection never falls back to a generic pairing command. If pairing fails, keep all original receivers, avoid a factory reset and [ask Corsair](https://help.corsair.com/hc/en-us) about that exact combination.

noCUE can show link status for supported receivers. It has no verified way to reserve the entire receiver and all peers, authorize a replacement, or restore previous pairings after interruption. These guides leave changes to the owner and Corsair’s documented controls.

## Compare a saved version or cabinet

For the optional `--snapshot` check, supply a local folder containing `firmware.xml.xz`, `firmware.xml.xz.jcat` and `LVFS-CA.pem`. This uses the [existing pinned CA, Jcat digest and OpenSSL CMS verification](../../tools/firmware_report.py). OpenSSL must support the code-signing purpose. Verification uses Python’s temporary directory. The checker never fetches missing files.

~~~powershell
python -B -m integrations.firmware.check --pid 1BAC --installed 1.5.22 --snapshot artifacts/firmware
python -B -m integrations.firmware.check --pid 1BAC --snapshot artifacts/firmware --cab artifacts/firmware/example.cab
python -B -m integrations.firmware.check --pid 1BAC --fwupd artifacts/firmware/devices.json --snapshot artifacts/firmware --json
~~~

The example cabinet and device export are placeholders for your own local files. These two options are limited to the three reviewed mice.

| USB ID | Product | LVFS component |
| --- | --- | --- |
| `1BAC` | KATAR PRO XT | `com.corsair.bora.firmware` |
| `1B7A` | SABRE PRO CS | `com.corsair.tongs.firmware` |
| `1B79` | SABRE RGB PRO | `com.corsair.vise.firmware` |

- **Cabinet** (`cabinet-report`) compares a local `.cab` of up to 16 MiB with the exact archive size and SHA-256 in one signed catalogue record. It checks the component, USB instance GUID, vendor requirement, protocol and version format. It ignores filenames, URLs and inner image hashes. It never downloads, unpacks or runs the package. A match authenticates the archive bytes against the snapshot only. There is no freshness, rollback, board-revision or recovery guarantee.
- **fwupd** (`fwupd-report`) reads a saved [fwupdmgr](https://fwupd.github.io/libfwupdplugin/fwupdmgr.html) `get-devices --json` export of up to 4 MiB. It requires one matching wired GUID, the Corsair plugin, USB vendor, protocol, triplet format and an updatable runtime device without reported problems. It ignores offered packages and takes only the version. Treat the original export as private. No daemon or command is invoked to obtain it.
- **History** compares numeric versions. An absent record leaves the update status unknown. An older installed version alone cannot establish that an update is safe or available.

The [fwupd Corsair driver](https://github.com/fwupd/fwupd/blob/2.1.10/plugins/corsair/fu-corsair-device.c#L832-L848) marks device payloads unsigned. [LVFS archive signing](https://fwupd.github.io/libfwupdplugin/only-trusted.html) and the [plugin's normal update sequence](https://fwupd.github.io/libfwupdplugin/corsair-README.html) do not prove a Corsair device signature or recovery after power loss. The Windows app continues to use Corsair’s updater.

## Review saved Windows fwupdtool reports

The [offline checker](fwupdtool.py) reads existing [fwupdtool `get-devices --json` exports](https://github.com/fwupd/fwupd/blob/2.1.10/src/fu-tool.c#L862-L893) for KATAR PRO XT `1BAC`, SABRE PRO CS `1B7A` and SABRE RGB PRO `1B79`. It never runs fwupdtool, contacts a service, opens a device, downloads firmware or starts an install. You can run it on a PC without the mouse. The [offline tests](#offline-tests) also work without any saved files.

Use complete, unfiltered inventories so the checker can see other devices in the same group. The input is a JSON object with a `Devices` array. Each file can be up to 4 MiB. **Keep the originals private.** They can contain serial numbers and USB identifiers. The summary omits these and any file paths.

~~~powershell
python -B -m integrations.firmware.fwupdtool --pid 1BAC --inventory before.json --json
python -B -m integrations.firmware.fwupdtool --pid 1B79 --inventory before.json --nocue firmware.json
python -B -m integrations.firmware.fwupdtool --pid 1B7A --inventory before.json --snapshot artifacts/firmware --cab mouse.cab --recheck ready.json
python -B -m integrations.firmware.fwupdtool --pid 1B7A --inventory before.json --prepared sabre.nocupd --recheck ready.json --outcome completed --after returned.json readback.json --json
~~~

Replace the sample paths with your existing local files. Each observation needs its own file. For a local package check, use a [signed snapshot and matching cabinet](#audit-the-firmware-image-inside-a-cabinet) or a [prepared SABRE PRO CS package](#prepare-a-package-and-verify-the-return-on-windows). Both require OpenSSL with CMS code signing.

| Result | What the files establish |
| --- | --- |
| `comparison` | One matching runtime mouse in the inventory. The checker rejects duplicate IDs, shared composite groups, receiver children, conflicting USB identifiers, inconsistent version fields and unexpected device states. Optional `--nocue` requires the same model and version in a saved noCUE report with no pending pause or problem. An optional package check validates the signed catalogue, archive and image. |
| `rehearsal` | Only SABRE PRO CS from 1.9.23 to 1.15.25 qualifies. Add a local package and a second pre-update inventory with `--recheck`. Both inventories must show the same device ID, group, serial and bootloader version, with one matching stable LVFS upgrade in the mouse’s `Releases` list. |
| `readback-match` | For a reported completion, add `--outcome completed --after` and two later inventories. Both must show the same recorded identity and 1.15.25. |
| `hold` | Evidence is missing or conflicting, or the reported outcome is `interrupted`, `failed` or `unknown`. For an uncertain update, keep power connected, leave any pause in place and contact Corsair. Do not retry. |

Add `--json` to see the completed stages. Exit code **0** means the requested checks passed, **3** means hold and **2** means invalid arguments. These reports cannot establish freshness, prove the order of events or confirm a physical USB reconnection, board revision, installed image or recovery after interruption. A match never permits a write. This flow has been tested with simulated exports only.

## Audit the firmware image inside a cabinet

The separate [update companion](update.py) checks three specific releases against signed LVFS metadata. The audit can run without a connected mouse. It never downloads firmware, prepares an update, changes a pause or starts an installer.

~~~powershell
python -B -m integrations.firmware.update --audit 1BAC
python -B -m integrations.firmware.update --audit 1B79 --snapshot artifacts/firmware --cab "$HOME\mouse.cab"
python -B -m integrations.firmware.update --audit 1B7A --live
~~~

Use the USB product ID for the original mouse. The second example assumes you already have the matching LVFS cabinet and a local snapshot. Replace the paths with your own.

| ID | Mouse | LVFS release | Version | Cabinet bytes | Image bytes |
| --- | --- | --- | --- | ---: | ---: |
| `1BAC` | KATAR PRO XT | 13700 | 1.6.26 | 106,366 | 82,408 |
| `1B79` | SABRE RGB PRO | 15306 | 1.15.30 | 73,539 | 49,580 |
| `1B7A` | SABRE PRO CS | 13702 | 1.15.25 | 68,276 | 44,312 |

- For an **offline audit**, supply `--snapshot DIR`. Otherwise the companion fetches public metadata, signature and CA. It requires OpenSSL with CMS code signing. It checks the USB GUID, hardware requirements, component, release, version, image name, sizes and both SHA-256 values against [reviewed records](payload.py). For SABRE PRO CS it also requires the Corsair upgrade test from 1.9.23 on Ubuntu 22.04. The other two records lack a reviewed starting version.
- Add `--cab FILE.cab` to verify a **local cabinet** before looking inside. The reader handles one self-contained [cabinet folder](https://download.microsoft.com/download/4/d/a/4da14f27-b4ef-4170-a6e6-5b1ef85b1baa/%5Bms-cab%5D.pdf) of stored or [MSZIP](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-mci/3048c471-f739-4d30-bcb3-a962cfe84a69) data. It checks one uniquely named firmware image in memory, writes no extracted files and refuses unfamiliar layouts. The reader has been tested with synthetic cabinets only.
- For a **live comparison** on Windows, add `--live` from the installed noCUE folder. It checks the same unique USB serial before and after each of two noCUE reports. A pending pause, conflicting report or different serial stops the audit. The serial stays local. Never downgrade to match a historical release.

A match establishes that the supplied bytes agree with the signed LVFS record. It cannot establish a Corsair device signature, board compatibility, recovery after power loss or which image is running on the mouse. For a Windows update, use **Devices > Check with Corsair** when offered.

## SABRE PRO CS updater

**Experimental, tested with simulated devices only.** The [separate companion](update.py) supports one wired mouse and one upgrade. The [LVFS stable catalogue](https://cdn.fwupd.org/downloads/firmware.xml.xz) lists a Corsair OEM test dated 21 September 2022 from **1.9.23 to 1.15.25** for SABRE PRO CS (`1B1C:1B7A`, component `com.corsair.tongs.firmware`, release `13702`). This historical result cannot establish the latest Corsair version or guarantee recovery on your hardware. No receivers, coolers, other models, reinstalls or downgrades are supported.

### Check on Windows

From the installed noCUE folder, run this read-only check.

~~~powershell
python -B -m integrations.firmware.update --check
~~~

The companion asks the installed `nocuectl.exe` for a firmware report before and after verifying signed LVFS metadata. Both reports and the Windows USB serial readings must agree. The reports omit private identifiers, so the companion cannot bind the service readings directly to a serial number. For installation on Windows, use **Devices > Check with Corsair** to verify the original target and current availability.

From a writable folder, save a fresh `nocuectl --json firmware` report. Run the Python command from the repository root or installation folder, giving the path to the report.

~~~powershell
nocuectl --json firmware > firmware.json
python -B -m integrations.firmware.update --nocue firmware.json
~~~

This review checks the saved model, version and pause state against signed LVFS metadata. It fetches just the public catalogue, signature and pinned CA. To stay offline add `--snapshot DIR` with the three files described above. The report stays local. A saved report cannot start an installation or establish live readiness.

### Prepare a package and verify the return on Windows

**Preparation downloads firmware.** Use the installed noCUE folder, Windows with the service running and an OpenSSL installation that supports CMS code signing. Connect one wired SABRE PRO CS directly. Resolve any prior pause or interrupted update in Devices first. Choose a new file in a private, writable folder.

~~~powershell
python -B -m integrations.firmware.update --prepare "$HOME\sabre.nocupd"
~~~

The companion checks the noCUE report and the [Windows device instance](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/device-instance-ids) before and after downloading. It requires one [present USB device](https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_device_id_listw) with a healthy driver and a unique hardware ID. It checks the signed catalogue, Corsair test record and [both the cabinet and the image inside](#audit-the-firmware-image-inside-a-cabinet), then reads the file back. It refuses to overwrite an existing file. Keep the file private. It contains the signed LVFS metadata, pinned cabinet and a salted comparison value for the mouse. The raw serial number stays out of the file and console. The comparison helps detect a different mouse. It cannot authenticate a device against deliberate impersonation.

Use one update route. The prepared file is for the Linux companion below. Keep a copy when transferring to a separate Linux machine. For a Windows-only update, use [Devices > Check with Corsair](#check-and-verify-a-wired-device-in-the-app). Corsair’s [supported browser updater](https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware) selects its own firmware. Never feed the prepared file to Corsair’s utility, iCUE or a driver installer.

After an update, return the original mouse to Windows. Let the updater finish and follow **Verify and resume** in Devices if a noCUE handoff is pending. Once the original device is reporting normally again, run the following command.

~~~powershell
python -B -m integrations.firmware.update --verify "$HOME\sabre.nocupd"
~~~

Verification works without a network connection. It rechecks the stored signed catalogue and cabinet, confirms the original USB identity and requires two matching noCUE readings of 1.15.25. A missing mouse, a pause, an unchanged version or a different version stops verification. A vendor upgrade can be newer. Do not downgrade or retry to match this historical release. A matching version cannot prove which image or installer produced it.

**Why the Windows companion stops before flashing.** In [fwupd 2.1.10 for Windows](https://github.com/fwupd/fwupd/blob/2.1.10/docs/win32.md), the [device-specific install path](https://github.com/fwupd/fwupd/blob/2.1.10/src/fu-tool.c#L1437-L1451) appends the requested device after [collecting its composite group](https://github.com/fwupd/fwupd/blob/2.1.10/src/fu-engine.c#L5122-L5134). The same device can appear twice in the list of candidates. The separate [daemon transport](https://github.com/fwupd/fwupd/blob/2.1.10/src/fu-dbus-daemon.c#L2944-L2955) permits anonymous connections. The companion uses neither Windows route for installation.

The development branch [removed that extra insertion](https://github.com/fwupd/fwupd/commit/ff61dea78a645a33731d8a035e66b033d93cb6f9). Its [Windows guide](https://github.com/fwupd/fwupd/blob/main/docs/win32.md) now lists only the standalone tool. These changes leave the physical mouse’s bootloader behavior, exact board compatibility and recovery unverified.

The [Corsair firmware entry in Microsoft Update Catalog](https://www.catalog.update.microsoft.com/ScopedViewInline.aspx?updateid=0e0a609b-3153-4a53-a0b9-b22f31b69bce) targets System Firmware 3.07 on a UEFI resource. None of the three mouse IDs matched a verified [Windows Update firmware driver](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/updating-device-firmware-using-windows-update). Microsoft’s [Component Firmware Update](https://learn.microsoft.com/en-us/windows-hardware/drivers/cfu/cfu-inf-configuration) also requires compatible firmware, a matching HID collection and a device-specific INF. The [fwupd Corsair device list](https://github.com/fwupd/fwupd/blob/main/plugins/corsair/corsair.quirk) supplies no evidence of that support. Do not install a system firmware package or replace a USB driver to update a mouse.

### Check and install on Linux

Use an independent Linux boot with Python 3.11+, OpenSSL with CMS code-signing support, system [fwupdmgr](https://fwupd.github.io/libfwupdplugin/fwupdmgr.html) under `/usr/bin`, its Corsair plugin and the stable LVFS remote. Use a recent version supporting [local-install FILE DEVICE-ID](https://github.com/fwupd/fwupd/blob/2.1.10/src/fu-util.c#L1563-L1614). Leave fwupd’s normal trust and authorization checks enabled. Resolve any outstanding Windows firmware pause or interrupted update first. Connect the mouse directly to a USB port, keep the computer awake and on AC power, close competing device tools and have a spare input device ready.

~~~sh
python3 -B -m integrations.firmware.update --check
~~~

This checks the live device and daemon offer, downloads and verifies current LVFS metadata, and leaves firmware untouched. It requires one matching mouse, a readable serial number, normal runtime mode, a bootloader version and an unambiguous upgrade. An unexpected version, different package, blocked device or unsupported fwupd response stops the check.

To request installation, run the following in an interactive terminal, review the target and type the displayed phrase only if every detail matches.

~~~sh
python3 -B -m integrations.firmware.update --install
~~~

If you prepared the package on Windows, use this command in place of the download command above. Supply the path to your copy.

~~~sh
python3 -B -m integrations.firmware.update --install --prepared sabre.nocupd
~~~

Both commands require a fresh signed LVFS catalogue and the exact live fwupd offer. With a prepared file, the companion also verifies the stored signed catalogue, cabinet and original USB serial before asking for confirmation. A mismatch stops installation without downloading a replacement. Without a prepared file, it downloads the single reviewed 68,276-byte cabinet only after confirmation.

The cabinet’s SHA-256 must match both the catalogue and the reviewed value `fea6923757f83c54fbf082210467a48e6fd195874c46ae46972a68fad4535a68`. The companion also checks the firmware image inside and repeats the live checks before handing the cabinet and exact device ID to fwupd. The daemon handles firmware programming and the return to runtime mode. Success also requires USB re-enumeration and two matching readings of 1.15.25 with the original serial number, USB port, device ID and bootloader version. Test pointer movement afterward.

**If installation or readback fails**, keep power connected, leave the mouse plugged in and let fwupd finish. The result is uncertain. Do not retry, attempt a forced install or load a different package. [Contact Corsair](https://help.corsair.com/hc/en-us). The companion provides no automatic rollback or emergency bootloader writes.

## Offline tests

~~~powershell
python -B tools/test_firmware_report.py
python -B -m unittest integrations.firmware.test_fwupdtool
~~~

The tests use synthetic metadata, cabinets and saved fwupd and noCUE reports. They exercise matching, invalid input, ambiguous identities, rollback warnings, interrupted handoffs, resume comparisons, pairing combinations and consistency with the Rust handoff list. The simulated updater also tests Windows USB status, package preparation and Linux consumption, interrupted installs, swapped devices, package mismatches and readback. No device, daemon, browser, installer or network access is needed.
