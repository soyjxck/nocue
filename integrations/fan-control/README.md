# Use noCUE with motherboard case fans

This optional Windows plugin lets [Fan Control](https://getfancontrol.com/) raise case airflow when coolant or a power supply gets hotter, or follow the highest fan target in noCUE. Use the [offline curve editor](index.html) or the built-in curves. Fan Control applies the result to a supported motherboard PWM header. The noCUE service keeps its USB controllers. The PSU keeps its internal fan and protection settings.

**Use only for supplemental case airflow.** Keep the pump, CPU cooler, radiator fans and all essential cooling independent. Use a header only when its controller retains independent thermal protection and automatically returns to safe firmware control if software stops responding. Check the controller's documentation. If that behavior is unknown or it can hold the last duty indefinitely, leave the header under firmware control.

## Build and load

You need the installed noCUE Windows service with protocol 4, the Windows .NET 10 edition of Fan Control and the .NET 10 SDK to build. The noCUE installer includes the plugin source and editor. You install the plugin in Fan Control yourself. The dashboard and desktop window can stay closed. Demo and console mode do not provide a verified service.

1. Find `FanControl.Plugins.dll` beside the Fan Control executable. Copy the installed `integrations\fan-control` directory somewhere writable, or use this directory in the source checkout. From that directory, set the path in this PowerShell example to your own copy.

   ```powershell
   $api = 'D:\FanControl\FanControl.Plugins.dll'
   dotnet build FanControl.NoCue.csproj -c Release "-p:FanControlApi=$api"
   ```

2. With Fan Control closed, copy `bin\Release\net10.0-windows\FanControl.NoCue.dll` to its `Plugins` folder. The host supplies the [plugin interface](https://github.com/Rem0o/FanControl.Releases/wiki/Plugins). The build never copies that interface into the plugin output.
3. Ensure that other providers in Fan Control leave noCUE's Corsair USB controllers and supplies alone. Start Fan Control. Check that the relevant **hottest** reading matches the highest corresponding temperature in noCUE **Sensors** before assigning a curve. An unused input can show a fault value.

## Set up extra airflow

Each **request** is a percentage. Fan Control reads it through a virtual temperature input, so **60 °C means 60%** on these three inputs. Check the **hottest** readings for actual temperatures.

| Source | Built-in request |
| --- | --- |
| noCUE coolant request | 35% at 28 °C, 50% at 35 °C, 75% at 40 °C, 100% at 45 °C |
| noCUE PSU request | 35% at 32 °C, 50% at 45 °C, 75% at 58 °C, 100% at 70 °C |
| noCUE highest fan request | Highest fan target across all noCUE controllers with a 35% minimum. Pump targets, reported duty and measured RPM are excluded. |

For example, if three radiator fans request 55% and three case fans request 40%, the highest fan request settles at 55%. A pump target of 90% leaves that result unchanged. The request follows changes from profiles and individual fan overrides. It cannot distinguish where you mounted a fan.

1. Choose a motherboard case fan header already supported by Fan Control. Keep a safe independent baseline curve using local sensors. Keep a minimum that starts and sustains the fan. Leave fan stop off.
2. Add a **Linear** curve in percentage mode for each **request** you want to follow. Use only sources you have. Set the two endpoints to **30 °C → 30%** and **100 °C → 100%** (86 °F and 212 °F). This maps each percentage through unchanged.
3. Allow an immediate rise to full speed. Disable additional averaging, offsets, response delays, hysteresis or output caps that could suppress that response.
4. Create a **Mix Fan Curve** using **Max** of the baseline and the new curve or curves. Assign the mix to the header's **Curve** dropdown. This lets extra demand raise airflow while retaining the local baseline. See [Fan Control's curve and control guide](https://getfancontrol.com/docs/).
5. To stop using the plugin, turn off the header's control in Fan Control first and confirm that the controller has resumed its default behavior. Remove the curves and the plugin if desired. [Fan Control owns the control switch](https://github.com/Rem0o/FanControl.Releases/discussions/1267).

**If you already use the original temperature curves**, they still work with the same IDs. For a curve drawn directly in Fan Control, select **noCUE coolant curve** or **noCUE PSU curve** as its temperature source. Set a full-speed point appropriate to the source, always reaching 100% by the 100 °C fault signal. These inputs bypass the plugin's percentage curves and slowdown delay.

## Change the request curves

Open the [editor](index.html) and adjust four points for each temperature source. Temperatures increase, requests range from 30% to 100% and never decrease as the temperature rises. Both curves must end at 100%, by 45 °C for coolant and 70 °C for the PSU. The plugin rounds interpolated requests up to whole percentages. These are software limits for extra airflow. Choose settings for your equipment and keep its own protection active.

Every request starts at 100% and rises immediately with demand. Before a decrease of two or more percentage points the plugin waits five seconds by default, adjustable from 1 to 30. It then lowers demand at up to three percentage points per second. Each request has its own timer. The preview shows the steady target before these timing rules.

Choose **Save profile** and put `FanControl.NoCue.json` beside `FanControl.NoCue.dll` with Fan Control closed. The plugin loads it at startup. A missing file selects the built-in curves. A malformed, unreadable or oversized file (over 4096 bytes) makes all three requests show **invalid profile** and request 100%. Replace it with a valid file or remove it, then restart Fan Control.

## Readings and failure behavior

| Fan Control source | What it means |
| --- | --- |
| **noCUE hottest coolant** | Highest current device-qualified coolant reading, including supported CoolIT monitors. Each LINK hub already reports its hottest loop. |
| **noCUE hottest PSU** | Highest current VRM or case temperature across direct HXi, RMi and AXi supplies, plus the single temperatures from identified LINK HX1000i, HX1200i and HX1500i supplies. |
| **noCUE coolant curve (100 °C on fault)** | Control input for the coolant curve. Follows the hottest coolant when healthy. |
| **noCUE PSU curve (100 °C on fault)** | Control input for the PSU curve. Follows the hottest PSU reading when healthy. |

**A curve input showing 100 °C can be a request for full airflow.** Use the two **hottest** readings for actual temperatures. Each becomes unavailable if a contributing device disappears, a reading is invalid or either direct PSU probe is missing. The matching curve input goes to 100 °C. A noCUE failsafe, critical cooling state or critical alert drives both curve inputs to at least 100 °C. A hotter valid temperature stays higher. The plugin never offers a PSU tachometer for pairing with a case fan.

The matching percentage request goes straight to 100% if its input fails. A missing target, absent fan channel or controller outside normal operation sends the highest fan request to 100%. Critical alerts and cooling emergencies raise all three requests to 100%. The plugin remembers sources seen since it loaded, including across reconnects. A cooler remaining online cannot silently replace a missing hotter one. If you intentionally removed a device, refresh the plugin after confirming the remaining sources. A refresh starts discovery again. The plugin cannot identify a device that never reported, detect a sensor stuck at a credible temperature or confirm that a physical fan is turning.

On startup, an incompatible or blocked service, broken connection, malformed report or three seconds without fresh state, both measured values are unavailable and all five control inputs request full airflow. The timeout measures time since a complete service report. Sensor sampling, service expiry and Fan Control's update interval are separate. A new complete report restores eligible readings. Closing the plugin cancels the reader and withdraws all seven values.

Windows leaves [Win32_Fan.SetSpeed unimplemented](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-fan). The [plugin API](https://github.com/Rem0o/FanControl.Releases/wiki/Plugins) gives this sensor provider no way to reset another provider's header. A sensor fault leaves the fan under Fan Control. If Fan Control itself hangs or exits, only the controller can guarantee recovery. The plugin cannot confirm a duty, restart a stopped fan or guarantee firmware handback.

## Native motherboard control

noCUE leaves motherboard PWM writes to Fan Control or the firmware. The [Windows cooling interface](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/thermal-management-implementation) connects the operating system to kernel drivers. It provides no service command for setting the duty of an individual case fan. [OpenLinkHub's motherboard setup](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/docs/motherboard-pwm.md) uses Linux hardware monitoring drivers and board-specific header mappings.

For direct control on Windows, a board needs a verified mapping to the specific case header and a documented way to confirm the requested duty and the return to automatic cooling. A normal software exit cannot guarantee recovery after a crash or hang. No board has been verified for that path in noCUE.

## Implementation and simulated tests

The plugin connects only to the local `noCUE.Service` pipe. It checks that the server process matches the installed, running noCUE service before sending the eight-byte version 4 greeting. It sends no requests. It skips configuration frames and accepts bounded state reports. Windows must let the host query service status. The plugin opens no listener and cannot start, stop or reconfigure the service.

From the repository root, use the .NET 10 SDK for the plugin tests and Node.js for the editor tests.

```powershell
dotnet run --project integrations/fan-control/tests/Simulation.csproj -c Release
node --test integrations/fan-control/curves.test.cjs
```

The simulations compile the plugin source with a minimal fake host and use in-memory streams and a simulated clock. They cover identity checks, partial frames, incompatible versions, timeouts, malformed data, simultaneous devices, fan and pump separation, profiles, hold timing, emergency response, reconnects and plugin refresh. Editor tests exercise preview, import and export with simulated controls. No live service, Fan Control session, physical fan or firmware handback was tested.
