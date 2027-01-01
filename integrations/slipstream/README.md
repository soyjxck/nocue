# Repair an original IRONCLAW RGB WIRELESS link

**Experimental Windows tool. Tested only with simulated devices.** Use it only if wireless operation has already failed, the mouse still works over USB, and you can recover using [Corsair’s pairing wizard](https://help.corsair.com/hc/en-us/articles/360041190571-Pair-a-wireless-mouse-in-iCUE). A partial repair can leave the mouse usable only by cable. The two devices cannot commit changes together. There is no rollback.

| Required part | USB hardware ID |
| --- | --- |
| Original IRONCLAW RGB WIRELESS mouse connected by data cable | `1B1C:1B4C` |
| Its original receiver with a single stored peer | `1B1C:1B66` |

This tool cannot pair a replacement, add a peer, change a Multipoint group or repair the SE model. For other hardware, see the [pairing guide](../firmware/README.md#pair-a-wireless-device). The desktop app, service, CLI and MCP server never run this tool.

## Check the existing pair

Finish any firmware update first. Use a separate Windows PC with a spare keyboard and mouse. Keep cooling active on the original PC. The tool needs exclusive access to both vendor interfaces. If another tool owns either one, stop here. Leave only the intended receiver and mouse connected among your Corsair wireless devices.

Open a local terminal at the root of the installation or checkout with CPython 3.11 or later. With the original receiver and mouse both connected directly over USB, run

```powershell
python -B -m integrations.slipstream.ironclaw --check
```

This reads device properties, opens and closes temporary read handles and compares two observations. It leaves settings alone. It requires matching physical and reported model IDs, unambiguous USB serials, and a receiver listing only this mouse by serial. The wireless slot must be offline. The check leaves association IDs unread because some devices require a mode change to open that record. A cabled mouse can appear offline even when radio operation is fine. **Only the owner can confirm that wireless operation really failed.**

If a device stops responding or a handle cannot be confirmed, reconnect both devices to clear temporary state. If either check fails, use Corsair’s wizard. Some firmware may omit the serial, use a different roster layout or refuse reads in hardware mode. Do not override a mismatch.

## Repair a broken link

The following command can permanently replace both devices’ radio credentials. Keep the computer awake and both cables in place until prompted.

```powershell
python -B -m integrations.slipstream.ironclaw --repair
```

1. Read the warning and type the exact confirmation only if you own both devices and have a recovery option. Anything else cancels.
2. The tool temporarily selects software mode, rechecks both devices and reads their association IDs twice. Only if all four readings agree does it provision the receiver and then the mouse. It checks each reply and reads back the new association ID on both devices. It tries to restore both modes even after an error.
3. When prompted, leave the receiver connected, unplug only the mouse cable, select 2.4 GHz, wake the mouse and press Enter. The tool briefly enters software mode again on the original receiver to check the new association, restores hardware mode and checks twice for the same mouse online without the cable. Test movement and buttons yourself.

On interruption or an unconfirmed result, reconnect the mouse by cable. Reconnect the receiver to clear temporary state and use Corsair’s wizard. Avoid repeated repairs. No original key is read or backed up. A failure after a write can leave the two devices with different settings even if the application reported an error.

## Evidence and limits

The roster checks use the one-peer layouts from the noCUE receiver simulations. They require a matching reported length, a complete serial and zero padding. The exact layout and availability of hardware-mode reads on a physical `1B66` are unverified. Unknown replies stop the operation. A lost reply during a handle open can leave the handle occupied until reconnection. The helper requests I/O cancellation after a one-second wait. [Windows driver cancellation](https://learn.microsoft.com/en-us/windows/win32/fileio/canceling-pending-i-o-operations) can take longer, so this is no guarantee of when the process will return.

The [ckb-next interoperability report](https://github.com/ckb-next/ckb-next/pull/952) describes a pairing operation tested on an IRONCLAW wireless mouse. Its [USB product definitions](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/usb.h#L167-L168) identify this model and receiver. Those results do not establish compatibility for this Windows tool or every firmware revision.

The helper uses Bragi v1 on vendor page `FF42`, command usage 1, interface 1, with 65-byte reports including the Windows report ID. Commands address only the two USB devices. The operating system generates fresh random material. The tool accepts no credentials, saves no keys and prints no packet or serial values. It cannot guarantee memory erasure or protect against a USB trace. A wireless confirmation checks receiver status. Test pointer events separately.
