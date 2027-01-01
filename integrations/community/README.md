# Community hardware tests

Use these tools to share one device observation or reproduce a reported layout without the device. The reviewer runs locally in a browser. There is no automatic upload, account, telemetry service or background collection.

## Make a report

1. In **Settings → Help and about**, select **Copy readings**, then **Open reviewer**. Alternatively, open [the reviewer](index.html) and paste the complete output of `nocuectl --json community`. Use **Try a simulation** to explore without the service.
2. Select one device. Check its firmware, zone count and readings against the hardware you meant to report. If several devices look the same, skip the report until you can tell them apart.
3. When no product ID was available from the firmware checker, enter the four digits after `PID_` in the matching Corsair `VID_1B1C` hardware ID. Check the [USB list](../../docs/USB.md). A receiver and its paired peripheral can have different IDs. Record the connection you actually used.
4. Mark only results you observed. Leave untested items blank. These checks never require disabling cooling, changing firmware, resetting a pairing or writing a hardware profile.
5. Inspect the JSON and choose **Save one report**. Only share that single-device file if you decide to contribute to a [noCUE issue](https://github.com/soyjxck/nocue/issues). Keep the original clipboard contents private. Clear your clipboard history if needed.

The selection list contains current readings for connected devices. It excludes names, serial numbers, instance paths, private IDs, file paths, logs, macros, key contents and settings. Firmware is included only in numeric major.minor or major.minor.build form. A device problem is a yes/no flag. Layout, firmware and readings may still identify an unusual setup. The report is a single observation, never a recording of USB traffic.

## Compare and replay

Open up to 100 single-device reports in **Compare reports**. The table groups checks by PID, firmware, connection, noCUE version and evidence source. It keeps failures and partial results alongside passes. Counts cover submitted reports and cannot establish how many different people tested a device. Identical serialized reports count once in a batch.

| Evidence | Meaning |
| --- | --- |
| Simulated | The sample, demo or a debug simulation produced the readings. |
| Community | A report claims service readings with user-selected outcomes. The source and product ID may be edited. |
| Verified | A maintainer separately documented a physical check in the [compatibility guide](../../docs/COMPATIBILITY.md). Importing a file cannot grant this status or unlock controls. |

To inspect an individual file with the installed command line, run the following commands. Replace the sample filename with your own. The CLI does not connect to a service when replaying a file.

```powershell
.\nocuectl.exe replay .\nocue-simulation-0C32.json
.\nocuectl.exe replay .\nocue-simulation-0C32.json channels
.\nocuectl.exe replay .\nocue-simulation-0C32.json zones
```

Other views are `sensors` and `devices`. Reconstructed names and channel keys are generic. Missing readings stay missing. Replay reproduces the layout, RPM, duty, targets and selected temperature readings. It cannot model USB timing, firmware, thermal behavior or recovery.

## Test a client against an isolated pipe

In a debug source build, run `cargo build --locked -p fake-pc -p nocuectl`. The following starts a read-only simulation for up to 60 seconds. Type `quit` to end it earlier.

```powershell
$env:NOCUE_PIPE = 'noCUE.Fake.Replay1'
.\target\debug\fake-pc.exe --replay .\tools\fake-pc\tests\replay.json 60
```

In a second PowerShell session in the project folder, set the same environment variable and run `.\target\debug\nocuectl.exe --json --simulated status`. Settings in this simulation are defaults. Device edits are refused. This mode never starts a hardware driver. The automated check in `python -B tools/test_community.py` uses a unique pipe and verifies the full round trip.

## Format

The local selection list uses `noCUE observations 1` (up to 128 devices, 1 MiB). Only `noCUE report 1` files containing one device and at least one check are accepted for replay. Use UTF-8, up to 64 KiB. The reviewer and Rust reader validate the device fields, bounds, connection and allowed outcomes. Do not include additional fields. A file can contain only reported observations. It cannot specify actions or commands.
