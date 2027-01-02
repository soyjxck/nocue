# noCUE controls

Use matching builds of the app, service and command line. Add `--demo` before a command to try it against a fresh simulated PC. Use `--json` for single-line JSON.

The [CLI and MCP guide](../../docs/CONTROL.md) covers setup. Run `nocuectl mcp` for 16 read-only tools. On Windows, `mcp --allow-control` adds 18 controls for 34 tools in total. Each change needs separate desktop approval. You can still ask for readings while the dialog is open. Wait for a decision before requesting another change. Cancelling the request or closing the client dismisses a pending dialog.

Check `readOnly` in `status` or `diagnose`. The Linux hardware monitor reports `true`. A successful CLI preference change then reports `saved: true` and `hardwareApplied: false`. The monitor cannot flash a zone with `identify`. Try controls on a simulated PC with `--demo`.

## Check fan groups and firmware

Version 0.5.1 adds two read-only tools.

- Run `nocuectl --demo groups` or call `nocue_groups` with no arguments. Each group lists fans in mounting order, with its configured and spinning counts. A missing channel is different from a reported zero RPM. The pump is excluded.
- Run `nocuectl firmware` or call `nocue_firmware` with no arguments to see the current firmware handoff status. Pass `{"pid":"1BAC","version":"1.6.26"}` to the MCP tool for the equivalent of `nocuectl firmware 1BAC 1.6.26`. This checks the offline record only. It cannot establish whether a newer version is available.

## Check wireless pairing

`nocuectl pairing` and the read-only MCP tool `nocue_pairing` return a `pairing` object. Without arguments, they read a fresh service snapshot. Supply one to three four-digit Corsair USB **cable** PIDs for offline instructions. Use the ID of each peripheral. A receiver ID alone cannot identify its peer. The CLI also offers a live watch for three keyboard shortcuts. The CLI and MCP never write to the receiver, open a browser, reserve an adapter or run a firmware update.

| CLI after `nocuectl` | Arguments for `nocue_pairing` | Result |
| --- | --- | --- |
| `pairing` | `{}` | Receiver links and paired slots when reported by the service |
| `pairing watch 2B02` | CLI only | Guide a keyboard shortcut and verify a new pairing as it happens |
| `pairing 2B02` | `{"pids":["2B02"]}` | Reconnect a K70 CORE TKL WIRELESS with its original adapter |
| `pairing receiver 2B10` | `{"mode":"receiver","pids":["2B10"]}` | K65 PLUS WIRELESS shortcut and when to insert the adapter |
| `pairing bluetooth 1B98` | `{"mode":"bluetooth","pids":["1B98"]}` | Pair a SABRE RGB PRO WIRELESS through the host's Bluetooth settings |
| `pairing 1B6E 1B98 0A69` | `{"pids":["1B6E","1B98","0A69"]}` | Check SLIPSTREAM Multipoint for a keyboard, mouse and headset |

**Reading the snapshot.** Try `nocuectl --demo pairing` to see a connected mouse and a sleeping keyboard. Each entry in `receivers` separates the USB receiver's connection from the wireless link. A readable list with `paired: false` is empty. An unreadable list reports `listReadable: false`. A missing reading is `null`. Some receivers report only `linkConnected`. A headset `mismatch` means the receiver found an unexpected product. In `slots`, a known peer can be paired while asleep. An unsupported peer has a vendor and product ID but no verified connection state. An unidentified active slot has no verified pairing. Radio IDs are diagnostic only. The report excludes raw sensor IDs, device paths and serials.

To check a **new SLIPSTREAM pairing**, run `nocuectl --json pairing` and look at `pairing.receivers[].slots[].association`. The service compares successive lists of paired devices from supported receivers.

| `association` | What the receiver reported |
| --- | --- |
| `"observed"` | A new or replacement device appeared in this slot. Wake it and check again. |
| `"confirmed"` | A fresh list showed the same device in the same slot while it was online. It can later sleep and show `connected: false`. |
| `null` | No reliable evidence of a new pairing for this slot. Existing pairings commonly show this. |

If the service loses the list or reopens the receiver, it starts over with a fresh list. The report excludes the private identifier used for the comparison. Both the CLI and MCP read the service snapshot without changing the pairing.

### Watch a keyboard pair

Use `nocuectl --json pairing watch 2B02` for a [K70 CORE TKL WIRELESS](https://www.corsair.com/us/en/explorer/gamer/keyboards/k70-core-tkl-wireless/). Substitute `2B0F` for a [VANGUARD 96 WIRELESS](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-96-wireless/) or `2B21` for a [VANGUARD AIR 99](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-air-99/).

1. Finish any firmware work, close competing device tools and keep a spare input device handy. Use the original adapter. A new pairing can replace an earlier link.
2. Start the command with the noCUE service running. Wait for the instructions. The watch needs two matching readings from a single compatible receiver, with an empty list or only a sleeping keyboard of the requested model.
3. Leave the adapter connected. Unplug the keyboard cable and switch to 2.4 GHz. If the keyboard reconnects, test typing and skip the shortcut. Otherwise, hold **Fn + Delete** for two seconds to start pairing on the keyboard. Keep it awake.
4. The watch waits up to two minutes for a new pairing and an online confirmation in the same slot. Test typing wirelessly afterwards. Ctrl+C stops the watch. It cannot undo a pairing.

Instructions and errors go to stderr. On success stdout contains a result like this.

```json
{"pairing":{"source":"watch","pid":"2B02","model":"K70 CORE TKL WIRELESS","slot":1,"association":"confirmed","connected":true}}
```

An existing link, another peer, a receiver change, a service interruption or a missed confirmation ends the watch without a success result. Check `nocuectl pairing` before trying again. A failed watch can mean the CLI missed a change. Other models keep their offline guides. For instance, K65 PLUS requires inserting the adapter during pairing, which interrupts continuous monitoring.

### Look up the offline steps

**Using the guide.** The offline result includes `devices`, an `action` and `steps` ending with Corsair links. The 36 reviewed cable IDs include 29 with Bluetooth steps and 18 eligible for the [reviewed Multipoint combinations](../../integrations/firmware/README.md#pair-a-wireless-device). The flags describe guide coverage. A `hold` action means stop and verify the selection. Bluetooth takes one device. Multipoint takes at most one of each kind and requires the headset's receiver when sharing with a headset. Keep the original adapters for recovery.

Resolve firmware pauses and updates first. Keep cooling active. Keep a spare input device ready. For receiver pairing with another utility, use a PC free of noCUE and competing device tools. For Bluetooth, close competing device tools and check any Windows prompts. Check the exact label and prompts before following any steps. The [K65 PLUS](https://www.corsair.com/us/en/explorer/gamer/keyboards/k65-plus-wireless/) and [K70 CORE TKL](https://www.corsair.com/us/en/explorer/gamer/keyboards/k70-core-tkl-wireless/) have different pairing sequences. The [VOID RGB ELITE Wireless receiver button](https://help.corsair.com/hc/en-us/articles/360025279392-How-to-Pair-the-VOID-RGB-PRO-VOID-RGB-ELITE-Wireless-Headset-and-Wireless-Receiver-Dongle) applies only to the indicated family. The [SABRE v3 PRO PureVector ULTRALIGHT](https://www.corsair.com/us/en/explorer/gamer/mice/sabre-v3-pro-purevector-ultralight/) needs Corsair's utility for receiver pairing. Stop at any update prompt.

## Inspect settings

Each command has an MCP tool named `nocue_` followed by its command name, with no arguments. For HTTP, use `GET /api/` followed by the same name. An individual HTTP resource returns its value directly. CLI and MCP return it under the matching field name.

| Command | What you get |
| --- | --- |
| `controls` | Base profile, lighting switch, brightness, effect and available IDs |
| `profiles` | Built-in and custom profiles, default pump and fan rules, selected base profile, group rule and override counts. Curves list °C and duty percentage. An RPM rule includes `targetRpm`. |
| `settings` | App temperature unit, critical coolant threshold in °C, effect colours, speed, direction, `hasSpeed` and `hasDirection` |
| `lcd` | Default LCD settings, public sensor keys and number of individually configured displays |
| `zones` | Connected lighting zones with opaque IDs, shapes, LED counts and base effects. A null `effect` uses `inherited`. |

The dashboard's `GET /api/state` includes these resources except the detailed profile catalogue. Open **Controls and readings → Compare cooling profiles** to load it. Scenes can override the base configuration. Check `status` in the CLI or `profile` in the state report for the effective profile.

## Make one change

For HTTP, follow the [loopback API requirements](../../docs/INTEGRATIONS.md#http-and-metrics). Send one JSON object to `POST /api/control` with `X-noCUE: control`, `Content-Type: application/json`, a byte length of 1–512 and `Origin: http://127.0.0.1:6744`. The Host header must be `127.0.0.1:6744`. The three zone operations instead use `POST /api/zone` and `X-noCUE: zone`. For a remote browser, use the [authenticated SSH tunnel guide](../../integrations/home-assistant/README.md#open-the-remote-dashboard-in-a-browser). Both computers must be trusted because anyone on either loopback can access the dashboard.

| CLI after `nocuectl` | MCP tool | MCP arguments | HTTP body |
| --- | --- | --- | --- |
| `set profile quiet` | `nocue_set_profile` | `{"id":"quiet"}` | `{"profile":"quiet"}` |
| `set color "#4CC2FF"` | `nocue_set_color` | `{"hex":"#4CC2FF"}` | `{"color":"#4CC2FF"}` |
| `set speed 40` | `nocue_set_speed` | `{"percent":40}` | `{"speed":40}` |
| `set reverse on` | `nocue_set_reverse` | `{"enabled":true}` | `{"reverse":true}` |
| `set fahrenheit off` | `nocue_set_fahrenheit` | `{"enabled":false}` | `{"fahrenheit":false}` |
| `set lcd on` | `nocue_set_lcd` | `{"enabled":true}` | `{"lcd":true}` |
| `set lcd-brightness 65` | `nocue_set_lcd_brightness` | `{"percent":65}` | `{"lcdBrightness":65}` |
| `set lcd-rotation 90` | `nocue_set_lcd_rotation` | `{"degrees":90}` | `{"lcdRotation":90}` |
| `set lcd-face clock` | `nocue_set_lcd_face` | `{"face":"clock"}` | `{"lcdFace":"clock"}` |
| `set lcd-clock24 on` | `nocue_set_lcd_clock24` | `{"enabled":true}` | `{"lcdClock24":true}` |
| `identify ID` | `nocue_identify` | `{"id":"ID"}` | `{"action":"identify","id":"ID"}` |
| `set zone ID gradient` | `nocue_set_zone` | `{"id":"ID","effect":"gradient"}` | `{"action":"set","id":"ID","effect":"gradient"}` |
| `clear-zone ID` | `nocue_clear_zone` | `{"id":"ID"}` | `{"action":"inherit","id":"ID"}` |

Use whole percentages from 0 to 100. Speed and reverse require an effect with the matching capability. Choosing a colour replaces the base effect with static lighting. Fahrenheit changes the app's setting. The dashboard keeps its own preference, and API temperatures stay in Celsius.

The LCD changes apply to screens using the default configuration. Rotation accepts 0, 90, 180 or 270 degrees clockwise. Choose `gauge`, `dual` or `clock`. Use the app for private pictures and individual screen settings.

Replace `ID` with a current ID from `zones`. Identify briefly flashes the chosen zone white. A different effect loads its default colours and speed. Clear removes only that zone's override. A request cannot supply a device path, cooler permission, firmware command or arbitrary fan rule.

## Temporary OpenRGB modes

Enable OpenRGB separately in the app. Connect one client on `127.0.0.1:6743`. [OpenRGB SDK](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Documentation/OpenRGBSDK.md) protocols 0–4 retain one Direct mode per zone. Clients negotiating protocol 5 can also select Static with one RGB colour and 0–100 brightness, or Saved to release that zone. The service resumes saved lighting about three seconds after its last live update. The global brightness and light switch still apply. No SDK mode saves, plug-in actions or uploaded profiles are accepted.

After a device is added or removed, v5 clients receive a device list notification (100). The bridge discards old streams and waits for the client to request the controller count (0) and each new controller description (1) before accepting colours for it. Reconnect if your client lacks this support.
