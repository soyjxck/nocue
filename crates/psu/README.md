# Cooling around a power supply

You can have a **separate case fan** respond to PSU heat. noCUE leaves the power supply's own fan and protection settings unchanged. Zero RPM can be normal.

## Checking the internal fan

On directly connected HXi and RMi supplies, **Sensors** can show these optional readings alongside fan speed.

| Reading | What it means |
| --- | --- |
| Manual fan control (`fan.manual`) | Yes means the supply reports fixed control. No means its controller is following its own plan, which can be customized. |
| Requested fan duty (`fan.duty`) | The fixed request in percent. Check **Fan speed** for measured RPM. |
| Multi-rail +12 V OCP (`ocp.multi`) | Yes means multi-rail overcurrent protection. No means single-rail protection. Both describe the protection mode. |

An unavailable or unknown mode leaves the reading blank. noCUE only shows a requested duty if the supply reports fixed control immediately before and after the request is read. The supply cannot tell noCUE which program set it. AXi bridges and iCUE LINK supplies use different protocols and do not expose these readings here.

The [Linux driver](https://github.com/torvalds/linux/blob/master/drivers/hwmon/corsair-psu.c) documents the fan mode and duty registers. [liquidctl](https://github.com/liquidctl/liquidctl/blob/main/liquidctl/driver/corsair_hid_psu.py) documents both overcurrent protection modes.

## With a noCUE fan controller

1. Check **Sensors** for both the VRM and case temperatures on a [supported power supply](../../docs/COMPATIBILITY.md#power-supplies).
2. In **Cooling**, choose the case fan group on a controller that accepts software curves. Choose **Follow a temperature** and select the supply's **Hotter of VRM and case** reading.
3. Keep a safe minimum and a rising curve suitable for that case fan. Keep pumps, CPU coolers and radiator fans on their own cooling rules. Controllers limited to onboard coolant curves cannot follow a PSU.

For a motherboard header, see the [optional Windows Fan Control plugin](../../integrations/fan-control/README.md). It uses noCUE's existing sensor stream.

## How the reading works

The HXi/RMi HID and AXi bridge drivers publish `temperature.max` for each supply. It is the larger of `temperature.vrm` and `temperature.case` from **the same poll**. The reading disappears if either probe is missing or invalid. The other probe remains available individually. There is no remembered high, extra device request or calculation from RPM, watts or load.

The [noCUE cooling loop](../engine/src/controller.rs) handles a missing curve input as usual. It can hold the previous duty for two passes, then use a fallback such as coolant or CPU temperature, or go to full speed when there is no suitable fallback.

An iCUE LINK supply [reports a single temperature through its hub](../link/src/readings.rs). Choose its named temperature for a noCUE curve. The two-probe maximum applies only to direct supplies.

## Why fan control is read-only

[Corsair](https://help.corsair.com/hc/en-us/articles/4415051319181-PSU-Customizing-your-i-series-PSU-in-iCUE) describes saving a cooling curve to the supply. The [liquidctl HXi/RMi guide](https://github.com/liquidctl/liquidctl/blob/main/docs/corsair-hxi-rmi-psu-guide.md#fan-speed) describes a fixed duty as a change to software control with a separate operation to restore automatic mode. Neither documents automatic recovery from an override after a crash or disconnected cable. The drivers here never switch that mode or change a rail's protection. They also cannot undo an override made by another program.

The crate tests use simulated HID and AXi connections. They check temperature ordering, missing readings, zero RPM, changes of control mode, rejected fan settings and the command sequence. The HID fixture combines [liquidctl's RM1000i captures and synthetic replies](https://github.com/liquidctl/liquidctl/blob/main/tests/test_corsair_hid_psu.py). The fan mode and RPM in that fixture are simulated.
