# Memory lighting and PC sensors

## Signed PawnIO modules

The five unmodified modules in [modules](modules) come from [PawnIO.Modules 0.2.12](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12) under [LGPL-2.1-or-later](modules/COPYING). The [release archive](https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip) has SHA-256 `09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d`. The [corresponding sources and build files](https://github.com/namazso/PawnIO.Modules/archive/refs/tags/0.2.12.zip) are available at commit `40a95f0c812b09f78e05b2d5aa4614cbcef67b0a`.

| Binary and source | Copyright | SHA-256 checked before loading |
|---|---|---|
| [SmbusI801.bin](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/SmbusI801.p) | (C) 2025 Steve-Tech | `a0f7d066e7efda28c0e754c1f52dbd8dc280d388ba8575b514a80cb67490530c` |
| [SmbusPIIX4.bin](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/SmbusPIIX4.p) | (C) 2025 Steve-Tech | `91f9b4b1c39e3d399ce48477a89d8f6bd3e58a2241064a4daec3a1513dff56e5` |
| [IntelMSR.bin](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/IntelMSR.p) | (C) 2025 namazso | `30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12` |
| [AMDFamily10.bin](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/AMDFamily10.p) | (C) 2025 namazso | `6443080b2968474ffbc38aa4356cc56f9664349fa4b917afdb33027d6bb50525` |
| [AMDFamily17.bin](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/AMDFamily17.p) | (C) 2025 namazso | `dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91` |

To rebuild with a replacement, put the binary in [modules](modules), update its expected digest in [pawn.rs](src/pawn.rs) and rebuild noCUE. The separately installed [PawnIO driver](https://github.com/namazso/PawnIO) also checks signatures.

## Access to the bus

Both SMBus modules receive `ioctl_smbus_xfer` with nine input and five output cells of 64 bits each. The [bus layer](src/pawn/bus.rs) holds `Global\Access_SMBUS.HTP.Method` across each probe, direct packet or temperature sample. For PIIX4, `ioctl_piix4_port_sel` gets one input cell containing -1 and returns one cell. noCUE proceeds only if the current port is zero. It never changes the selected port, bus speed or write protection.

| Address | Read | Write |
|---|---|---|
| DDR4 lighting `0x58-0x5F`, DDR5 lighting `0x18-0x1F` | Byte registers `0x43`, `0x44`, `0x40`, `0x42` | After both signature bytes, zero to `0x61` and `0x21`. After a CRC-checked Corsair identity and model match, direct blocks to `0x31` and, for 12 LEDs, `0x32`. |
| DDR4 [TSE2004av](https://www.st.com/resource/en/datasheet/stts2004.pdf) `0x18-0x1F` | Big-endian words at `0x07`, `0x01`, `0x05` | None |
| DDR5 [SPD5118](https://datasheet.octopart.com/SPD5118-Y1B000NCG8-Renesas-datasheet-181198195.pdf) `0x50-0x57` | Little-endian words at `0x00` and `0x31`, byte at `0x1A` | None |

Lighting follows [OpenRGB CorsairDRAMController](https://github.com/CalcProgrammer1/OpenRGB/tree/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/CorsairDRAMController) (GPL-2.0-or-later) and [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub/tree/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/memory) (GPL-3.0-or-later). Only protocol 4 and newer have documented direct colour packets. Direct colours can remain until power is removed. No command to persist a colour or reset the lights is sent.

[Windows SMBIOS](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemfirmwaretable) supplies the memory generation and part numbers. Vengeance RT lacks a documented PID. The [OpenLinkHub model database](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/database/external/memory.json) supplies its part-number letter and LED count. This fallback requires exclusively CMN DDR4 modules and a separately identified Corsair direct-mode controller. The first single-zone Vengeance uses undocumented persistence behaviour and is excluded.

Lighting zones keep their existing `dimm1`, `dimm2` names in bus order. Once both signature bytes match, a module retains its number even if its identity fails validation. Only validated modules receive colours. A busy scan is retried as a whole. After three consecutive write failures on one module, the other modules keep updating while that one retries after five seconds. Further failures double the delay up to one minute.

The CPU and DIMM readers retry an unavailable PawnIO installation every 15 seconds. DIMM temperatures are sampled every five seconds. Each transaction waits up to 20 ms for the shared bus within a 100 ms total budget. A busy sample is removed immediately and retried on the next pass. Failed identification reads are retried before assigning numbers. After three failed passes the reader reopens the bus and verifies the previously identified sockets.

## CPU and GPU interfaces

The MSR and SMN query functions take one 64-bit input and one output. Intel reads `0x1B1`, `0x1A2`, `0x606` and `0x611`. AMD families 17h through 1Ah read `0xC0010299` and `0xC001029B`. The sole `ioctl_read_smn` query requests Tctl at `0x59800` under `Global\Access_PCI`. The signed module uses the PCI index register to select this read. AMD families 10h through 16h use `ioctl_read_miscctl` with CPU 0 and offset `0xA4` (two inputs, one output), except family 15h models 60h through 7Fh, which use `ioctl_read_smu` at `0xD8200CA4` (one input, one output). Both use the same PCI mutex. No MSR write function is bound. The register definitions and energy conversions follow [LibreHardwareMonitor CPU sources](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/tree/master/LibreHardwareMonitorLib/Hardware/Cpu) (MPL-2.0). Clock is the mean [Windows-reported MHz](https://learn.microsoft.com/en-us/windows/win32/power/processor-power-information-str).

GPU libraries come from System32. noCUE redistributes no GPU software. [NVML](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html) uses device handles, optional fan RPM and memory field 82. [AMD ADL](https://gpuopen-librariesandsdks.github.io/adl/group__OVERDRIVE8API.html) uses one PMLog query per adapter. [Intel Level Zero Sysman](https://oneapi-src.github.io/level-zero-spec/level-zero/1.15.26/sysman/api.html) uses temperature, frequency, engine, energy and fan domains. GPU IDs start at `gpu.temperature`, then `gpu.2.temperature`, in NVIDIA, AMD and Intel order. The first fan is reported when RPM is available.

All graphics calls run on a separate worker. Graphics readings expire three seconds after sampling starts. A listed card keeps its number if it stops responding. When a vendor library loads but fails to initialise or enumerate any cards, noCUE checks for matching Windows adapters and retries every 15 seconds. If neither source can find a card for two minutes, the next vendor can use that number. After a card has been detected, the combined CPU and GPU temperature stays unavailable while its core temperature is missing.

For manufacturers without a vendor provider, noCUE checks [Windows display driver data](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdata). These temperatures follow the vendor readings in the same ID sequence. Windows reports tenths of a degree. Powered-off adapters, zero readings and temperatures over 150 °C supply no value.

Windows adapters are checked again every 30 seconds. The vendor, device ID, PCI address and physical index reserve a slot during the current sensor session, even if the adapter disappears. If Windows supplies no PCI address, noCUE uses the adapter LUID, which can change after a driver reset. While a vendor library starts, a single matching Windows adapter can supply the temperature in the same slot. This stops if another adapter of the same vendor appears or the original adapter disappears. Verify assignments after hardware or driver changes.

## Motherboard fan speeds

The service lists fan speed sensors when a supported local WMI provider exposes them. A sensor is a tachometer. Its name comes from the provider or a numbered firmware channel. It may describe a built-in fan or a pump. Check the machine's labels before relying on a header assignment.

| Provider, in discovery order | Measurements and IDs |
|---|---|
| [HP Client Management Interface](https://h20331.www2.hp.com/hpsub/downloads/cmi_whitepaper.pdf#page=9) | `HP_BIOSNumericSensor` tachometers with an available operational status. IDs use the sensor name, for example `board.hp.cpu-20fan.rpm`. |
| [Dell Command Monitor](https://www.dell.com/support/manuals/en-us/command-monitor/dcm_rg_10.9/dcimnumericsensor?guid=guid-73240455-4440-463b-a011-b1c2e450053d&lang=en-us) | `DCIM_NumericSensor` tachometers in RPM with no additional rate unit. IDs use `board.dell.` and the provider's device ID. |
| [Lenovo Other Mode](https://docs.kernel.org/wmi/devices/lenovo-wmi-other.html) | Only [fan 1 and 2](https://hwinfo.com/forum/threads/lenovo-notebook-fan-speed-monitoring-via-wmi-%E2%80%93-verified-on-yoga-pro-9i-gen-11-16iph11.11446/) with unique, valid, readable capabilities. The service asks one active `LENOVO_OTHER_METHOD` instance for `GetFeatureValue` on `0x04030001` or `0x04030002`. Example ID `board.lenovo.fan1.rpm`. |
| [LibreHardwareMonitor 0.9.4](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.4/LibreHardwareMonitor/WMI/Sensor.cs) or [Open Hardware Monitor](https://github.com/openhardwaremonitor/openhardwaremonitor/blob/09c16898a4a84c36644e7c07baebf1efd299691e/WMI/Sensor.cs) | Only `Fan` readings from motherboard `/lpc/` paths published over WMI. Examples include `board.lhm.nct6798d.0.fan1.rpm` and `board.ohm.it8688e.fan3.rpm`. [LibreHardwareMonitor 0.9.5](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/issues/2143) dropped this interface. |

HP and Dell report current RPM with a decimal unit multiplier. Their IDs use lowercase ASCII letters, digits and underscores, with other bytes escaped as a dash and two hex digits. A header can appear without a value when a reading is missing or invalid. Zero from Lenovo or either monitoring app can mean missing data, so noCUE leaves that value blank.

One provider is used at a time to avoid double counting. A separate worker checks it about every three seconds. After an empty search it waits one minute, then doubles the delay up to 30 minutes. After three empty searches it skips HP and Lenovo firmware providers that have never reported a fan. It keeps checking for Dell Command Monitor and the two monitoring apps. It rejects partial queries, more than 64 rows and duplicate IDs. If a query stalls, readings expire five seconds after sampling started. The provider may itself return cached data. noCUE does not launch a monitoring app or contact a web server.

Fan control stays with the firmware or existing controller. [Win32_Fan.DesiredSpeed](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-fan) is a request. Windows does not implement [CIM_Fan.SetSpeed](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/setspeed-method-in-class-cim-fan). Current RPM cannot confirm that automatic control has resumed. noCUE does not change duty, target speed or control mode through these interfaces.

The optional [Windows AIMB-788 inspector](../../integrations/board-pwm/README.md) uses Advantech SUSI4 to read a logical system fan’s settings, temperature and RPM. It runs separately from the service. Physical header mapping and automatic recovery after a crash remain unverified, so it has no write operation.

## Motherboard PWM on Linux

The [standalone helper](src/board_pwm.rs) temporarily raises the **automatic minimum** on one supplemental case fan. It supports SMSC SCH3112, SCH3114 and SCH3116 chips that Linux already exposes as `sch311x` through the [dme1737 platform driver](https://docs.kernel.org/hwmon/dme1737.html#pwm-output-control). It accepts `pwm1`, `pwm2` and `pwm3`. Windows has the same [simulation](src/pwm.rs) and no physical write path. The helper runs independently of the noCUE service and Fan Control.

**Experimental, tested with fakes only.** Keep the CPU cooler, pumps, radiator fans and all essential cooling independent. Use only a board with a documented header assignment and an existing safe firmware curve that reaches full speed. Confirm the matching tachometer and that increasing PWM increases airflow. A board can wire a tachometer to a different channel. If the mapping, maximum duty or firmware behavior is unknown, use simulation only. Do not force a chip ID, change driver settings or run another fan controller alongside this helper.

From the source root, build with Rust 1.95 or later. The simulator uses no hardware and needs no extra packages.

```sh
rustc --edition=2024 crates/board/src/board_pwm.rs -o nocue-board-pwm
./nocue-board-pwm simulate 75
```

On Linux, find the existing platform device under `/sys/devices/platform/` whose name starts with `dme1737.`. The suffix is a decimal device ID. Replace `dme1737.752` and `pwm2` below with the verified device and channel. The first command only reads driver attributes. Record the original minimum before a boost.

```sh
./nocue-board-pwm inspect dme1737.752 pwm2
```

Use `--supplemental-case-fan` only for an independently identified case fan. Use `--verified-full-speed-curve` only after independently confirming a 100% **normal automatic** maximum in the board's firmware or documentation. A critical-temperature override alone is insufficient. The [Linux driver](https://github.com/torvalds/linux/blob/v6.18/drivers/hwmon/dme1737.c#L1233-L1246) always returns 255 for point 2. The [Microchip data sheet, section 23.13.3.2](https://ww1.microchip.com/downloads/en/DeviceDoc/00001872A.pdf#page=165) describes separate programmable maxima that this interface cannot read.

For a verified header with write access, this example requests a minimum of 75% for 30 seconds. Let the helper finish and check its report.

```sh
./nocue-board-pwm boost dme1737.752 pwm2 75 30 --supplemental-case-fan --verified-full-speed-curve
```

The helper accepts 60–100% and 1–300 seconds. It rounds up on the driver's 0–255 scale and leaves a higher existing minimum alone. Automatic mode must already be active with a nonzero minimum equal to point 1, no ramp delay, valid thermal zones and a spinning fan. The chip continues to adjust the actual duty above the minimum. Neither temperature thresholds nor the critical override change.

The [adapter](src/pwm/hwmon.rs) locks the existing point 1 file against other helper instances. It writes only `pwmN_auto_point1_pwm`. It checks the mode and original curve twice, waits beyond the [driver's one-second cache](https://github.com/torvalds/linux/blob/v6.18/drivers/hwmon/dme1737.c#L610) before accepting readback, and monitors live duty, RPM and the assigned temperatures. A one-second request lasts at least 1.25 seconds for verification. The report distinguishes the confirmed minimum from the last live duty and RPM.

On expiry or error the helper checks ownership, tries to restore the original point and verifies the automatic mode and minimum again. Another writer can bypass the advisory lock. A conflicting mode, zone selection or floor stops the helper from overwriting another controller's settings. Forced termination, driver loss or an unconfirmed restore can leave the raised minimum in effect indefinitely. The chip stays on its automatic curve if the helper alone stops. Check the original settings against the inspection report before retrying.

## SSD temperatures

The service checks the first 32 Windows physical disk numbers in ascending order once a minute. It opens existing handles with zero requested data access and issues only [storage property queries](https://learn.microsoft.com/en-us/windows/win32/fileio/working-with-nvme-devices#temperature-queries). It checks fixed NVMe disks and fixed ATA or SATA disks that [report no seek penalty](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-device_seek_penalty_descriptor). Some drivers expose no temperature information. RAID, USB and removable media are excluded.

Each drive reports its hottest valid [sensor reading](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-storage_temperature_info) from 1 to 150 °C as `ssd.d<hash>.temperature`. The hash comes from the drive model and serial number. The displayed number matches Disk N in Windows Disk Management, starting at 0. Missing or duplicate identities are omitted. If an NVMe namespace has no usable reading, a controller reading can appear separately as `ssd.d<hash>.controller.temperature`.

**After upgrading, reselect any SSD used by a curve, display or scene.** The older `ssd.N` assignments stored only the Windows disk number. Windows can give that number to another drive, so noCUE cannot safely infer which drive you meant.

A separate worker samples the drives about every five seconds. It checks each drive's identity and closes its handle before publishing the report. A failed read removes the corresponding value on the next report. If a storage call stalls, all drive values expire six seconds after sampling began. Other sensor providers can keep reporting.

## External temperatures

An optional, trusted local publisher can expose up to 16 temperature readings. noCUE reads the `Temperatures` value under `HKEY_LOCAL_MACHINE\SOFTWARE\noCUE\SensorFeed` in the 64-bit registry view. It never creates this key, writes to it, starts a publisher or opens a network listener. Keep write access restricted to trusted administrators. A publisher can supply incorrect readings even when the format is valid.

Publish a complete `REG_SZ` in a single update about once a second. A volatile key avoids retaining samples across boots. Replace the example timestamp with the current Unix time in milliseconds at measurement.

```text
v1 1798761600000 ambient=23.5 vrm_1=62
```

The first probe appears as `external.ambient.temperature`. Names start with a lowercase ASCII letter and contain up to 32 lowercase letters, digits, underscores or hyphens. Temperatures are decimal Celsius values above 0 and at most 150. The complete report may contain up to 1,023 ASCII characters. A missing probe disappears on the next report. Duplicate names, invalid fields, future timestamps and reports at least three seconds old invalidate the whole report. A lower timestamp is accepted only after the previous report expires, allowing recovery after a clock correction. Repeated reads of the same timestamp never extend its lifetime. Use independent thermal protection for essential cooling.

## Driver API notices

The public layouts in [formats.rs](src/sensors/formats.rs) refer to [ADL](https://github.com/GPUOpen-LibrariesAndSDKs/display-library/tree/master/include) and [Level Zero](https://github.com/oneapi-src/level-zero/tree/master/include).

Copyright (c) 2016 - 2022 Advanced Micro Devices, Inc. All rights reserved.

MIT License

Copyright (C) 2019-2026 Intel Corporation

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
