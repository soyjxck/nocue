# Local connections

Version 0.2.2 introduced the dashboard, HTTP API, metrics and OpenRGB. The 0.3.0 preview added the lighting studio, [command line and MCP](CONTROL.md), and an [offline guide](../integrations/index.html). Use **Settings → Local connections → Open guide** in the installed app.

Enable the dashboard and OpenRGB separately under **Settings → Local connections**. Keep the app in the tray while you use them. Quitting turns both off. Neither listener runs at startup or in the demo. The CLI and MCP use the service directly with both listeners off.

Both listeners bind to the IPv4 loopback address. They have **no password**. Other programs and other signed-in users on this PC can use them while they are on. Only enable them on a PC you trust. Keep them off public networks and do not forward the ports. Hardware access stays with the service.

## Dashboard and XENEON EDGE

1. Enable **Dashboard and API** and open [the dashboard](http://127.0.0.1:6744/) on the same PC. Use the numeric address shown here, including the port.
2. Choose **System**, **Cooling**, **Performance** or **Custom**. In Custom, choose the reading for each of six tiles. The browser remembers the choices and temperature unit. Graphs cover the last 60 samples while the dashboard is open.
3. On XENEON EDGE, move the browser to the extended display and choose **Full screen**. At a wide aspect ratio the tiles form one row. **Follow XENEON EDGE** uses the preset selected under **Devices** when available, otherwise System. The screen works as a Windows monitor. noCUE does not change its panel settings.
4. **Controls and readings** shows pumps, fans, devices, all sensors, the base cooling profile and lighting settings. Choose a scene at the top. An active scene can override the base profile or lighting. A zone with its own effect keeps that effect.

The page includes an app manifest for browsers that offer installation. All assets are local. The dashboard needs the Windows app running and a live service connection. After five seconds without a fresh report the API stops serving old readings. A missing value displays as a dash. A stopped fan can legitimately report zero.

## Lighting studio

1. Enable **Dashboard and API** and open the [lighting studio](http://127.0.0.1:6744/studio). Drag the numbered zones over the canvas, then choose a strip, grid or ring. Match the LED order, position, size and rotation to your setup.
2. Combine up to eight layers. The top layer appears in front. Adjust opacity and blending. The browser remembers the layout and layers locally.
3. For ambient or audio effects, select **Choose source**. Grant access only to the tab, window or display you want to sample. Audio availability depends on the browser and source. Analysis happens locally. Only the resulting LED colours go to noCUE.
4. Choose **Start live lighting**. Global brightness and the lighting switch still apply. Use one live lighting source at a time. Stopping the stream lets the service resume saved effects after about three seconds. End sharing in the browser when finished.

## HTTP and metrics

Use HTTP/1.1 with host `127.0.0.1:6744`. Requests are bounded and each response closes the connection. The dashboard and API share one port. There is no cross-origin browser access. This API uses noCUE's own data model. Existing OpenLinkHub scripts need different endpoints.

| Method and path | Response or action |
| --- | --- |
| `GET /api/state` | Live state, effective profile, EDGE preset and settings. Request the profile catalogue separately. |
| `GET /api/profiles` | Cooling profile catalogue with rule details |
| `GET /api/settings` | Temperature units, cooling threshold and lighting settings |
| `GET /api/lcd` | Default display settings and sensor keys |
| `GET /api/zones` | Lighting zones and opaque IDs |
| `GET /api/devices` | Device names, roles, firmware, connectivity and zone counts |
| `GET /api/channels` | Fan and pump RPM, duty and target percentages |
| `GET /api/sensors` | Sensor key, name, kind and numeric value or null. Temperature is in °C. Device-qualified keys are opaque. |
| `GET /api/alerts` | Severity and alert message |
| `GET /api/scenes` | Scene IDs, names and active flags |
| `GET /api/controls` | Available profiles and effects, base profile, lights, effect and brightness |
| `GET /metrics` | Prometheus text exposition of cooling status, alerts, device counts, up to 128 channels and 512 sensor slots. Slots may change after a reconnect. |
| `POST /api/scene` | Choose a saved scene by ID or send `{"id":null}` to clear the manual selection |
| `POST /api/control` | Change one setting. See the [request table](../crates/ctl/README.md#make-one-change) for lighting, units and LCD controls. |
| `POST /api/zone` | Identify, set an effect or restore inheritance with `X-noCUE: zone` |
| `GET /api/studio` | Eligible zone IDs, display names, LED counts, lights and brightness |
| `POST /api/studio` | Send temporary colours to one or more complete zones |

For a scene or control change, send JSON with `Content-Length` of 1 to 512 bytes, `Content-Type: application/json`, `Origin: http://127.0.0.1:6744` and `X-noCUE: control` or `X-noCUE: scene` matching the endpoint. The headers prevent accidental browser writes. They do not authenticate a local program. Use a listed profile or effect ID, a Boolean for lights and an integer from 0 to 100 for brightness. Selecting a different effect loads its usual colours and speed. No route accepts device reports, keystrokes, files or arbitrary fan duties.

Studio uses the same origin, type and length headers with `X-noCUE: studio` and a 128 KiB limit. For a two-LED zone the body looks like `{"zones":[{"id":"<zone ID>","rgb":"ff00000000ff"}]}`. Use the exact ID from the latest layout and six hex digits per LED without a prefix. A frame can contain 1–64 unique zones, up to 4,096 LEDs per zone and 16,384 in total. noCUE validates the whole frame before submitting zones individually. A service error can interrupt delivery. Refresh the layout after reconnecting.

```powershell
$base = 'http://127.0.0.1:6744'
Invoke-RestMethod "$base/api/sensors"
Invoke-RestMethod "$base/api/controls"
# This saves a new default lighting brightness.
Invoke-RestMethod "$base/api/control" -Method Post -ContentType 'application/json' -Headers @{
    Origin = $base
    'X-noCUE' = 'control'
} -Body '{"brightness":65}'
```

For Prometheus, add the target `127.0.0.1:6744` with the usual `/metrics` path. Metrics use ratios for percentages and hertz for clocks. They omit unavailable and non-finite values. For a local spreadsheet instead, enable **Settings → Sensor history → Record to CSV**. This records up to 200 current readings every five seconds in **Documents → noCUE** and resumes at app startup until switched off.

## OpenRGB

Enable **OpenRGB** and connect up to four local OpenRGB SDK clients to `127.0.0.1:6743`. If a separate SDK server is using that port, noCUE will report the conflict. Choose noCUE's Direct controllers in the client. Each connected lighting zone becomes a linear controller. Protocol v5 clients can refresh the device list after a hardware change, use Static with brightness, or select Saved to return control to the app. Older clients must reconnect after adding or removing devices. The bridge accepts complete zone colours and individual LED updates. It does not expose firmware, stored effects, resizing or plugin execution.

A game and an editor can drive different zones simultaneously. The first client to send colours to a zone owns it until that client selects **Saved**, disconnects or resets its list after a hardware change. Discovery alone does not reserve a zone. Frames from another client for a busy zone are dropped. Send fresh colours after the previous client releases it.

The bridge caps a controller at 4,096 LEDs and a connection at 256 zones. The saved brightness and global lights switch still apply. Live colours stay in memory. The service returns to the saved effect within about three seconds of the last update or keepalive, including after an unexpected exit. Identify flashes still take priority.

## Companion tools

Version 0.4.0 has shortcuts under **Settings → Audio and onboard profiles**. **Edit EQ** and **Edit profiles** open local editors. **Open noCUE Audio** starts the playback menu. These tools work without the dashboard or OpenRGB server. The demo keeps the shortcuts disabled.

| Guide | What you need |
| --- | --- |
| [Home Assistant](../integrations/home-assistant/README.md) | Custom integration, read-only by default. Its runtime needs a route to the Windows loopback API. |
| [Stream Deck](../integrations/stream-deck/README.md) | Windows Stream Deck 7.1 or newer, manual plugin setup and the dashboard API |
| [Hue, Nanoleaf and Govee](../integrations/smart-lights/README.md) | Python bridge and configured lights on your network. Protect your local bridge settings and pairing keys. |
| [Fan Control](../integrations/fan-control/README.md) | Edit supplemental case fan curves offline. Fan Control maps the plugin’s temperature and duty requests to motherboard outputs. |
| [AIMB-788 system fan](../integrations/board-pwm/README.md) | Build the read-only inspector with Advantech’s Windows SDK to list fan labels and speeds, compare four headers and check system fan settings. |
| [Game SDK](../integrations/game-sdk/README.md) | C++17 game source and the OpenRGB listener. The adapter covers selected iCUE calls in rebuildable games and authorised extensions. |
| [Keyboard editor](../integrations/keyboard/README.md) | Edit shortcuts, timed macros and app-specific remaps. The [onboard editor](../integrations/keyboard/onboard.html) and Python tool can change names and static colours on 13 keyboard IDs and seven mouse IDs. Four red-only keyboard IDs offer brightness per key. The mice also support DPI, lift distance and angle snapping. |
| [Headset audio](../integrations/audio/README.md) | Compare EQ settings and export to CamillaDSP or Equalizer APO. **noCUE Audio** offers persistent presets through Equalizer APO, temporary driver EQ on supported stereo devices and two-output routing. Use `nocue-eq` for stereo WAV files and PCM streams. |
| [NEXUS, EDGE and ELITE LCD](../integrations/displays/README.md) | Design display layouts or prepare a 480 × 480 ELITE LCD startup GIF. Writing that GIF to onboard memory requires iCUE. |
| [Profile migration](../integrations/migration/README.md) | Python, a trusted noCUE backup and an exported XML software profile. Supply iCUE cooling XML separately to compare curves with saved noCUE profiles. |
| [Firmware, recovery and pairing](../integrations/firmware/README.md) | Use **Devices** for Bluetooth pairing, live checks for three SLIPSTREAM keyboard shortcuts or a firmware handoff. Windows can audit three firmware packages and prepare and verify one SABRE PRO CS upgrade. Installing that package requires Linux with fwupd. |
| [IRONCLAW link repair](../integrations/slipstream/README.md) | Experimental Windows utility for an existing `1B4C` mouse and `1B66` receiver pair only. Start with the check. Partial writes can require vendor recovery. |

Protocol tests use simulated devices and in-memory traffic. Physical displays, live companion apps and browser capture on a real setup remain unverified.
