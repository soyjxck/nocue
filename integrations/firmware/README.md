# Device firmware checks and recovery

The Windows 0.3.0 preview includes a [read-only firmware command](../../docs/CONTROL.md#firmware-checks). Run `nocuectl firmware` for the local service’s handoff state or `nocuectl firmware 1BAC 1.6.26` for an offline lookup. Only **Devices** in the app can request a handoff. **Settings > Updates** is for noCUE itself.

The optional Python tool below can look up a USB product, compare a saved firmware version with signed LVFS records or help you decide how to handle a paused device. It cannot open a device, contact a running service, launch an updater, modify a pause or install firmware.

Run these commands from the repository root with Python 3.11 or newer. The basic check needs only the standard library. All examples use previously recorded information.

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
| `read-only` | No reviewed route in noCUE. Keep cooling active. The Commander controller and ELITE LCD are separate targets. See [the cooler limitations](../../docs/FIRMWARE.md#why-the-h150i-elite-lcd-xt-stays-read-only). |

The second group includes K70 RGB PRO `1BC6` with overlapping driver paths, MAKR 75, selected wireless keyboards and mice on USB, and selected receivers. A receiver ID never selects its radio child. The [local inventory](../../crates/known/devices.csv) supplies the product names for this cross-reference. Corsair must confirm each individual variant. Never run another updater alongside a noCUE session controlling the same device.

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

Add `--json` to make a support summary. It contains the model, USB ID, action, instructions and any supplied versions or catalogue results. It excludes file paths, fwupd device identifiers and serial numbers. Review the output before sharing it. Exit code **3** means hold, **1** means missing or invalid evidence, **2** means argument error, and **0** means the report was produced. No exit code permits a write.

## Compare a saved version or cabinet

For the optional `--snapshot` check, supply a local folder containing `firmware.xml.xz`, `firmware.xml.xz.jcat` and `LVFS-CA.pem`. This uses the [existing pinned CA, Jcat digest and OpenSSL CMS verification](../../tools/firmware_report.py). OpenSSL must support the code-signing purpose. Temporary verification files stay under `artifacts/firmware`. The checker never fetches missing files.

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

The [fwupd Corsair driver](https://github.com/fwupd/fwupd/blob/main/plugins/corsair/fu-corsair-device.c#L778-L785) marks device payloads unsigned. [LVFS archive signing](https://fwupd.github.io/libfwupdplugin/only-trusted.html) and the [plugin's normal update sequence](https://fwupd.github.io/libfwupdplugin/corsair-README.html) do not prove a Corsair device signature or recovery after power loss. No native writer or forced recovery is enabled.

## Offline tests

~~~powershell
python -B tools/test_firmware_report.py
~~~

The tests use synthetic metadata, cabinets and saved fwupd reports. They exercise matching, invalid input, ambiguous identities, rollback warnings, recovery outcomes and consistency with the Rust handoff list. No device, daemon, browser, installer or network access is needed.
