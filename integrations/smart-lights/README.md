# Smart lights for noCUE

This optional bridge follows the Windows app's lights switch, brightness and active scenes. It runs in a terminal on the same PC. Nothing starts automatically. Use Python 3.11 or later with its standard library. There are no packages to install.

| Device | What you can map | Local connection |
| --- | --- | --- |
| [Philips Hue Bridge with API v2](https://developers.meethue.com/new-hue-api/) | A colour or saved scene for a room or zone | HTTPS on port 443 |
| [Nanoleaf Light Panels OpenAPI](https://nanoleaf.atlassian.net/wiki/spaces/nlapid/pages/2789310530/Nanoleaf%2BLight%2BPanels%2BOpen%2BAPI%2BDocumentation) | A colour or effect saved on the controller | HTTP on port 16021 |
| [Govee lights with LAN Control](https://app-h5.govee.com/user-manual/wlan-guide) | A colour for the whole light | UDP to port 4003 |
| [OpenRGB SDK](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Documentation/OpenRGBSDK.md) | A colour per supported third-party PC controller, including selected ASUS, MSI and Gigabyte models | TCP to 127.0.0.1 on port 6742 |

Use a trusted PC and LAN. The bridge sends directly to the addresses you supply. It never scans, opens a listener, follows redirects or calls a cloud API. Nanoleaf sends its token over unencrypted HTTP. Govee LAN commands are unauthenticated. Keep these ports private.

## Try it without changing a light

Open PowerShell in this folder. Make a local copy of [example.json](example.json) for LAN lights or use [pc-example.json](pc-example.json) for PC controllers. Check it offline.

```powershell
Copy-Item .\example.json .\lights.json
python -B bridge.py check lights.json
```

In noCUE, enable **Settings → Local connections → Dashboard and API** for this session. Other programs and users on this PC can then read and change settings without a password. Keep the app running and never forward port 6744. The demo has no API. See [Local connections](../../docs/INTEGRATIONS.md).

Find your noCUE scene IDs and preview the targets. Preview reads only noCUE and needs no device keys.

```powershell
(Invoke-RestMethod http://127.0.0.1:6744/api/scenes) | Format-Table id,name,active
python -B bridge.py preview lights.json
```

## ASUS, MSI, Gigabyte and other PC lighting

This output uses a separate [OpenRGB SDK server](https://openrgb.org/sdk.html) with protocol 4 or newer. OpenRGB handles the hardware. Check [support for your model](https://openrgb.org/releases) and whether it offers per-LED **Direct** mode. Support varies even within a product family. The bridge uses the same published interface for all brands and needs no vendor DLLs.

1. In your existing OpenRGB setup, restrict detection and control to devices that noCUE and other software do not manage. Avoid concurrent access to the same hardware. Select **Direct** on the third-party controller. The bridge cannot change modes, resize zones or save a hardware profile.
2. Configure OpenRGB's SDK server for **127.0.0.1:6742** on a trusted PC. Keep it private. The protocol has no password. The noCUE **Dashboard and API** listener supplies scene and brightness data on 6744. You can leave noCUE's own **OpenRGB** listener on 6743 off.
3. Run `python -B bridge.py list openrgb`. This reads controller descriptions without sending lighting updates. No IP, key or noCUE connection is needed for the listing.
4. Copy [pc-example.json](pc-example.json) to a private settings file. Delete unused entries. For each controller marked `"ready": true`, copy its exact `vendor`, `name` and `leds` into the corresponding entry. Sample names and counts are placeholders. Leave out the `ready` field. LAN and PC entries can share a file.

```powershell
Copy-Item .\pc-example.json .\pc-lights.json
# Edit pc-lights.json with the values from the listing.
python -B bridge.py check pc-lights.json
python -B bridge.py preview pc-lights.json
```

Preview shows the configured `colour` and the brightness-adjusted `output` without contacting OpenRGB. The [run commands below](#map-scenes-and-start) send that output to every LED on each selected controller. Black leaves the LEDs dark. Stopping the bridge does not restore a previous colour or mode.

The bridge matches vendor and name exactly and checks the LED count. Identical names from the same vendor, known Corsair and noCUE controllers, modes with automatic saves and devices outside 1–4,096 LEDs are ineligible. Discovery is limited to 128 controllers, 512 KiB per description and 8 MiB of replies per poll. The bridge checks each selected controller again before sending. SDK v4 still uses mutable indices, so stop the bridge before rescanning or changing devices. List controllers again after a change. A TCP send cannot confirm the physical result.

## LAN lights

Find each IP in your router or device app. Reserve the address so it stays with that device. Use a private IPv4 address in 10.x.x.x, 172.16.x.x through 172.31.x.x or 192.168.x.x with a final number from 1 to 254. **Replace the sample IPs before pairing or running.**

### Philips Hue

Use your Hue **bridge** IP. Check that it is your bridge before trusting the displayed SHA-256 certificate fingerprint. You establish trust on this first connection. Press the link button and type `pair` at the prompt. Later connections check that fingerprint before sending the application key.

```powershell
python -B bridge.py pair hue 192.168.1.21
python -B bridge.py list hue 192.168.1.21
```

Copy the desired `group` UUID from the listing into the Hue entry. It identifies the grouped lights of a room or zone. For a saved scene, use a scene UUID listed under the same group. Give each group its own entry and avoid overlapping rooms and zones. A scene recall uses the scene's own light selection and requests the current brightness. A colour or off command affects the whole group. See the [Hue v2 reference](https://developers.meethue.com/develop/hue-api-v2/api-reference/).

### Nanoleaf

For Light Panels, Shapes, Canvas or Lines, hold the controller power button for 5–7 seconds until its LED flashes. Run the first command within 30 seconds. For other models check [Nanoleaf's pairing guide](https://support.nanoleaf.me/hc/en-us/articles/41108368751892-API-Authentication-Security). Your controller must support the Light Panels API.

```powershell
python -B bridge.py pair nanoleaf 192.168.1.22
python -B bridge.py list nanoleaf 192.168.1.22
```

Copy the exact effect name from the list. Static colours need a controller with hue and saturation support.

### Govee

Enable **LAN Control** for a supported Wi-Fi light in Govee Home. Enter its IP in the configuration. No pairing or key is needed. Govee's documented LAN commands support power, brightness and colour. This bridge does not send proprietary scene codes.

## Map scenes and start

Edit `lights.json` and delete entries you do not use. Here is a complete setup for one Govee light.

```json
{
  "devices": [
    {
      "type": "govee",
      "ip": "192.168.1.23",
      "default": "#FFE1BA",
      "scenes": {
        "night": "#000000",
        "gaming": "#2277FF"
      }
    }
  ]
}
```

- Replace `night` and `gaming` with exact noCUE scene IDs. If several are active, the **first matching entry in each device's file order** wins. The API gives active flags only. Use `"scenes": {}` to follow power and brightness with just the default.
- Set `default` for when no mapping matches. Defaults and mappings accept `"#RRGGBB"`. Hue and Nanoleaf also accept `{"scene": "…"}` with a Hue scene UUID or a Nanoleaf effect name. See the [three-device example](example.json).
- A disabled lights switch, brightness 0 or `#000000` sends black to OpenRGB or turns a LAN light off. Other colours use the saved brightness from 1 to 100. Hue uses CIE xy, Nanoleaf uses hue and saturation, and Govee receives RGB values. OpenRGB scales each RGB channel by the brightness percentage. Colours can differ between devices.
- The bridge reads `GET http://127.0.0.1:6744/api/state` and never writes to noCUE. Its controls show the saved lighting settings. Scene-specific lighting overrides, animations, per-LED colours and OpenRGB frames are unavailable in that response.
- The file accepts 1–16 devices and up to 50 mappings per device. Keep credentials out of it. Check and preview after editing.

```powershell
python -B bridge.py check lights.json
python -B bridge.py preview lights.json
```

**Both commands below change real lights.** Use `--once` for one update without retries. Without it, the bridge sends the initial state, then waits two seconds between polls and sends only changed targets. Press **Ctrl+C** to stop. Lights keep their last state.

```powershell
python -B bridge.py run lights.json --once
python -B bridge.py run lights.json
```

## Troubleshooting and keys

- If noCUE is unavailable, a snapshot is invalid or the app returns HTTP 503, the bridge skips that poll and exits after three consecutive failed reads. Reconnect the service and enable Dashboard and API again.
- A failed device gets at most three attempts per target, each on a fresh poll. Check the connection, pairing or controller listing, then restart or change the target to retry. LAN connections have a two-second socket timeout. OpenRGB allows three seconds for discovery and three seconds per update. A broken SDK connection skips remaining PC writes on that poll. LAN updates continue. Devices update in sequence, so an unavailable device can delay the others.
- Govee uses unicast UDP without delivery confirmation. A successful send cannot tell you whether the light applied the change. Restart to resend the current state or reload the file.
- Pairing stores a plaintext key in your user profile under `%LOCALAPPDATA%\noCUE\smart-lights` on Windows or `~/noCUE/smart-lights` otherwise. Files use the device type and IP, for example `hue-192.168.1.21.json`. Keep this directory private. Never share these files or add them to source control.
- Pairing refuses to overwrite a key. If a certificate changes or an address moves, verify the device first. To pair again, move the old key file to private storage and repeat pairing. Removing a file only removes the local copy. Revoke unwanted access on the device as well.

## Offline tests

From this folder, run `python -B -m unittest -v`. Tests use in-memory HTTP and fragmented OpenRGB SDK replies, simulated certificates and mocked UDP. They check exact Direct frames, selection, changed and ambiguous controllers, malformed packets, timeouts, deduplication and retry isolation. No physical lights, actual pairing or live noCUE or OpenRGB session were used for verification.
