# PSU fan curves

Open [the editor](index.html) in a recent browser. It works offline with simulated readings. It never opens a device, contacts a service or changes a hardware setting.

**Prefer automatic PSU control.** A real manual request can remain in effect after a crash, disconnect or stop. Keep essential cooling independent. The curves here are examples, and a model name cannot establish compatibility.

## Try a curve

1. Start with `30:40,45:70,60:100`. Edit the points or paste curve text. **Add point** splits the widest temperature gap. Removing the last point brings the previous one to 100%.
2. Move the VRM and PSU case sliders or type readings. The hotter probe sets the target. For example, 40 °C calls for 60%. If one probe disappears, the PSU target disappears and the case fan request goes to 100%.
3. Select **Copy curve** and paste into **Devices → Power supply fan → Fan curve** or **Fan curve preview** in noCUE. If your browser blocks copying, press Ctrl+C on the selected text. Save in noCUE to see **Sensors → Fan curve target**. Leave the field empty to remove the curve. Saving never starts boost.

Use 2–8 points in strictly increasing whole degrees from 1 to 125 °C. Duty is a whole percentage from 30 to 100, level or rising, ending at 100%. Spaces are allowed around separators. The text limit is 80 characters. Between points, noCUE rounds up after interpolation. Outside the curve it uses the nearest endpoint. Valid readings span 1–150 °C for the VRM and 1–125 °C for the PSU case.

## Test a boost

**Reset readings** selects a simulated RM1000i in automatic mode. Choose **Already manual** to model a supply with a confirmed 50% request. Select **Start simulation** for the initial read-only check. With the example curve and 40 °C VRM, **Next poll** raises the simulated request to 60%. Lower both temperatures and advance again. The target falls and the request stays at 60%. At 60 °C the request reaches 100% and tracking ends.

- Try a different second reading. On a proposed rise, the smaller of the two targets must justify the increase.
- Choose a test condition, then advance a poll to apply it. A missing probe, failed fan check, poll with less than 270 ms remaining or gap over five seconds ends tracking. An unconfirmed change leaves the request unknown. Enter a fresh simulated request to continue. A critical alert in Fan Control affects the case request independently.
- Time advances by button. The gap is simulated explicitly. Stopping keeps the last request. Editing the curve or changing the model, mode or existing request ends the session. A file cannot start a session.

The simulator assumes a unique device and matching product unless you choose the identity fault. Boost requires a confirmed whole manual request of 30–99%, positive RPM up to 10,000 and both probes. Eligible USB product IDs are `1C05–1C08`, `1C0A–1C0D`, `1C1E`, `1C1F`, `1C23` and `1C27`. Other listed HXi and RMi supplies and AXi bridges allow preview only. LINK supplies use a different protocol. This tool models decisions, without testing USB timing, physical spin-up, recovery or firmware.

## Reuse a setting

**Save curve** downloads `noCUE-PSU.json`. It contains a single noCUE device option, for example `{"psu.fanCurve":{"choice":"30:40,45:70,60:100"}}`. Reopen it here with **Open JSON**. It is a curve fragment for this editor. Use **Copy curve** for the desktop app, which accepts text in the device setting. Keep full `.nocue` backups separate.

**Open JSON** also accepts version 1 `FanControl.NoCue.json` profiles. It loads the PSU points and keeps the other profile settings for subsequent exports. **Keep settings from a profile** imports just the coolant curve, hold and fan minimum while preserving your current PSU curve. Both inputs accept files up to 4096 bytes.

## Automatic case airflow

Use the [Fan Control plugin guide](../fan-control/README.md) for prerequisites and installation. Use a supplemental case fan only on a header with verified automatic firmware recovery and a safe local baseline. Keep pumps, CPU coolers and radiator fans independent.

1. Check the dashed line and four exported points. Fan Control requires four points reaching 100% by 70 °C. Matching curves pass through unchanged. For other curves the editor tries combinations of the original and built-in temperatures plus range endpoints. It raises points as needed to cover the original line, then chooses the candidate with the smallest area under the line. This can request more airflow.
2. Choose **Save Fan Control profile**. The file uses built-in coolant, hold and fan minimum settings unless you imported a profile. Review it in the [case fan editor](../fan-control/index.html). Back up any existing profile. With Fan Control closed, place `FanControl.NoCue.json` beside `FanControl.NoCue.dll` in Plugins.
3. Use **noCUE PSU request** for PSU heat alone, or **noCUE automatic request** to follow the highest demand from detected sources. Use a Linear curve mapping 30 °C to 30% and 100 °C to 100%. Mix it with the local baseline using **Max**. Allow an immediate rise to full speed.

This preview shows one supply’s steady request before the plugin’s slowdown delay and local mix. The plugin uses the hottest monitored PSU, starts at full demand and requests 100% on a lost input or critical alert. A request is a target. The editor cannot measure airflow or confirm fan speed.

## Automated tests

From the checkout root with Node.js 22 or later, run `node --test integrations/psu/*.test.cjs`. The tests read the Rust validation, interpolation and boost examples, compare product IDs, exercise simulated page controls and pass exported profiles through the existing Fan Control editor. They need no browser, Rust build, device, plugin host or service.
