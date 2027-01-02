# Power supply monitoring and cooling

**noCUE never switches a PSU into manual mode.** You can preview a custom fan curve on direct HXi, RMi and AXi supplies. If an eligible USB supply already has a fixed manual request, you can let noCUE raise it as the supply heats up. You can also return control to the PSU, request 100% or have a separate case fan respond to PSU heat. Opening the device, monitoring and previewing a curve leave fan and protection settings unchanged.

## Set up a fan curve

1. In **Devices**, select the supply and open **Power supply fan → Fan curve**. On read-only models the setting says **Fan curve preview**.
2. Enter temperature and duty pairs such as `30:40,45:70,60:100`. This example gives 40% at 30 °C, 70% at 45 °C and 100% at 60 °C. Choose values suited to your supply. Save the curve.
3. Check **Sensors → Fan curve target** (`fan.curveDuty`). It follows the hotter of the VRM and case probes. If either probe is missing or invalid, the target disappears. Saving the curve only enables this preview.
4. If **Existing manual setting → Start curve boost (only raises duty)** is available, close other PSU tools before choosing it. Check **Fan curve boost active** (`fan.curveActive`), **Requested fan duty** and measured **Fan speed**. A boost starts with a read-only check. The next complete poll can raise the request.

The curve takes 2 to 8 points in order of increasing whole degrees Celsius from 1 through 125. Use whole duty percentages from 30 through 100. Duty can stay level or increase and the last point must be 100%. Use commas between points, with optional spaces around the separators. The text can contain up to 80 characters. noCUE interpolates between points and rounds up to the next whole percent. Temperatures outside the curve use the nearest endpoint. Clear the text to remove the curve. The setting (`psu.fanCurve`) is saved in noCUE, separately from permission to boost.

**The fan request can only rise during a boost.** For example, with the curve above and an existing 50% manual request, 40 °C calls for 60%. If the supply cools to 30 °C, the target drops to 40% and the request stays at 60%. At 60 °C the request reaches 100% and tracking ends. You can select **Return to PSU control** at any time while a confirmed manual request is available.

Boosting requires a verified [eligible supply](#if-the-supply-is-already-in-manual-mode), a stable manual request of 30–99%, a spinning fan and both temperatures. A configured curve on eligible hardware enables the additional RPM checks even when **Check RPM at fixed duty** is off. Automatic mode and the AXi bridges allow preview only. LINK supplies use a separate hub protocol and do not offer this setting.

Changing or clearing the curve ends tracking. So do a change in mode or request from outside noCUE, an inconclusive fan check, a missing probe, a failed poll or a gap of more than five seconds between checks. Reconnecting, restarting or restoring settings never starts a boost. **The PSU can keep its last manual request after a stop, crash or USB disconnect.** Check the live mode and RPM after reconnecting. A boost cannot take over cooling after noCUE stops.

## Power readings

For USB HXi and RMi supplies, **Devices → Power supply monitoring → Read individual rails** is on by default. Turn it off to skip rail selection and the 17 requests per poll for +12 V, +5 V and +3.3 V details. Temperatures, fan readings, input readings, total output and available estimates continue. This setting (`psu.readRails`) lives in noCUE and applies on the next poll.

HXi, RMi and serial AXi supplies report rated power and output load when a valid total is available. Load can exceed 100% during a peak. The AX1500i's reported rail sum and the AX1600i's [diagnostic output](https://github.com/charlescao460/psu-usb-to-pmbus/blob/main/doc/psu/Corsair_AX1600i.md#power-interpretation) can disagree with delivered power, so noCUE keeps these readings separate and skips the load calculation.

## Comparing each rail with its reported limits

On USB HXi and RMi supplies, leave **Read individual rails** on and enable **Read limits for individual rails** under **Power supply monitoring**. This second switch (`psu.readLimits`) is off by default. It only reads limits. Turning off individual rails suspends both sets of rail queries.

| Reading | Meaning |
| --- | --- |
| Low and high voltage limits | The two voltage thresholds reported by the supply for that rail. Each can be missing independently. |
| Voltage margin | The distance in volts to the nearer threshold. Zero means the reading is at a limit. A negative value means it is outside the reported range. Requires both limits. |
| Current limit | The supply's reported high current threshold for the rail. |
| Current vs limit | Measured amps divided by the reported limit, in percent. Readings above 100% remain visible. |

These readings describe a whole rail. They cannot tell you how much current is flowing through a particular cable or whether a protection circuit will trip. The comparisons use the voltage and current displayed for the same poll. A missing value leaves its comparison blank. The driver omits a rail if it cannot identify it by voltage, so a severe excursion may appear as a missing rail.

In sensor IDs, the rail prefix is `12v`, `5v` or `3v3`. The suffixes are `.voltage.low`, `.voltage.high`, `.voltage.margin`, `.current.high` and `.current.load`.

## Checking the internal fan

On directly connected HXi and RMi supplies, **Sensors** can show these optional readings alongside fan speed.

| Reading | What it means |
| --- | --- |
| Manual fan control (`fan.manual`) | Yes means the supply reports fixed control. No means its controller is following its own plan, which can be customized. |
| Requested fan duty (`fan.duty`) | The fixed request in percent. Check **Fan speed** for measured RPM. |
| Zero RPM at fixed duty (`fan.zeroAtDuty`) | Yes means the tachometer reported zero while a nonzero fixed request was present. No means the tachometer reported movement. |
| Multi-rail +12 V OCP (`ocp.multi`) | Yes means multi-rail overcurrent protection. No means single-rail protection. Both describe the protection mode. |

Enable **Power supply monitoring → Check RPM at fixed duty** (`psu.checkFan`, off by default) to check a manual request, including after a change to 100%. noCUE reads the mode and duty on both sides of a fresh RPM reading. When both pairs match, **Fan speed** shows that reading and **Zero RPM at fixed duty** shows the result. This check never starts the fan or diagnoses a stall. Check again after spin-up. A zero request, automatic mode or an inconclusive check leaves the result blank.

An unavailable or unknown mode leaves the reading blank. noCUE only shows a requested duty if the supply reports fixed control immediately before and after the request is read. Zero RPM can be normal in automatic mode. The supply cannot tell noCUE which program set it. AXi bridges and iCUE LINK supplies use different protocols and do not expose these readings or fan actions here.

The [Linux driver](https://github.com/torvalds/linux/blob/master/drivers/hwmon/corsair-psu.c) documents the fan mode and duty registers. [liquidctl](https://github.com/liquidctl/liquidctl/blob/main/liquidctl/driver/corsair_hid_psu.py) documents both overcurrent protection modes.

## If the supply is already in manual mode

Close other PSU control or monitoring tools before making a change. In **Devices**, select the supply and look for **Power supply fan → Existing manual setting**. Each selection is a single action.

| Choice | Effect |
| --- | --- |
| Leave unchanged | Sends nothing. This is the default. |
| Return to PSU control | Resumes the supply's own fan plan, which may have been customized. Check that **Manual fan control** changes to **No**. |
| Raise to 100% until changed | Available only below 100%. Check for a 100% request and check measured RPM separately. The request can remain after noCUE stops or the USB cable disconnects. Choose **Return to PSU control** to end it. |
| Start curve boost (only raises duty) | Allows live increases for this connection and curve. The menu shows **Curve boost active** while tracking. |
| Stop boost and keep last duty | Ends tracking without a fan write. The PSU remains in manual mode. |

The choices require a unique device ID at open, a matching product reply and a stable, valid fixed request. Eligible Corsair USB product IDs are `1C05–1C08`, `1C0A–1C0D`, `1C1E`, `1C1F`, `1C23` and `1C27`. HX550i, HX650i, RM550i, AXi and LINK fans remain read-only.

**If confirmation fails**, a write might already have reached the supply. Check the next live readings. After a disconnect, reconnect and check the mode again. If manual control remains, select **Return to PSU control** from the fresh choices. If readings remain unavailable, close noCUE and check the [Cooling settings in Corsair iCUE](https://help.corsair.com/hc/en-us/articles/4415051319181-PSU-Customizing-your-i-series-PSU-in-iCUE). Clearing the noCUE setting or closing the app sends no recovery command.

## With a noCUE fan controller

1. Check **Sensors** for both the VRM and case temperatures on a [supported power supply](../../docs/COMPATIBILITY.md#power-supplies).
2. In **Cooling**, choose the case fan group on a controller that accepts software curves. Choose **Follow a temperature** and select the supply's **Hotter of VRM and case** reading.
3. Keep a safe minimum and a rising curve suitable for that case fan. Keep pumps, CPU coolers and radiator fans on their own cooling rules. Controllers limited to onboard coolant curves cannot follow a PSU.

For a motherboard header, see the [optional Windows Fan Control plugin](../../integrations/fan-control/README.md). It uses noCUE's existing sensor stream.

## How the reading works

The HXi/RMi HID and AXi bridge drivers publish `temperature.max` for each supply. It is the larger of `temperature.vrm` and `temperature.case` from **the same poll**. The reading disappears if either probe is missing or invalid. The other probe remains available individually. There is no remembered high, extra device request or calculation from RPM, watts or load.

For a **separate case fan**, the [noCUE cooling loop](../engine/src/controller.rs) handles a missing curve input as usual. It can hold the previous duty for two passes, then use a fallback such as coolant or CPU temperature, or go to full speed when there is no suitable fallback. A boost of the PSU's internal fan has no substitute input.

An iCUE LINK supply [reports a single temperature through its hub](../link/src/readings.rs). Choose its named temperature for a noCUE curve. The two-probe maximum applies only to direct supplies.

## Protocol limits and tests

The optional rail pass follows the main readings and has a shared 250 ms budget. For each rail it selects the page and reads the voltage, the [Linux driver's three critical registers](https://github.com/torvalds/linux/blob/master/drivers/hwmon/corsair-psu.c#L295-L322) (`44`, `40`, `46` in hex), then the voltage again. The driver checks that both voltage samples identify the expected rail and returns to page zero after a successful exchange. An interruption can leave another page selected. The next rail poll starts by selecting page zero again.

All three rails take up to 20 additional requests. An unsupported register, a missing sample or a short budget can leave individual values unavailable. Limits are never carried forward from another poll. To reject implausible replies, the driver accepts low limits from 50% to below 100% of nominal voltage and high limits above 100% through 150%. It accepts current limits from 1 A through 200 A on +12 V or 60 A on the smaller rails. These are software filters for displayed readings only.

The optional RPM check adds up to two reads to the manual status query (`F0 → 3B → 90 → 3B → F0`). Both mode replies must be exactly `01 00` for the RPM comparison. An optional query timeout stops further traffic in that poll and retires pending fan actions. Check the next sample. If the timeout repeats, turn off the extra checks. Disconnects, cancellation and conflicting traffic still abort the poll.

The [liquidctl driver](https://github.com/liquidctl/liquidctl/blob/main/liquidctl/driver/corsair_hid_psu.py#L251-L264) and [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/psuhid/psuhid.go#L274-L310) enter manual mode before setting duty. A crash between those writes could leave a stale duty active. The [HXi/RMi guide](https://github.com/liquidctl/liquidctl/blob/main/docs/corsair-hxi-rmi-psu-guide.md#fan-speed) describes a separate return to hardware control and a 30% software minimum. It gives no guarantee of a watchdog or safe unattended lower duty. [Corsair describes onboard profiles in iCUE](https://help.corsair.com/hc/en-us/articles/4415051319181-PSU-Customizing-your-i-series-PSU-in-iCUE), but the sources above do not establish how to upload and verify one. noCUE runs the curve on the PC. It never writes a lower fixed request, a manual-mode command, overcurrent protection, voltages or limits.

The `psu.fanAction` option issues one-use choices for the current connection and observed duty. Opening the device ignores saved actions. For the immediate return and full-speed actions the driver holds the Corsair mutex, checks for unrelated traffic, then reads mode, duty and mode again (`F0 → 3B → F0`, hexadecimal). Both mode replies must be manual (`01 00`) and the LINEAR11 request must still match.

The boost action and each proposed increase require a separate check under the mutex. The driver rereads both temperatures and then mode, duty, RPM, duty and mode (`8D → 8E → F0 → 3B → 90 → 3B → F0`). Both duty replies must match the last verified request as a whole percent with a zero high byte. Both thermal samples must justify the increase, so the driver uses the smaller of their targets. An increase and its readback share a 250 ms budget with this check. Each confirmed request becomes the new floor. A stop choice remains valid across increases within that session.

| Command, excluding HID report ID and padding | Required readback |
| --- | --- |
| `02 F0 00` | `F0` reports automatic (`00 00`). |
| `02 3B 64` | `F0` reports manual on both sides of a fresh `3B` reading of 100%. |
| `02 3B dd` during a boost | `dd` is a higher integer percentage up to 100. The full mode, duty, RPM, duty and mode check must confirm the new request and positive RPM. |

The driver checks the command echo and readback before reporting success. It never retries an uncertain write or restores an earlier, lower duty. The mutex cannot exclude another application that ignores it. Readback verifies the requested setting only. RPM is an independent measurement.

Tests use simulated HID and AXi connections. They cover curve interpolation, cooling after a boost, saved settings, stale choices, concurrent calls, interrupted workers, cancellation and removal at every step, wrong echoes, incorrect readback, rail polling, missing readings and zero RPM. The HID fixture combines [liquidctl's RM1000i captures and synthetic replies](https://github.com/liquidctl/liquidctl/blob/main/tests/test_corsair_hid_psu.py) with simulated limits based on [published HX850i readings](https://lkml.iu.edu/2103.2/03909.html). Fan mode, RPM and write behavior are simulated. No physical supply was tested.
