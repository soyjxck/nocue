# Corsair USB product IDs

[Compatibility guide](COMPATIBILITY.md) · [OpenLinkHub feature comparison](OPENLINKHUB.md)

noCUE names **302** product IDs and registers **271** of them. **188 of 188** Corsair IDs in [OpenLinkHub’s registry](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/devices.go#L756) also occur in noCUE’s driver lists. The last column flags differences with [OpenLinkHub’s published list](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/docs/supported-devices.md).

Search for the four digits after `PID_` in a Windows hardware ID with `VID_1B1C`. A single device can have different IDs for its cable, receiver and radio connection. A dash means there is no direct USB registration in that list. Some devices connect only through a hub or receiver.

Driver registrations describe possible roles. A meter can be a battery, a sensor or a receiver. Keys are the extra buttons reported by the driver. The interface, firmware, paired device and safety checks can limit or prevent control. No entry certifies a successful test on hardware.

| PID | Product | noCUE driver or restriction | OpenLinkHub |
| --- | --- | --- | --- |
| `0A00` | SP2500 speakers | — | — |
| `0A06` | HS40 USB | USB version and button activity with a matching HID collection | — |
| `0A0C` | VOID WIRELESS | lights, meter | — |
| `0A0F` | VOID USB | lights, meter | — |
| `0A14` | VOID PRO WIRELESS | lights, meter | — |
| `0A16` | VOID PRO WIRELESS | lights, meter | — |
| `0A17` | VOID PRO USB | lights, meter | — |
| `0A18` | VOID PRO SURROUND | meter | — |
| `0A1A` | VOID PRO WIRELESS | lights, meter | — |
| `0A1D` | VOID PRO USB | lights, meter | — |
| `0A1E` | VOID PRO SURROUND | meter | — |
| `0A1F` | VOID PRO SURROUND | meter | — |
| `0A2B` | VOID WIRELESS | lights, meter | — |
| `0A30` | VOID SURROUND | meter | — |
| `0A31` | VOID SURROUND | meter | — |
| `0A34` | ST100 RGB | lights | Registered |
| `0A38` | HS70 WIRELESS | meter | — |
| `0A3B` | HS60 SURROUND USB adapter | USB version and button activity with a matching HID collection | — |
| `0A3D` | VIRTUOSO RGB WIRELESS SE | lights, meter | Registered |
| `0A3E` | VIRTUOSO RGB WIRELESS SE receiver | lights, meter | Registered |
| `0A3F` | VIRTUOSO RGB WIRELESS SE | lights, meter | Registered |
| `0A40` | VIRTUOSO RGB WIRELESS SE receiver | lights, meter | Registered |
| `0A41` | VIRTUOSO RGB WIRELESS | lights, meter | Registered |
| `0A42` | VIRTUOSO RGB WIRELESS receiver | lights, meter | Registered |
| `0A43` | VIRTUOSO RGB WIRELESS | lights, meter | Registered |
| `0A44` | VIRTUOSO RGB WIRELESS receiver | lights, meter | Registered |
| `0A45` | VIRTUOSO SE | — | Docs only |
| `0A4D` | HS60 PRO SURROUND USB adapter | USB version and button activity with a matching HID collection | — |
| `0A4F` | HS70 PRO WIRELESS | meter | — |
| `0A51` | VOID ELITE WIRELESS receiver | lights, meter | Registered |
| `0A52` | VOID ELITE USB | lights, meter | — |
| `0A53` | VOID ELITE SURROUND | meter | — |
| `0A54` | VOID ELITE WIRELESS on its charging cable | — | — |
| `0A55` | VOID ELITE WIRELESS receiver | keys, lights, meter | Registered |
| `0A56` | VOID ELITE USB | lights, meter | — |
| `0A57` | VOID ELITE SURROUND | meter | — |
| `0A58` | HS45 SURROUND USB adapter | USB version and button activity with a matching HID collection | — |
| `0A5F` | HS60 HAPTIC | USB version and button activity with a matching HID collection | — |
| `0A60` | Vengeance K60 | — | — |
| `0A61` | HS70 BLUETOOTH | USB version and button activity with a matching HID collection | — |
| `0A62` | VIRTUOSO RGB WIRELESS XT | lights, meter | Registered |
| `0A64` | VIRTUOSO RGB WIRELESS XT receiver | lights, meter | Registered |
| `0A69` | HS80 RGB WIRELESS | lights, meter | Registered |
| `0A6A` | HS80 RGB WIRELESS receiver | lights, meter | Docs only |
| `0A6B` | HS80 RGB WIRELESS receiver | lights, meter | Registry only |
| `0A71` | HS80 RGB WIRELESS | — | — |
| `0A73` | HS80 RGB WIRELESS receiver | lights, meter | Registered |
| `0A75` | VOID ELITE WIRELESS receiver | lights, meter | — |
| `0A86` | HS55 SURROUND USB adapter | USB version and button activity with a matching HID collection | — |
| `0A87` | HS65 SURROUND USB adapter | USB version and button activity with a matching HID collection | — |
| `0A88` | HS80 RGB USB | USB version and mic button activity | Registered |
| `0A8E` | HS55 WIRELESS | — | — |
| `0A8F` | HS55 WIRELESS receiver | keys, meter | Registered |
| `0A92` | HS65 WIRELESS | USB version and button activity with a matching HID collection | — |
| `0A96` | HS80 MAX WIRELESS | — | — |
| `0A97` | HS80 MAX WIRELESS receiver | keys, lights, meter | Registered |
| `0C02` | Hydro H80i GT | Asetek WinUSB cooler (opt-in) | — |
| `0C03` | Hydro H100i GTX | Asetek WinUSB cooler (opt-in) | — |
| `0C04` | Hydro H110i GT and other CoolIT coolers (H80i, H100i, H100i GT) | Selected coolers, readings only | — |
| `0C06` | RM series C-LINK ADAPTER | — | — |
| `0C07` | Hydro H110i GTX | Asetek WinUSB cooler (opt-in) | — |
| `0C08` | Hydro H80i v2 | Asetek WinUSB cooler (opt-in) | Registered |
| `0C09` | Hydro H100i v2 | Asetek WinUSB cooler (opt-in) | Registered |
| `0C0A` | Hydro H115i | Asetek WinUSB cooler (opt-in) | Registered |
| `0C0B` | LIGHTING NODE PRO | lights | Registered |
| `0C0C` | LIGHTING NODE in its boot loader | — | — |
| `0C10` | COMMANDER PRO | cooler | Registered |
| `0C12` | Hydro H150i PRO | Asetek WinUSB cooler (opt-in) | Registered |
| `0C13` | Hydro H115i PRO | Asetek WinUSB cooler (opt-in) | Registered |
| `0C14` | CORSAIR ONE | Control refused | Registered |
| `0C15` | Hydro H100i PRO | Asetek WinUSB cooler (opt-in) | Registered |
| `0C16` | Hydro H80i PRO | — | — |
| `0C17` | H115i RGB PLATINUM | cooler | Registered |
| `0C18` | H100i RGB PLATINUM | cooler | Registered |
| `0C19` | H100i RGB PLATINUM SE | cooler | Registered |
| `0C1A` | LIGHTING NODE CORE | lights | Registered |
| `0C1C` | COMMANDER CORE | cooler | Registered |
| `0C1D` | COMMANDER CORE (other version) | — | — |
| `0C1E` | LS100 SMART LIGHTING CONTROLLER | lights | — |
| `0C20` | H100i RGB PRO XT | cooler | Registered |
| `0C21` | H115i RGB PRO XT | cooler | Registered |
| `0C22` | H150i RGB PRO XT | cooler | Registered |
| `0C23` | LT100 | lights | Registered |
| `0C29` | H60i RGB PRO XT | cooler | — |
| `0C2A` | COMMANDER CORE XT | cooler | Registered |
| `0C2D` | H100i RGB PRO XT | Control refused | Registered |
| `0C30` | H60i RGB PRO XT | cooler | Registered |
| `0C32` | COMMANDER CORE | cooler | Registered |
| `0C33` | ELITE LCD pump cap | screen | — |
| `0C35` | H100i ELITE RGB | cooler | Registered |
| `0C36` | H115i ELITE RGB | cooler | Registered |
| `0C37` | H150i ELITE RGB | cooler | Registered |
| `0C39` | ELITE LCD pump cap | screen | — |
| `0C3C` | COMMANDER CORE (other version) | — | — |
| `0C3D` | COMMANDER CORE (other version) | — | — |
| `0C3E` | COMMANDER CORE (other version) | — | — |
| `0C3F` | iCUE LINK SYSTEM HUB | cooler | Registered |
| `0C40` | H100i ELITE RGB White | cooler | Registered |
| `0C41` | H150i ELITE RGB White | cooler | Registered |
| `0C42` | XC7 RGB ELITE LCD | screen | Registered |
| `0C43` | XD5/XD6 ELITE LCD | screen | — |
| `0C4E` | iCUE LINK AIO LCD (also TITAN LCD) | screen | — |
| `0C55` | NAUTILUS LCD CAP | screen | Registered |
| `0C56` | COMMANDER DUO | cooler | Registered |
| `0C57` | NAUTILUS LCD CAP | screen | Registered |
| `1B02` | K90 | — | — |
| `1B04` | Raptor K50 | — | — |
| `1B06` | M95 | — | — |
| `1B07` | K65 | — | — |
| `1B08` | K95 | — | — |
| `1B09` | K70 | — | — |
| `1B11` | K95 RGB | keys, lights | Registered |
| `1B12` | M65 RGB | lights | — |
| `1B13` | K70 RGB | keys, lights | Registered |
| `1B14` | SABRE RGB OPTICAL (first version) | lights | — |
| `1B15` | STRAFE (red, first version) | lights | — |
| `1B17` | K65 RGB | keys, lights | Registered |
| `1B19` | SABRE RGB LASER | lights | — |
| `1B1B` | Gaming H2100 | USB version and button activity with a matching HID collection | — |
| `1B1C` | VOID USB | lights, meter | — |
| `1B1D` | Gaming H1500 | USB version and button activity with a matching HID collection | — |
| `1B1E` | SCIMITAR RGB | keys, lights | Registered |
| `1B20` | STRAFE RGB | keys, lights | Registered |
| `1B22` | KATAR | lights | — |
| `1B23` | VOID WIRELESS | lights, meter | — |
| `1B25` | VOID WIRELESS | lights, meter | — |
| `1B27` | VOID WIRELESS | lights, meter | — |
| `1B29` | VOID USB | lights, meter | — |
| `1B2A` | VOID USB | lights, meter | — |
| `1B2D` | K95 RGB PLATINUM | keys, lights | Registered |
| `1B2E` | M65 PRO RGB | keys, lights | Registered |
| `1B2F` | SABRE RGB | lights | — |
| `1B32` | SABRE RGB OPTICAL | lights | — |
| `1B33` | K70 LUX RGB | keys, lights | Registered |
| `1B34` | GLAIVE RGB | keys, lights | Registered |
| `1B35` | DARK CORE RGB | meter | — |
| `1B36` | K70 LUX | keys, lights | Registered |
| `1B37` | K65 LUX RGB | lights | — |
| `1B38` | K70 RGB RAPIDFIRE | keys, lights | Registered |
| `1B39` | K65 RGB RAPIDFIRE | keys, lights | Registered |
| `1B3A` | K70 RAPIDFIRE (red) | lights | — |
| `1B3B` | MM800 RGB POLARIS | lights | Registered |
| `1B3C` | HARPOON RGB | lights | — |
| `1B3D` | K55 RGB | keys, lights | Registered |
| `1B3E` | SCIMITAR PRO RGB | keys, lights | Registered |
| `1B3F` | K68 (red) | lights | — |
| `1B40` | K63 | lights | — |
| `1B41` | K66 | meter | — |
| `1B44` | STRAFE (red) | lights | — |
| `1B45` | K63 WIRELESS | meter | — |
| `1B48` | STRAFE RGB MK.2 | keys, lights | Registered |
| `1B49` | K70 RGB MK.2 | keys, lights | Registered |
| `1B4B` | DARK CORE RGB SE | keys, meter | Registered |
| `1B4C` | IRONCLAW RGB WIRELESS | keys, lights, meter | Registered |
| `1B4F` | K68 RGB | keys, lights | Registered |
| `1B50` | K63 WIRELESS receiver | meter | — |
| `1B51` | DARK CORE RGB SE receiver | keys, meter | Registered |
| `1B55` | K70 RGB MK.2 LOW PROFILE | keys, lights | Registered |
| `1B5A` | M65 RGB ELITE | keys, lights | Registered |
| `1B5C` | NIGHTSWORD RGB | keys, lights | Registered |
| `1B5D` | IRONCLAW RGB | keys, lights | Registered |
| `1B5E` | HARPOON RGB WIRELESS | keys, lights, meter | Registered |
| `1B62` | K57 RGB WIRELESS receiver | meter | — |
| `1B64` | DARK CORE RGB receiver | meter | — |
| `1B65` | HARPOON RGB WIRELESS receiver | meter | Registry only |
| `1B66` | SLIPSTREAM receiver of the IRONCLAW RGB WIRELESS | meter | — |
| `1B6B` | K70 RGB MK.2 SE | keys, lights | Registered |
| `1B6E` | K57 RGB WIRELESS | keys, lights, meter | Registered |
| `1B70` | M55 RGB PRO | keys, lights | Registered |
| `1B73` | K70 RGB TKL | keys, lights | Registered |
| `1B74` | GLAIVE RGB PRO | keys, lights | Registered |
| `1B75` | HARPOON RGB PRO | keys, lights | Registered |
| `1B79` | SABRE RGB PRO | keys, lights | Registered |
| `1B7A` | SABRE PRO CS | keys, lights | Registered |
| `1B7C` | K100 | keys, lights | Registered |
| `1B7D` | K100 | keys, lights | Registered |
| `1B7E` | DARK CORE RGB PRO SE | keys, lights, meter | Registered |
| `1B7F` | DARK CORE RGB PRO SE receiver | meter | Registered |
| `1B80` | DARK CORE RGB PRO | keys, lights, meter | Registered |
| `1B81` | DARK CORE RGB PRO receiver | meter | Registered |
| `1B82` | K95 RGB PLATINUM SE | lights | — |
| `1B83` | K60 PRO (one colour) | — | — |
| `1B89` | K95 RGB PLATINUM XT | keys, lights | Registered |
| `1B8B` | SCIMITAR RGB ELITE | keys, lights | Registered |
| `1B8C` | K63 WIRELESS | meter | — |
| `1B8D` | K60 RGB PRO SE | keys, lights | — |
| `1B8E` | iCUE NEXUS | Optional dashboard and touch | Registered |
| `1B8F` | K63 WIRELESS receiver | meter | — |
| `1B93` | KATAR PRO | keys, lights | Registered |
| `1B94` | KATAR PRO WIRELESS receiver | meter | Registered |
| `1B98` | SABRE RGB PRO WIRELESS | keys, lights, meter | Registered |
| `1B9B` | MM700 RGB | lights | Registered |
| `1B9E` | M65 RGB ULTRA | keys, lights | Registered |
| `1BA0` | K60 RGB PRO | keys, lights | Registered |
| `1BA1` | K55 RGB PRO XT | keys, lights | Registered |
| `1BA4` | K55 PRO RGB | keys, lights | Registered |
| `1BA5` | K68 (red, SHADOW) | lights | — |
| `1BA6` | SLIPSTREAM WIRELESS receiver | meter | Registered |
| `1BAB` | K100 AIR WIRELESS | keys, lights, meter | Registered |
| `1BAC` | KATAR PRO XT | keys, lights | Registered |
| `1BAD` | K60 RGB PRO LP | keys, lights | Registered |
| `1BAF` | K65 RGB MINI | keys, lights | Registered |
| `1BB2` | DARKSTAR RGB WIRELESS | keys, lights, meter | Registered |
| `1BB3` | K70 RGB PRO | keys, lights | Registered |
| `1BB5` | M65 RGB ULTRA WIRELESS | keys, lights, meter | Registered |
| `1BB6` | K70 PRO MINI WIRELESS | keys, lights, meter | Registered |
| `1BB8` | NIGHTSABRE WIRELESS | keys, lights, meter | Registered |
| `1BB9` | K70 RGB TKL CHAMPION SERIES | keys, lights | Registered |
| `1BBA` | KATAR PRO V2 | — | — |
| `1BC0` | K70 MAX | keys, lights | Registered |
| `1BC3` | K65 RGB MINI | keys, lights | Registered |
| `1BC4` | K70 RGB PRO | keys, lights | Registry only |
| `1BC5` | K100 | keys, lights | Registered |
| `1BC6` | K70 RGB PRO | keys, lights | Registered |
| `1BC7` | K60 RGB PRO TKL | — | — |
| `1BC9` | MM700 3XL RGB | lights | Registered |
| `1BCF` | K65 RGB MINI | keys, lights | Registered |
| `1BD3` | K70 PRO MINI WIRELESS | keys, lights, meter | — |
| `1BD4` | K70 RGB PRO | keys, lights | Registered |
| `1BD6` | M65 RGB ULTRA WIRELESS | keys, lights, meter | Registered |
| `1BD7` | K65 PRO MINI | keys, lights | Registered |
| `1BDB` | SCIMITAR RGB ELITE WIRELESS | keys, lights, meter | Registered |
| `1BDC` | SLIPSTREAM WIRELESS receiver | meter | Registered |
| `1BE3` | SCIMITAR RGB ELITE | keys, lights | Registered |
| `1BED` | K60 RGB PRO TKL | — | — |
| `1BF0` | M75 | keys, lights | Registered |
| `1BF1` | M75 WIRELESS | keys, lights, meter | Registered |
| `1BF2` | M75 AIR WIRELESS | keys, lights, meter | Registered |
| `1BFB` | M55 WIRELESS | keys, lights, meter | — |
| `1BFD` | K70 CORE RGB | keys, lights | Registered |
| `1BFE` | K55 CORE RGB | keys, lights | Registered |
| `1BFF` | K70 CORE RGB | keys, lights | Registered |
| `1C00` | LINK TM USB DONGLE (AXi power supplies) | AXi serial meter | Registered |
| `1C02` | AX1500i | AX1500i serial meter | — |
| `1C03` | HX550i | meter | — |
| `1C04` | HX650i | meter | — |
| `1C05` | HX750i | meter | Registered |
| `1C06` | HX850i | meter | Registered |
| `1C07` | HX1000i | meter | Registered |
| `1C08` | HX1200i | meter | Registered |
| `1C09` | RM550i | meter | — |
| `1C0A` | RM650i | meter | — |
| `1C0B` | RM750i | meter | — |
| `1C0C` | RM850i | meter | Registered |
| `1C0D` | RM1000i | meter | Registered |
| `1C11` | AX1600i | AX1600i WinUSB meter | — |
| `1C1E` | HX1000i (2022) | meter | Registered |
| `1C1F` | HX1500i | meter | Registered |
| `1C23` | HX1200i (ATX 3.1) | meter | Registered |
| `1C27` | HX1200i (ATX 3.1, second version) | meter | Registered |
| `1D00` | OBSIDIAN 1000D (built-in COMMANDER PRO) | cooler | Registered |
| `1D04` | SPEC-OMEGA RGB (built-in LIGHTING NODE PRO) | lights | Registered |
| `1D0D` | XENEON EDGE | Local dashboard preset only | Registered |
| `2A00` | VIRTUOSO MAX WIRELESS | — | — |
| `2A01` | VIRTUOSO MAX WIRELESS (Xbox) | — | — |
| `2A02` | VIRTUOSO MAX WIRELESS receiver | lights, meter | Registered |
| `2A03` | VIRTUOSO MAX WIRELESS receiver (Xbox) | lights, meter | Registered |
| `2A05` | VOID MAX WIRELESS V2 receiver (Xbox) | lights, meter | Registered |
| `2A07` | VOID WIRELESS V2 | — | — |
| `2A08` | VOID WIRELESS V2 receiver | lights, meter | Registered |
| `2A09` | VOID WIRELESS V2 | — | — |
| `2A0B` | HS80 MAX WIRELESS (Xbox) | — | — |
| `2A0C` | HS80 MAX WIRELESS receiver (Xbox) | keys, lights, meter | Registered |
| `2A0E` | HS80 MAX WIRELESS | — | — |
| `2A0F` | HS80 MAX WIRELESS receiver | keys, lights, meter | Registered |
| `2A10` | VOID MAX WIRELESS V2 | — | — |
| `2A12` | VOID MAX WIRELESS V2 receiver | lights, meter | Registered |
| `2A13` | HS35 v3 WIRELESS receiver | USB version and button activity with a matching HID collection | — |
| `2A1A` | HS80 MAX V2 WIRELESS receiver | keys, lights, meter | Registered |
| `2A1B` | HS80 MAX V2 WIRELESS | — | — |
| `2B00` | SLIPSTREAM WIRELESS receiver | meter | Registered |
| `2B01` | K70 CORE TKL | keys, lights | Registered |
| `2B02` | K70 CORE TKL WIRELESS | keys, lights, meter | Registered |
| `2B03` | M55 | keys, lights | Registered |
| `2B04` | MAKR 75 | keys, lights, meter | Registered |
| `2B05` | K55 CORE RGB | keys, lights | Registered |
| `2B07` | K65 PLUS WIRELESS receiver | meter | Registered |
| `2B08` | M75 WIRELESS | keys, lights, meter | Registered |
| `2B0A` | K70 CORE RGB | keys, lights | Registered |
| `2B0C` | GALLEON 100 SD | keys, lights | Registered |
| `2B0D` | VANGUARD 96 | keys, lights | Registered |
| `2B0E` | VANGUARD 96 PRO | keys, lights | Registered |
| `2B0F` | VANGUARD 96 WIRELESS | keys, lights, meter | Registered |
| `2B10` | K65 PLUS WIRELESS | keys, lights, meter | Registered |
| `2B11` | K65 PLUS WIRELESS | keys, lights, meter | Registry only |
| `2B14` | K70 PRO TKL | keys, lights | Registered |
| `2B1B` | SLIPSTREAM WIRELESS V2 receiver | meter | Registered |
| `2B1C` | NIGHTSWORD V2 WIRELESS | keys, lights, meter | Registered |
| `2B20` | K55 CORE TKL RGB | keys, lights | Registered |
| `2B21` | VANGUARD 99 AIR | keys, lights, meter | Registered |
| `2B22` | SCIMITAR ELITE WIRELESS SE | keys, lights, meter | Registered |
| `2B23` | K65 PLUS WIRELESS | keys, lights, meter | Registered |
| `2B25` | SABRE V2 PRO CF | meter | Registered |
| `2B28` | SABRE V2 PRO | meter | Registered |
| `2B29` | SABRE V2 PRO MG | meter | Registered |
| `2B2A` | SABRE V2 PRO receiver | meter | Registered |
| `2B2E` | HARPOON V2 WIRELESS | meter | Registered |
| `2B31` | CLIPPER PRO MINI 60 | keys, lights | Registered |
| `2B32` | IRONCLAW WIRELESS SE | keys, lights, meter | Registered |
| `2B34` | SABRE V2 PRO MG receiver | meter | Registered |
| `2B35` | SABRE V2 PRO CF receiver | meter | Registered |
| `2B42` | SABRE V3 PRO receiver | meter | Registered |
| `2B43` | SABRE V3 PRO | keys, lights, meter | Registered |

## SCUF

Vendor `2E95` has a separate driver for battery, charging and opt-in controller settings on `3A05`, `3A08`, `434D`, `434E`. These IDs are outside the Corsair counts.
