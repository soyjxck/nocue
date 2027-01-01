# Wireless pairing

Open [the offline pairing wizard](index.html) in Edge or another current browser. Keep `pairing.css`, `pairing.js` and `wizard.js` beside it. The wizard works from a local folder with no server, installation or live device access. It never runs the repair tool, connects to noCUE, opens a USB device, requests Bluetooth access or sends a report anywhere. The optional Corsair links open online.

## Identify the devices

1. Choose **Original USB receiver**, **Bluetooth in Windows** or **SLIPSTREAM Multipoint**.
2. Select the exact model or enter its four-digit **cable** product ID. In Windows Device Manager, use **Properties → Details → Hardware Ids** and check for `VID_1B1C`. The wizard also accepts `1B1C:2B02` or `USB\VID_1B1C&PID_2B02`. Leave out instance paths and serial numbers.
3. For receiver pairing, check the adapter’s own USB ID separately. Confirm it came with the intended device. With a headset in a Multipoint group, use the headset’s original receiver. Stop for replacements, unknown variants or conflicting prompts.
4. Review the steps. Finish any firmware check, update or pause first. Keep cooling active and have spare input available. Use a separate PC free of competing tools for vendor software. Test each wireless device yourself.

The guide covers **36 cable IDs**, **24 receiver IDs with pairing steps**, Bluetooth steps for **29** cable IDs and **18** cable IDs on noCUE’s reviewed [Multipoint](https://help.corsair.com/hc/en-us/articles/4403252301965-iCUE-How-to-Set-up-SLIPSTREAM-Multipoint-in-iCUE) list. A further **27 receiver IDs** are labeled for identification only. Multipoint needs two or three different device types. See [Corsair’s receiver requirements](https://help.corsair.com/hc/en-us/articles/4403176744717-SLIPSTREAM-Multipoint-FAQ).

The wizard checks the [noCUE USB inventory](../../docs/USB.md) and [model-specific pairing routes](../firmware/README.md#pair-a-wireless-device). A named receiver is restricted to its listed model family. Generic SLIPSTREAM IDs `1BA6`, `1BDC`, `2B00` and V2 ID `2B1B` only narrow down the generation. **A listed family cannot prove ownership, firmware support or a working link.** An unlisted combination has no guide here. Check the exact labels with Corsair.

## Open a saved report

Choose **Open saved report** for a sanitized JSON file up to 256 KiB, encoded as UTF-8 or Windows UTF-16LE with a byte order mark. Use only shareable reports. Leave out credentials, device paths, serial numbers and traces.

- A saved **offline lookup** such as `nocuectl --json pairing 1B6E 1B98` fills the device fields. The wizard recalculates the steps locally and clears the receiver selection.
- A saved `nocuectl --json pairing` **snapshot** lists previous radio slots. A **watch** result describes a past observation. Neither supplies cable or adapter IDs. A firmware warning, blocked control or receiver mismatch puts guidance on hold while that report is open.
- **Copy readings** and **Community tests** files can show a relevant USB or manually entered ID. Many observations have no PID. The page labels simulated data and never uses these files to select a device.
- A saved `integrations.firmware.check --json` lookup can identify its single `usb_id`. Enter the IDs separately, especially for a group.

Files can be old, edited or simulated. They cannot verify identity or current status. **Start over** clears the selections and report from the page.

## Try a simulation without hardware

In **Practice a keyboard watch**, choose a keyboard and readings, then **Run simulation**. Try **New entry, then online** and **Old link wakes up**. The simulation needs two stable readings at least a second apart, a newly observed entry and a later online confirmation in the same slot on the same receiver. A wake, extra device, changed adapter, firmware pause or two-minute timeout stops the simulated watch. A sleeping entry stays unconfirmed. No report is used in a simulation.

The simulation models the [desktop watch](../../docs/CONTROL.md#wireless-pairing) for K70 CORE TKL WIRELESS `2B02` and VANGUARD `2B0F` or `2B21`. K65 PLUS uses [a different insertion sequence](https://www.corsair.com/us/en/explorer/gamer/keyboards/k65-plus-wireless/). The page cannot observe the shortcut, test a real receiver or confirm pairing.

From the checkout root, run the offline tests with Node.js and no additional packages.

```powershell
node --test integrations/slipstream/pairing.test.js
```

The tests compare the model list with the Rust planner, exercise receiver and Multipoint checks, verify saved report handling and replay simulated watch events. Page tests use a fake document.

## Repair an original IRONCLAW RGB WIRELESS link

**Experimental Windows tool. Tested only with simulated devices.** Use it only if wireless operation has already failed, the mouse still works over USB, and you can recover using [Corsair’s pairing wizard](https://help.corsair.com/hc/en-us/articles/360041190571-Pair-a-wireless-mouse-in-iCUE). A partial repair can leave the mouse usable only by cable. The two devices cannot commit changes together. There is no rollback.

| Required part | USB hardware ID |
| --- | --- |
| Original IRONCLAW RGB WIRELESS mouse connected by data cable | `1B1C:1B4C` |
| Its original receiver with a single stored peer | `1B1C:1B66` |

This tool cannot pair a replacement, add a peer, change a Multipoint group or repair the SE model. For other hardware, see the [pairing guide](../firmware/README.md#pair-a-wireless-device). The desktop app, service, CLI and MCP server never run this tool.

### Check the existing pair

Finish any firmware update first. Use a separate Windows PC with a spare keyboard and mouse. Keep cooling active on the original PC. The tool needs exclusive access to both vendor interfaces. If another tool owns either one, stop here. Leave only the intended receiver and mouse connected among your Corsair wireless devices.

Open a local terminal at the root of the installation or checkout with CPython 3.11 or later. With the original receiver and mouse both connected directly over USB, run

```powershell
python -B -m integrations.slipstream.ironclaw --check
```

This reads device properties, opens and closes temporary read handles and compares two observations. It leaves settings alone. It requires matching physical and reported model IDs, unambiguous USB serials, and a receiver listing only this mouse by serial. The wireless slot must be offline. The check leaves association IDs unread because some devices require a mode change to open that record. A cabled mouse can appear offline even when radio operation is fine. **Only the owner can confirm that wireless operation really failed.**

If a device stops responding or a handle cannot be confirmed, reconnect both devices to clear temporary state. If either check fails, use Corsair’s wizard. Some firmware may omit the serial, use a different roster layout or refuse reads in hardware mode. Do not override a mismatch.

### Repair a broken link

The following command can permanently replace both devices’ radio credentials. Keep the computer awake and both cables in place until prompted.

```powershell
python -B -m integrations.slipstream.ironclaw --repair
```

1. Read the warning and type the exact confirmation only if you own both devices and have a recovery option. Anything else cancels.
2. The tool temporarily selects software mode, rechecks both devices and reads their association IDs twice. Only if all four readings agree does it provision the receiver and then the mouse. It checks each reply and reads back the new association ID on both devices. It tries to restore both modes even after an error.
3. When prompted, leave the receiver connected, unplug only the mouse cable, select 2.4 GHz, wake the mouse and press Enter. The tool briefly enters software mode again on the original receiver to check the new association, restores hardware mode and checks twice for the same mouse online without the cable. Test movement and buttons yourself.

On interruption or an unconfirmed result, reconnect the mouse by cable. Reconnect the receiver to clear temporary state and use Corsair’s wizard. Avoid repeated repairs. No original key is read or backed up. A failure after a write can leave the two devices with different settings even if the application reported an error.

### Evidence and limits

The roster checks use the one-peer layouts from the noCUE receiver simulations. They require a matching reported length, a complete serial and zero padding. The exact layout and availability of hardware-mode reads on a physical `1B66` are unverified. Unknown replies stop the operation. A lost reply during a handle open can leave the handle occupied until reconnection. The helper requests I/O cancellation after a one-second wait. [Windows driver cancellation](https://learn.microsoft.com/en-us/windows/win32/fileio/canceling-pending-i-o-operations) can take longer, so this is no guarantee of when the process will return.

The [ckb-next interoperability report](https://github.com/ckb-next/ckb-next/pull/952) describes a pairing operation tested on an IRONCLAW wireless mouse. Its [USB product definitions](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/usb.h#L167-L168) identify this model and receiver. Those results do not establish compatibility for this Windows tool or every firmware revision.

The helper uses Bragi v1 on vendor page `FF42`, command usage 1, interface 1, with 65-byte reports including the Windows report ID. Commands address only the two USB devices. The operating system generates fresh random material. The tool accepts no credentials, saves no keys and prints no packet or serial values. It cannot guarantee memory erasure or protect against a USB trace. A wireless confirmation checks receiver status. Test pointer events separately.
