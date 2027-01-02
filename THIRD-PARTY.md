# Third-party notices

## PawnIO modules distributed with noCUE

The Rust crate `nocue-board` embeds five unmodified signed binaries from [PawnIO.Modules 0.2.12](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12). All are licensed under the GNU Lesser General Public License, version 2.1 or later (LGPL-2.1-or-later). The distribution includes the [licence text](crates/board/modules/COPYING).

| Binary and corresponding source | Copyright | SHA-256 |
| --- | --- | --- |
| [SmbusI801.bin](crates/board/modules/SmbusI801.bin) from [SmbusI801.p](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/SmbusI801.p) | (C) 2025 Steve-Tech | `a0f7d066e7efda28c0e754c1f52dbd8dc280d388ba8575b514a80cb67490530c` |
| [SmbusPIIX4.bin](crates/board/modules/SmbusPIIX4.bin) from [SmbusPIIX4.p](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/SmbusPIIX4.p) | (C) 2025 Steve-Tech | `91f9b4b1c39e3d399ce48477a89d8f6bd3e58a2241064a4daec3a1513dff56e5` |
| [IntelMSR.bin](crates/board/modules/IntelMSR.bin) from [IntelMSR.p](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/IntelMSR.p) | (C) 2025 namazso | `30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12` |
| [AMDFamily10.bin](crates/board/modules/AMDFamily10.bin) from [AMDFamily10.p](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/AMDFamily10.p) | (C) 2025 namazso | `6443080b2968474ffbc38aa4356cc56f9664349fa4b917afdb33027d6bb50525` |
| [AMDFamily17.bin](crates/board/modules/AMDFamily17.bin) from [AMDFamily17.p](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/AMDFamily17.p) | (C) 2025 namazso | `dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91` |

The SHA-256 of [release_0_2_12.zip](https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip) is `09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d`. Verify the archive before extraction. [The module loader](crates/board/src/pawn.rs) checks each embedded file with Windows BCrypt before opening PawnIO.

The [corresponding source archive](https://github.com/namazso/PawnIO.Modules/archive/refs/tags/0.2.12.zip) includes the module sources, build files and shared headers at commit `40a95f0c812b09f78e05b2d5aa4614cbcef67b0a`. To rebuild noCUE with replacement modules, replace the binaries under `crates/board/modules`, update the expected digests in `crates/board/src/pawn.rs` and rebuild. The installed driver independently checks the signatures.

## Driver interfaces

The [PawnIO driver](https://github.com/namazso/PawnIO/tree/9d52965895588b0ffa3703b72eec75ba19f4ccc0) is installed separately. Its [device interface](https://github.com/namazso/PawnIO/blob/9d52965895588b0ffa3703b72eec75ba19f4ccc0/PawnIO/include/pawnio_um.h) is GPL-2.0-or-later with the project's device I/O exception. [PawnIOLib.cpp](https://github.com/namazso/PawnIO/blob/9d52965895588b0ffa3703b72eec75ba19f4ccc0/PawnIOLib/PawnIOLib.cpp) (LGPL-2.1-or-later) documents the buffered request layout. noCUE uses the device interface directly. Neither the driver nor PawnIOLib is bundled.

What noCUE asks the modules for, and which registers it reads and writes, is in [crates/board/README.md](crates/board/README.md). It writes nothing to a processor, and to the memory bus only the
direct colours of modules that have said that they are Corsair's.

Libraries for graphics cards come from the installed drivers, by their full System32 paths: [NVIDIA NVML](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html),
[AMD ADL](https://github.com/GPUOpen-LibrariesAndSDKs/display-library) and [Intel Level Zero](https://github.com/oneapi-src/level-zero). None of them is bundled. The layouts of their structures are used
under the MIT licence, whose text and copyright lines are in [crates/board/README.md](crates/board/README.md).

## Protocol references

noCUE speaks to Corsair devices the way these projects have found out. Parts of the drivers are ported from them, and each file names the files and functions that it draws on. Without them there would be
no noCUE.

| Project | Licence | Used for |
| --- | --- | --- |
| [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub/tree/4bf0a064de6a4540d3480e85c2b7d1e39951d601), Nikola Jurkovic and contributors | GPL-3.0-or-later | Commander Core, XT and DUO, iCUE LINK, COMMANDER PRO, Hydro coolers including Asetek status queries, AXi dongle, pump screens, NEXUS display and touch, XENEON EDGE identification, mice including SABRE V2 PRO, keyboards including per-key actuation, mats, headset events and lighting, SCUF battery readings, memory, LED and key tables, lighting effects and OpenRGB SDK messages |
| [liquidctl](https://github.com/liquidctl/liquidctl/tree/292dc561361cfbc0cdee155c26662131fe160989), Jonas Malaco, Marshall Asch, ParkerMc, Roberto Marques, Serphentas and contributors | GPL-3.0-or-later | Hydro Platinum and its relatives, older CoolIT readings, Asetek 690LC and PRO models and readings, COMMANDER PRO, power supplies, Commander Core, and captured packets for tests |
| [OpenCorsairLink](https://github.com/audiohacked/OpenCorsairLink), Sean Nelson and contributors | GPL-2.0-or-later | CoolIT model identification and temperature queries, Asetek status requests and response layouts |
| [OpenRGB](https://github.com/CalcProgrammer1/OpenRGB/tree/04aeccb4a1ec3804a7f2699224f4b36e0670113d), Adam Honse, Erik Gilling, Stephen Horvath, Kasper and contributors | GPL-2.0-or-later | Memory lighting, Lighting Nodes, older keyboards and mice, Hydro lights, the mutex that programs for Corsair devices share |
| [Linux](https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git): `corsair-cpro` by Marius Zachmann, `corsair-psu` by Wilken Gottwalt, `hid-corsair-void` | GPL-2.0-or-later | COMMANDER PRO, power supplies, older headsets |

Only facts, such as numbers of commands and ranges of values, come from [HeadsetControl](https://github.com/Sapd/HeadsetControl) (GPL-3.0-only), [ckb-next](https://github.com/ckb-next/ckb-next) (GPL-2.0-only),
[LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) (MPL-2.0), and the recordings that [kodiakdirus](https://github.com/kodiakdirus/OpenLinkHub) and others have published. No code of theirs is
in noCUE, and nothing from Corsair's software.

The following references document protocol details used by the Windows drivers.

- [AXi monitoring](crates/psu/src/axi.rs) uses AX1600i message formats, register numbers and timing documented in [charlescao460/psu-usb-to-pmbus](https://github.com/charlescao460/psu-usb-to-pmbus) (MIT, copyright 2026 Shirui Cao). The [AX1500i serial interface report](https://lkml.iu.edu/hypermail/linux/kernel/2609.1/08311.html) identifies the CP2103 bridge and serial settings.
- [SABRE V2 PRO](crates/peripheral/src/sabre.rs) uses the Windows Compx report format and settings readback described by [AtsoIkonen/corsair-debounce-tool](https://github.com/AtsoIkonen/corsair-debounce-tool) (MIT). The [hrtz protocol notes](https://github.com/azaek/hrtz/blob/main/docs/PROTOCOL.md) document DPI stage count and minimum spacing. The [receiver report](https://lists.openwall.net/linux-kernel/2026/11/23/3425) documents battery data and its checksum.

## Embedded font

The app embeds a subset of [Host Grotesk](https://github.com/Element-Type/HostGrotesk), copyright 2023 The Host Grotesk Project Authors.
The subset is distributed under the [SIL Open Font License, version 1.1](crates/app/ui/fonts/OFL-HostGrotesk.txt).
The Windows installer and the Linux package include the copyright notice and full licence in `licenses.txt` beside the app.

## Libraries

The programs include statically linked Rust libraries. [tools/licenses.ps1](tools/licenses.ps1) on Windows and [installer/linux/licenses.py](installer/linux/licenses.py) on Linux collect their licence texts in `licenses.txt`. Both use the locked dependencies for the target platform and fail if a text is missing.

### Direct dependencies

| Library | Licence | Used for |
| --- | --- | --- |
| [windows](https://crates.io/crates/windows), Microsoft | MIT OR Apache-2.0 | Windows calls |
| [HarfRust 0.5.2](https://github.com/harfbuzz/harfrust/blob/efdae3142ab76a2f1524d72cff9e3dfdc5afd7ca/LICENSE) | MIT | Text shaping on Linux |
| [pathfinder_geometry 0.5.1](https://github.com/servo/pathfinder/blob/1cd5966d3d7c3d395b6886d1ed63eb7b306f9be3/LICENSE-MIT) | MIT | Font geometry on Linux |
| [chrono](https://crates.io/crates/chrono) | MIT OR Apache-2.0 | Local date and time on Linux |
| [libc](https://crates.io/crates/libc) | MIT OR Apache-2.0 | Linux socket peer credentials |
| [rustix](https://crates.io/crates/rustix) | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | Linux sockets, permissions and clocks |
| [signal-hook](https://crates.io/crates/signal-hook) | Apache-2.0 OR MIT | Stopping the Linux monitor on a signal |
| [serde](https://crates.io/crates/serde), [serde_json](https://crates.io/crates/serde_json), [thiserror](https://crates.io/crates/thiserror), David Tolnay and others | MIT OR Apache-2.0 | Settings, messages, errors |
| [roxmltree](https://crates.io/crates/roxmltree), Yevhenii Reizner | MIT OR Apache-2.0 | Reading iCUE's fan curves |
| [gif](https://crates.io/crates/gif), [image-webp](https://crates.io/crates/image-webp), [png](https://crates.io/crates/png), the image-rs developers | MIT OR Apache-2.0 | Pictures for the pump screen |
| [zune-jpeg](https://crates.io/crates/zune-jpeg), Caleb Etemesi | MIT OR Apache-2.0 OR Zlib | Pictures for the pump screen |
| [jpeg-encoder](https://crates.io/crates/jpeg-encoder), Volker Ströbel | (MIT OR Apache-2.0) AND IJG | What is sent to the pump screen |
| [skrifa](https://crates.io/crates/skrifa), Google | MIT OR Apache-2.0 | Text on the pump screen, using system fonts |
| [GPUI and gpui_platform_windows](https://github.com/soyjxck/gpui/tree/v0.3.0-hibiki.1), Zed Industries and contributors | Apache-2.0 | Desktop views, D3D11 rendering and the Windows event loop |
| [gpui_platform_linux and gpui_renderer_wgpu](https://github.com/soyjxck/gpui/tree/v0.3.0-hibiki.1), Zed Industries and contributors | Apache-2.0 | Linux desktop event loop, Wayland and X11 windows, and Vulkan rendering |
| [async-channel](https://crates.io/crates/async-channel) | MIT OR Apache-2.0 | Event delivery |
| [raw-window-handle](https://crates.io/crates/raw-window-handle) | MIT OR Apache-2.0 OR Zlib | Window handles |
| [svgtypes](https://crates.io/crates/svgtypes) | Apache-2.0 OR MIT | Parsing icons for GPUI |
| [unicode-segmentation](https://crates.io/crates/unicode-segmentation) | MIT OR Apache-2.0 | Editing text by grapheme |
| [bytemuck](https://crates.io/crates/bytemuck) | Zlib OR Apache-2.0 OR MIT | Access to pixel bytes |

The jpeg-encoder library is based in part on the work of the Independent JPEG Group.
