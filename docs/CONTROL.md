# Command line and MCP

The 0.7.0 preview includes `nocuectl.exe` beside the Windows app. It uses the local noCUE service directly. The tray app and dashboard can stay closed. Use matching builds of the command line, desktop and service. Version 0.7.0 uses pipe protocol 4. Update the app, CLI, service and Fan Control plugin together. See the [extended control reference](../crates/ctl/README.md) for examples.

## Share or replay one device

Copy `nocuectl --json community` output into the [offline reviewer](../integrations/community/index.html). The selection list stays local. Export just one device after reviewing its readings and marking outcomes. Use `nocuectl replay FILE channels` to read a report without a service. These commands are separate from MCP. See [format, privacy and simulation](../integrations/community/README.md).

## Try a read

From PowerShell in the installation directory, use `--demo` to see simulated results without contacting any service.

```powershell
.\nocuectl.exe --demo status
.\nocuectl.exe --demo --json sensors | ConvertFrom-Json
```

Remove `--demo` for the installed service. Run `--help` to list commands. Output is JSON. The `--json` switch puts it on one line. Errors go to standard error and set a nonzero exit status.

| Command | What to look for |
| --- | --- |
| `status` | Cooling mode, active profile, coolant, critical threshold, motor readings and alerts |
| `diagnose` | An explanation of the service’s cooling mode together with the measurements and active scenes |
| `channels` | Fan and pump RPM, duty, target, assigned group and controlling sensor |
| `groups` | Radiator and case fans in mounting order, configured and spinning counts, plus the number of ungrouped fan addresses |
| `firmware` | Live firmware handoff status or an offline model lookup. |
| `sensors` | Sensor key, name, kind and value. Temperatures use °C. A missing reading is null. |
| `devices` | Names, device kinds, reported versions, lighting zone counts and read-only firmware handoff status |
| `pairing` | Receiver connections, paired slots and wireless links where the service can read them |
| `alerts` | Active warnings and critical alerts |
| `controls` | Base settings and available profile and effect IDs |
| `profiles` | Base cooling rules, including RPM targets and curve points |
| `settings` | Temperature units, critical coolant threshold and lighting settings |
| `lcd` | Default LCD settings and sensor keys |
| `zones` | Lighting zones, effects and opaque control IDs |
| `scenes` | Scene names, IDs and active flags |
| `history` | Minimum, maximum, mean and sample count for coolant, CPU and GPU during this process |

A single CLI run normally captures one sample. A persistent MCP process keeps up to five minutes and 300 samples per temperature in memory from its first read. The history resets on disconnect. Samples over five seconds old cannot satisfy a current reading. For a longer record, use **Settings → Sensor history → Record to CSV** in the app.

## Fan groups

Run `nocuectl --demo groups` to see a radiator and a case group with three simulated fans each. The MCP equivalent is `nocue_groups` with no arguments. The report uses the saved order and counts only fan channels. Positions start at 1 within each group.

| Reading | Meaning |
| --- | --- |
| `spinning` | The channel reports positive RPM. |
| `stopped` | The channel reports zero RPM. This can be intentional. Check the target and active alerts. |
| `unknown` | The channel exists but has no RPM reading. |
| `missing` | No live channel matches the saved fan. Check the controller connection and group assignment. |
| `ambiguous` | Multiple channels claim one saved fan. The report leaves its measurements empty. |

## Wireless pairing

Open **Devices → Pairing guide** or try these commands. The first reads simulated receiver slots. The other two look up instructions offline using the four-digit USB product ID of each device **on its cable**.

```powershell
.\nocuectl.exe --demo pairing
.\nocuectl.exe pairing bluetooth 1B98
.\nocuectl.exe pairing 1B6E 1B98 0A69
```

For Bluetooth, select a model, put only the intended device in pairing mode and choose **Scan**. Select the nearby device, verify the name and check any code in the [Windows pairing prompt](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/pair-devices). A name can be imitated. Resolve any firmware pause before scanning. Only the desktop app can request Bluetooth pairing.

The MCP tool `nocue_pairing` takes `{}` for live readings or `{"mode":"bluetooth","pids":["1B98"]}` for offline instructions. A `hold` result means the selected combination needs checking. CLI and MCP are read-only for pairing.

For K70 CORE TKL WIRELESS `2B02`, VANGUARD 96 WIRELESS `2B0F` or VANGUARD AIR 99 `2B21`, select **Start watch** in the Pairing guide or run `nocuectl pairing watch 2B02` with the matching cable ID. Leave just the original adapter connected and select 2.4 GHz on the unplugged keyboard. Wait for the prompt before holding **Fn + Delete** for two seconds. The [live watch](../crates/ctl/README.md) needs two stable readings before it starts. It then allows two minutes for a new pairing and a fresh online confirmation. **Stop watch** ends observation. It cannot undo pairing. Test typing wirelessly afterwards.

In `nocuectl --json pairing`, each reported slot’s `association` can be `observed` for a new or changed occupant, `confirmed` once a fresh list shows the same peer online, or `null` without that evidence. A confirmed device can later sleep. Read `connected` separately. Losing the roster or reopening the receiver clears the comparison. The [report](../crates/ctl/README.md) omits private radio identifiers. The desktop app, service, CLI and MCP server leave SLIPSTREAM credentials unchanged.

For K65 PLUS WIRELESS `2B10`, `2B11` or `2B23`, [the adapter goes in after the shortcut](../integrations/firmware/README.md#pair-a-wireless-device). The live watch would lose its starting comparison.

For a broken link between the original IRONCLAW RGB WIRELESS `1B4C` and receiver `1B66`, there is a separate [experimental Windows repair tool](../integrations/slipstream/README.md). It requires matching existing identities, a single stored mouse and typed confirmation. An interruption can require vendor recovery.

## Firmware checks

Run `nocuectl firmware` or call `nocue_firmware` with no arguments for the same `firmwareCheck` object returned by `devices` and `nocue_devices`. It shows matching USB candidates, a pending pause and the version from before the pause. If a pause needs attention, open **Devices** in the Windows app. The object omits serial numbers, USB paths and detailed service errors.

Use `nocuectl firmware 2B0D` or `nocuectl firmware 1BAC 1.6.26` to look up a four-digit Corsair product ID offline without contacting the service. The same offline lookup works in `nocue_firmware` with `{"pid":"1BAC","version":"1.6.26"}`. The optional version must use three decimal fields. The [historical records](FIRMWARE.md) cover three mice. A match cannot determine current update availability, so `updateAvailable` stays null. Neither the CLI nor MCP can start an update or change a firmware pause.

## Connect an MCP client

Choose the **stdio** transport. For clients that use an `mcpServers` object, merge this entry into the existing configuration. Adjust the executable path if necessary.

```json
{
  "mcpServers": {
    "nocue": {
      "command": "C:\\Program Files\\noCUE\\nocuectl.exe",
      "args": ["mcp"]
    }
  }
}
```

For a simulated session, set `args` to `["--demo", "mcp"]`. The executable reads one JSON-RPC message per line on standard input. It writes protocol replies to standard output and opens no network port. It supports versioned initialization and stateless discovery. See [MCP transports](https://modelcontextprotocol.io/specification/latest/basic/transports) and [versioning](https://modelcontextprotocol.io/specification/latest/basic/versioning).

**Read-only by default.** Each command above has a corresponding tool with the prefix `nocue_`. Try “Use noCUE to compare my radiator and case fan speeds and explain any active alerts.” Device names, profile and scene names, group labels, alerts and readings can be visible to the client and its AI provider. Treat text from devices as data. Review what your client forwards or saves.

## Make a change

Direct CLI commands take effect immediately. Use the exact IDs from `controls` and `scenes`. These examples use demo mode so you can try the syntax. Each demo process starts fresh.

```powershell
.\nocuectl.exe --demo set brightness 65
.\nocuectl.exe --demo set lights on
.\nocuectl.exe --demo clear-scene
```

To offer changes through MCP, use `["mcp", "--allow-control"]`. Each request still needs a separate **Yes** in a Windows dialog on the interactive desktop. The default answer is **No**. A cancelled request, a disconnected client, a stale service or settings changed during review invalidate a pending approval.

| CLI | MCP tool | Arguments |
| --- | --- | --- |
| `set brightness 65` | `nocue_set_brightness` | `{"percent":65}` from 0 to 100 |
| `set lights on` or `off` | `nocue_set_lights` | `{"enabled":true}` or `false` |
| `set profile ID` | `nocue_set_profile` | `{"id":"…"}` |
| `set effect ID` | `nocue_set_effect` | `{"id":"…"}` |
| `set scene ID` | `nocue_set_scene` | `{"id":"…"}` |
| `clear-scene` | `nocue_clear_scene` | `{}` |

A scene can override cooling, lighting, the display, device settings and button assignments. Clearing the manual selection lets automatic triggers decide. Selecting an effect loads its default colours and speed. No tool accepts arbitrary duties, key presses, firmware, shell commands or service messages.

## Test against the simulated service

From a Windows development checkout, run the following. The test creates a private simulator directory, starts the fake PC and connects to a unique test pipe. Only debug builds accept the simulator switch.

```powershell
cargo build --locked -p fake-pc -p nocuectl
python -B tools/test_control.py
```
