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

## CPU and GPU interfaces

The MSR and SMN query functions take one 64-bit input and one output. Intel reads `0x1B1`, `0x1A2`, `0x606` and `0x611`. AMD families 17h through 1Ah read `0xC0010299` and `0xC001029B`. The sole `ioctl_read_smn` query requests Tctl at `0x59800` under `Global\Access_PCI`. The signed module uses the PCI index register to select this read. AMD families 10h through 16h use `ioctl_read_miscctl` with CPU 0 and offset `0xA4` (two inputs, one output), except family 15h models 60h through 7Fh, which use `ioctl_read_smu` at `0xD8200CA4` (one input, one output). Both use the same PCI mutex. No MSR write function is bound. The register definitions and energy conversions follow [LibreHardwareMonitor CPU sources](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/tree/master/LibreHardwareMonitorLib/Hardware/Cpu) (MPL-2.0). Clock is the mean [Windows-reported MHz](https://learn.microsoft.com/en-us/windows/win32/power/processor-power-information-str).

GPU libraries come from System32. noCUE redistributes no GPU software. [NVML](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html) uses device handles, optional fan RPM and memory field 82. [AMD ADL](https://gpuopen-librariesandsdks.github.io/adl/group__OVERDRIVE8API.html) uses one PMLog query per adapter. [Intel Level Zero Sysman](https://oneapi-src.github.io/level-zero-spec/level-zero/1.15.26/sysman/api.html) uses temperature, frequency, engine, energy and fan domains. GPU IDs start at `gpu.temperature`, then `gpu.2.temperature`, in NVIDIA, AMD and Intel order. The first fan is reported when RPM is available.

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
