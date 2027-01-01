# Command line and MCP

The 0.3.0 preview includes `nocuectl.exe` beside the Windows app. It uses the local noCUE service directly. The tray app and dashboard can stay closed. Use matching builds of the command line, desktop and service. Version 0.2.2 uses an older pipe protocol.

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
| `sensors` | Sensor key, name, kind and value. Temperatures use °C. A missing reading is null. |
| `devices` | Names, device kinds, reported versions, lighting zone counts and read-only firmware handoff status |
| `alerts` | Active warnings and critical alerts |
| `controls` | Base settings and available profile and effect IDs |
| `scenes` | Scene names, IDs and active flags |
| `history` | Minimum, maximum, mean and sample count for coolant, CPU and GPU during this process |

A single CLI run normally captures one sample. A persistent MCP process keeps up to five minutes and 300 samples per temperature in memory from its first read. The history resets on disconnect. Samples over five seconds old cannot satisfy a current reading. For a longer record, use **Settings → Sensor history → Record to CSV** in the app.

## Firmware checks

Run `nocuectl firmware` for the same `firmwareCheck` object returned by `devices` and `nocue_devices`. It shows matching USB candidates, a pending pause and the version from before the pause. If a pause needs attention, open **Devices** in the Windows app. The object omits serial numbers, USB paths and detailed service errors.

Use `nocuectl firmware 2B0D` or `nocuectl firmware 1BAC 1.6.26` to look up a four-digit Corsair product ID offline without contacting the service. The optional version must use three decimal fields. The [historical records](FIRMWARE.md) cover three mice. A match cannot determine current update availability, so `updateAvailable` stays null. Neither the CLI nor MCP can start an update or change a firmware pause.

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
