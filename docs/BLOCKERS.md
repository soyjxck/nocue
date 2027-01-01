# noCUE · Windows limits and hardware testing

**The new device controls and recovery paths below have been tested with simulations only.** A model name alone cannot establish compatibility. Where a guide lists USB product IDs, match the exact ID and any firmware restrictions. Keep essential cooling independent of experimental tools.

### Evidence from 0.5.0

Use [Community tests](../integrations/community/README.md) to compare individual checks by product, firmware, connection and noCUE version. A replay can reproduce a sensor value, a reported problem or a lighting layout. It cannot demonstrate electrical behavior, persistence, recovery or the response to an actual control command. Reports never enable hardware features. Only a separately documented physical check counts as [verified](COMPATIBILITY.md).

## Device firmware

The [offline Windows review](../integrations/firmware/README.md#review-saved-windows-fwupdtool-reports) checks saved fwupdtool inventories for three mice and rehearses one SABRE upgrade. The [GALLEON 100 SD and CLIPPER PRO MINI 60](../integrations/firmware/README.md#wired-web-hub-keyboards) have Web Hub instructions only. Both need a login that noCUE deliberately avoids during post-update verification.

For [25 wired keyboard and mouse IDs](FIRMWARE.md#eligible-wired-models), **Devices → Check with Corsair** pauses control of that device, opens [Corsair’s updater](https://www.corsair.com/firmware-updater/index.html) and lets noCUE verify the returning device and version. Corsair performs the update. If interrupted, leave the pause in place and follow [Corsair’s recovery guidance](https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware).

Windows can also prepare and verify one [SABRE PRO CS `1B7A` upgrade](../integrations/firmware/README.md#sabre-pro-cs-updater). Installing that package requires Linux with fwupd. A native Windows flasher needs a trusted image for the exact board revision, verified bootloader transitions and demonstrated recovery after interruption. This includes separate evidence for the Commander CORE and ELITE LCD.

## Wireless pairing

The [offline wizard](../integrations/slipstream/index.html) identifies 51 receiver IDs, including 27 with identification only. It checks selected combinations, displays saved reports and simulates outcomes. It cannot create or repair a wireless association.

The [pairing guide](CONTROL.md#wireless-pairing) offers Windows Bluetooth pairing for 29 model IDs and receiver instructions for 36 cabled IDs. It can watch the original adapter while K70 CORE TKL WIRELESS `2B02`, VANGUARD 96 WIRELESS `2B0F` or VANGUARD AIR 99 `2B21` pairs using its keyboard shortcut.

The separate [experimental IRONCLAW repair tool](../integrations/slipstream/README.md) requires the original IRONCLAW RGB WIRELESS mouse `1B4C` connected by cable and its original receiver `1B66`. The receiver must list only that mouse, offline, and both devices must still agree on the existing association. The SE, replacement receivers and Multipoint are excluded. **A partial write can leave the mouse usable only by cable. There is no rollback.** New associations need verified receiver records and a tested recovery procedure for each combination. Use the [model-specific instructions](../integrations/firmware/README.md#pair-a-wireless-device) or [Corsair’s mouse wizard](https://help.corsair.com/hc/en-us/articles/360041190571-Pair-a-wireless-mouse-in-iCUE).

## Fan control

The [PSU simulator](../integrations/psu/README.md) previews two probes, faults and raise-only behavior. Export a profile to [Fan Control](../integrations/fan-control/README.md) to request additional case airflow. Its automatic sensor combines demands and handles missing readings. The setup check leaves the host untouched until you explicitly install the plugin. Independent protection still needs testing on each board.

**Motherboard headers.** Leave these under firmware control unless the controller independently protects cooling and restores safe settings on failure. The [Fan Control plug-in](../integrations/fan-control/README.md) supports supplemental case airflow. The optional [Advantech AIMB-788 inspector](../integrations/board-pwm/README.md) reads [SUSI](https://www.advantech.com/en-us/support/details/software-api?id=1-28XMPGA) fan data only. Direct PWM needs a verified sensor and output mapping for each header, preservation of the automatic curve and a tested firmware timeout if Windows stops.

**Power supplies.** [Preview a curve](../crates/psu/README.md) on direct HXi, RMi and AXi supplies. Boost can only raise an existing manual request on HXi/RMi `1C05–1C08`, `1C0A–1C0D`, `1C1E`, `1C1F`, `1C23` and `1C27`, with a spinning fan and both temperature readings. **The last request can persist after a crash or disconnect.** Prefer automatic PSU control. Entering manual mode or lowering duty needs proven automatic recovery. Saving [onboard curves](https://help.corsair.com/hc/en-us/articles/4415051319181-PSU-Customizing-your-i-series-PSU-in-iCUE) needs a verified upload and readback procedure.

## Onboard profiles

Use [K95 RGB Platinum drafts](../integrations/platinum/README.md) for copied files from `1B2D` at firmware 3.29, bootloader 3.03. Use [legacy drafts](../integrations/keyboard/README.md#offline-keyboard-drafts) for K70 LUX red, RAPIDFIRE red and older packed lighting. These editors work on files. They cannot write or restore the physical slots.

The [profile editor and model table](../integrations/keyboard/README.md#onboard-lighting) cover 13 keyboard IDs and seven mouse IDs. Try the offline samples for names, static lighting, mouse DPI stages, lift distance and angle snapping. Only the original K95 RGB `1B11` has three editable slots. The others have one. Device writes require the separate Python tool, a backup, confirmation and readback.

Older 512-colour keyboards use different transfers. K63 Wireless, K95 Platinum and MK.2 use different records. More models, stored macros and animated effects need verified formats and tests that preserve unrelated settings through backup and restoration. Use [Corsair’s Device Memory Mode](https://help.corsair.com/hc/en-us/articles/360043423432-iCUE-How-to-configure-hardware-profiles-Device-Memory-Mode) where supported.

## Headset audio across Windows apps

The [native Windows audio effect](../integrations/audio/README.md#native-windows-apo-prototype) runs in a synthetic COM host. Deploying it to Windows playback still requires a suitable signed package, checks that real-time processing can run without paging, and installation, listening and removal tests on actual audio outputs.

[noCUE Audio](../integrations/audio/README.md#single-output-eq-on-windows) can apply persistent EQ to one output with Equalizer APO already enabled, or temporarily adjust a compatible stereo [driver equalizer](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/ksproperty-audio-eq-bands). Press Enter to restore driver settings before disconnecting. Forced exit can leave changes active.

Without either option, [route a filtered copy](../integrations/audio/README.md#listen-through-a-second-windows-output) to a second output. This adds latency. Exclusive playback and apps using other outputs can bypass processing. Broader coverage needs a supported Windows audio effect with verified installation, playback and removal on real endpoints. Start at low volume and use one EQ at a time.
