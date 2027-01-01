# Inspect Advantech AIMB-788 fans on Windows

**Read only.** This optional native Windows tool can inspect the logical system fan or list the fan speeds and labels available through SUSI. It runs once, separately from the noCUE service. It cannot set a duty, change modes, raise a minimum or modify thermal protection. No vendor binaries, drivers or headers are included.

Advantech [lists SUSI 4.2.23334 for the AIMB-788 on 64-bit Windows 10 and 11](https://www.advantech.com/en-us/support/details/software-api?id=1-28XMPGA). Availability of each fan function depends on the board and firmware. Only the simulated API has been tested here. The build against the board SDK and readings from a physical board remain unverified.

## Build with an existing SDK

Use a trusted, matching AIMB-788 SUSI installation and x64 Visual Studio Developer PowerShell. In a writable copy of this folder, supply the local SDK include directory and full path to the matching x64 import library when prompted.

```powershell
$include = Read-Host 'Directory containing Susi4.h'
$library = Read-Host 'Full path to the x64 SUSI import library'
cl /nologo /std:c++17 /EHsc /W4 "/I$include" main.cpp "$library" /Fe:nocue-susi.exe /link /DEPENDENTLOADFLAG:0xA00
```

Use the vendor header and library as a pair. If a declaration is missing, stop and check the SDK version. The program uses the SDK's declarations throughout. On Windows 10 version 1607 and later the [linker option](https://learn.microsoft.com/en-us/cpp/build/reference/dependentloadflag?view=msvc-170) restricts direct DLL imports to the [application and system directories](https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexa). Run from a trusted directory where the matching official x64 runtime is available through one of those locations. Windows loads imports at launch. Leave the tool unused if the matching runtime is missing or Windows blocks it.

## Inspect

On the intended board, the following command explicitly permits SUSI reads.

```powershell
.\nocue-susi.exe inspect AIMB-788 --read-only
```

All three commands require a recognized Advantech manufacturer string, the exact model `AIMB-788` and a readable BIOS version. The `inspect` command checks Smart Fan capabilities, settings and speed for the logical `SUSI_ID_HWM_FAN_SYSTEM` only. It checks the selected temperature ID before querying that sensor. The active settings must agree across two reads. RPM is measured speed. The automatic PWM values are raw configuration fields. They do not measure live duty. The temperature limits use tenths of a kelvin as in the [SUSI4 API manual, sections 3.1, 3.2 and 3.8](https://advdownload.advantech.com/productfile/Downloadfile3/1-2J0SKQT/SUSI4_User_Manual.pdf#page=62).

### List speeds and labels

```powershell
.\nocue-susi.exe inventory AIMB-788 --read-only
```

Use `inventory` even if Smart Fan settings are unavailable. It reports the raw platform revision, controller firmware, library and driver versions where available. It then reads the ten logical speed IDs once each, skipping unsupported IDs. See [SUSI4 tables 1 and 4](https://advdownload.advantech.com/productfile/Downloadfile3/1-2J0SKQT/SUSI4_User_Manual.pdf#page=25).

For each usable speed it reports separate sensor and control labels via the [name selectors in Advantech’s header](https://github.com/ADVANTECH-Corp/node-susi/blob/77ff35d5f2c530dfda701eb4ad00afee9a25e7ff/Susi4.h). Missing selectors or unsupported labels appear as `unavailable`. A control label alone does not establish Smart Fan support. The command reads no Smart Fan settings.

### Check both reports together

```powershell
.\nocue-susi.exe diagnose AIMB-788 --read-only
```

`diagnose` checks for one matching pair of sensor and control labels per header, including the logical system fan. If a label is missing, duplicated or inconsistent, it stops before reading Smart Fan settings. Use `inventory` alone to see what the SDK provides. Without independent speeds, the labels are the firmware's own description of the connectors.

With consistent labels, the tool checks system fan settings and compares its speed with the inventory. A difference above 5% fails the check. Repeat at steady speed. The report flags inactive automatic control, a zero minimum or support for a low stop threshold. These are reasons to review the firmware settings. The tool cannot verify recovery after a failure or decide which physical fan is safe to control.

### Compare with independent readings

The [AIMB-788 manual, section 2.5](https://advdownload.advantech.com/productfile/Downloadfile2/1-2D2HZXE/AIMB-788_User_Manual_Ed.1.pdf#page=28) shows one CPU and three system fan headers. If you have independent, simultaneous RPM readings for **all four** at steady speed, supply them in order of CPUFAN1, SYSFAN1, SYSFAN2 and SYSFAN3. The following numbers are examples. Omit the comparison when readings are missing. Leave the fans connected and their settings unchanged.

```powershell
.\nocue-susi.exe inspect AIMB-788 --read-only --compare-rpm 900 720 1210 1800
```

For `inspect`, a speed within 5% of exactly one system reading and outside the CPU range passes this optional check.

```powershell
.\nocue-susi.exe inventory AIMB-788 --read-only --compare-rpm 900 720 1210 1800
```

For `inventory`, exactly four distinct logical fans must each match a different header by speed within 5%. Each speed must match only one header. Both labels must spell out the matching header exactly, ignoring trailing spaces. CPUFAN1 must correspond to the CPU ID. A second CPU ID, missing labels, duplicate channels or ambiguous speeds fail the comparison. The tolerance is a diagnostic heuristic. Stale readings and wiring differences can mislead it. **A match never verifies a connector or permits control.**

```powershell
.\nocue-susi.exe diagnose AIMB-788 --read-only --compare-rpm 900 720 1210 1800
```

For `diagnose`, both system fan samples must also match the same single independent reading. Other sensors must pass the inventory comparison.

Exit code 0 means the requested checks completed, even when the fan is in manual mode or lacks automatic PWM. Code 1 means the results are incomplete, inconsistent or ambiguous. Discard partial readings. Code 2 means the arguments were invalid and SUSI initialization was skipped. The inspector accepts speeds of 1 to 30,000 RPM, treats automatic PWM fields outside 0 to 100 as uncertain and rejects unrecognized capability bits.

## Why boost is unavailable

The [SUSI4 Smart Fan API](https://advdownload.advantech.com/productfile/Downloadfile3/1-2J0SKQT/SUSI4_User_Manual.pdf#page=64) exposes a whole configuration setter. The [Windows demo guide, section 8.4](https://github.com/ADVANTECH-Corp/SUSI/blob/master/UserManual/SusiDemo4_Demo_Program_Instructions_For_Windows.pdf) describes a low-stop region where a fan can slow further or stop. These sources do not establish which physical header the logical ID selects, how to prove a minimum change preserves every point of the firmware curve, or how to expire a change after a crash. Reading the settings back cannot establish actual duty or guaranteed restoration. There is no write path in this helper. Keep essential cooling independent.

For a future review, record the board revision, BIOS and SUSI versions with both reports. We still need board-specific documentation tying the tachometer and PWM output to the same supplemental header, a boost that preserves automatic cooling and a firmware timeout that restores the original policy even when Windows stops. A bench test on that exact platform must independently verify the fan response and recovery.

## Test without SUSI

From the repository root in x64 Visual Studio Developer PowerShell, build only the simulation. It includes the same inspection logic and a synthetic interface with no write functions. It needs no vendor software or devices.

```powershell
New-Item -ItemType Directory -Force artifacts\board-pwm | Out-Null
cl /nologo /EHsc /std:c++17 /W4 /WX /permissive- /Fo:artifacts\board-pwm\simulation.obj /Fe:artifacts\board-pwm\simulation.exe integrations\board-pwm\tests\simulation.cpp /link /DEPENDENTLOADFLAG:0x800
if ($LASTEXITCODE -eq 0) { .\artifacts\board-pwm\simulation.exe }
```

To simulate an SDK without either label selector, repeat the build with `/DNOCUE_FAKE_NO_LABELS` and run the simulation again.
