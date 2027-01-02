# Keyboard profiles

Open [index.html](index.html) directly in a current desktop browser. Keep `profile.js`, `editor.js` and `style.css` beside it. Both keyboard editors also need [json.js](../json.js) one level above the `keyboard` folder. If you move the editors, copy the whole `integrations` folder. No server, service connection or build step is needed. To try a sample, choose **Import JSON** and open [the two-profile library](fixtures/library.json).

The page works offline. It never installs a hook, sends input, opens hardware, changes Windows settings or edits a live configuration. The manual links open external pages when selected. The optional recorder runs only inside its focused pad, after you choose **Start recording**.

For profile names, static colours and mouse settings stored on selected devices, see [Onboard profiles](#onboard-lighting). That editor also has [offline keyboard drafts](#offline-keyboard-drafts) for red K70s and early 512-colour lighting.

## Remap typing keys in noCUE

Open **Devices → your keyboard → Key assignments** in the desktop app. Choose **Typing keys in one app**, then **Set up remaps** or the pencil. Enter a process name and key pairs, for example `game.exe: J=Left, L=Right`. Review the app and keys, then choose **Turn on**. To stop, choose **Turn off remaps** or quit noCUE.

This is a single temporary map for **all keyboards** while the named program is in front. It accepts up to 16 unmodified inputs, each mapped to one key tap. Use A–Z, 0–9, Left, Right, Up and Down. Modifiers, system keys, chains and swaps are excluded. Windows virtual keys follow your layout. A held key can produce repeated taps. Games that read raw input may ignore them.

noCUE registers only the selected shortcuts with Windows. It does not monitor the typing stream, send these keys to the service or write this map to disk. Remaps turn off when the keyboard or service disconnects, when you lock or switch sessions, and when registration or input fails. The map skips elevated windows. A rapid focus switch can miss a tap while registrations change. Check the assignment row for errors. Avoid mapping the same keys in multiple tools.

## Prepare a PowerToys map in the offline editor

1. If you use PowerToys already, back up its current profile first and import the backup here. See the commands below. Each import adds a separate profile. It does not merge with the current map.
2. In **Windows remaps**, pick a trigger and an output on the diagram or enter their names. The lists include both sides of the modifiers, navigation, punctuation, numpad, F1–F24, media and browser keys. A swap creates two independent rules. Edit or remove each direction separately.
3. Try `Ctrl+Shift+S` as a trigger. You can restrict a shortcut to a process such as `notepad.exe` or require an exact match. A second trigger key follows a comma, as in `Ctrl+K, C`. Outputs can be keys, shortcuts, literal text or **Disable**. Use the names `Comma` and `Equals` for punctuation.
4. Choose **Add remap**. Review each entry, especially any key that will lose its original function. **Download DSC** saves just the displayed Windows map as `keyboard-profile.json`. **Save all profiles** saves every profile, keyboard model and macro note in `nocue-keyboards.json`. Reopen that file with **Import JSON**. The tab has no autosave.
5. For a few changes, use the list as a checklist in [PowerToys Keyboard Manager](https://learn.microsoft.com/windows/powertoys/keyboard-manager). You can also apply a whole map with Microsoft's profile resource below.

**PowerToys must be running with Keyboard Manager enabled.** Its remapping applies to all keyboards in your Windows session. The model selector only changes the manual instructions. Fn layers, sign-in screens, elevated windows and some games may be inaccessible. Windows reserves `Win+L` and `Ctrl+Alt+Delete`. Use the mouse to turn off Keyboard Manager if you lose a key you need.

### Back up, review and apply a PowerToys profile

Use [Microsoft’s Keyboard Manager DSC resource](https://github.com/microsoft/PowerToys/blob/main/doc/dsc/profile-resource.md). The file is the JSON input to `PowerToys.DSC.exe`. It differs from Keyboard Manager’s internal `default.json` and a full DSC configuration document. Avoid copying it into the PowerToys settings directory.

Use [PowerShell 7.3 or later with Windows or Standard argument passing](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_parsing#passing-arguments-that-contain-quote-characters) in the directory containing your downloads. The examples assume a [per-user PowerToys installation](https://learn.microsoft.com/windows/powertoys/dsc-configure/microsoft-dsc). For a machine-wide installation use `$env:ProgramFiles` in place of `$env:LOCALAPPDATA`.

```powershell
$dsc = "$env:LOCALAPPDATA\PowerToys\PowerToys.DSC.exe"
& $dsc modules --resource profile
```

Continue only if the output lists `KeyboardManager`. Otherwise, use the manual editor. Make a fresh backup before editing. Keep this file even if the offline editor cannot import every rule.

```powershell
$backup = & $dsc export --resource profile --module KeyboardManager
if ($LASTEXITCODE -ne 0 -or -not ($backup | ConvertFrom-Json).profile) { throw 'Profile export failed.' }
$backup | Out-File -LiteralPath .\keyboard-before.json -Encoding utf8 -NoClobber -ErrorAction Stop
```

Import `keyboard-before.json` and make your changes. Review the downloaded file, then compare it with the active profile. A false result from `test` usually means that the profiles differ.

```powershell
$map = Get-Content -LiteralPath .\keyboard-profile.json -Raw -Encoding utf8
$map
& $dsc test --resource profile --module KeyboardManager --input $map
```

**Applying replaces every existing PowerToys remap.** Missing rules will be removed. Only run the next command for a file you trust and have reviewed. Large maps may exceed the Windows command-line limit. Avoid passing sensitive text on a command line or storing it in a profile.

```powershell
& $dsc set --resource profile --module KeyboardManager --input $map
```

To roll back, first turn off Keyboard Manager, review your original backup, then restore it with the same command using `keyboard-before.json` as the input file. Re-enable Keyboard Manager when ready.

### Import limits

The editor accepts UTF-8 JSON in [PowerToys DSC format](fixtures/powertoys.json) or the [noCUE keyboard library format](fixtures/library.json). It refuses unsupported fields, raw virtual-key numbers, program or URL launches, duplicate triggers in the same scope, and invalid combinations. A failed import leaves the current library intact. The editor blocks empty DSC downloads because applying an empty profile clears all remaps.

A library can contain up to 32 profiles, 512 remaps and 128 macro notes per profile, with a total formatted size of 1 MiB. Insertion text is limited to 4096 UTF-16 units. Use only trusted profiles. Text is stored in the clear, and shortcuts can have immediate effects.

## Macros and onboard profiles

### Record, review and assign a macro

1. In noCUE, select a supported extra button under **Devices → Key assignments**, then **Open macro recorder**. In the offline editor choose **Macros & onboard profiles**. You can also open this tab from the local keyboard editor without running noCUE.
2. Optionally check **Include mouse movement inside the pad**. Press **Start recording**. Only while the pad displays **Recording** and has focus, enter the sequence. Keep passwords and private information out. Key positions can reveal what you type.
3. Press **Esc** or **Stop & review** before 30 seconds. **Discard**, Tab, losing focus, hiding the tab or recording indicator, or exceeding the time or step limit discards the take and leaves any existing draft alone. Each take needs a new Start. The pad records press and release times. It skips auto-repeat, composition, clicks and unsupported keys. Alt and Windows keys end a take. Enter system or function keys manually if needed.
4. Review the editable draft. Choose playback, give the button a label, then choose **Add macro**. This keeps it in the tab. **Save all profiles** downloads the library as plain JSON. Only choose **Copy** if you want the sequence on your clipboard.
5. Paste the copied sequence into noCUE’s **Shortcut or macro** dialog and choose **Save** to assign it. Keep noCUE running in the tray. **Stop all macros** cancels playback, including pauses. Disconnecting the trigger device or service, locking Windows or changing the assignment also stops a running macro.

### Edit a sequence

| Example | Playback |
| --- | --- |
| `Ctrl+Shift+S` | Hold the chord until the trigger is released. |
| `once: A` | Send a single tap. Multi-step sequences play once by default. |
| `3x: Ctrl+C, 200ms, Ctrl+V` | Play three passes. The range is 2–100. Press the trigger again to stop early. |
| `hold: Down Shift, A, 80ms, Up Shift` | Repeat until release. A dial that reports a click plays one pass. |
| `toggle: Move 20 -5, 500ms, Move -20 5, 500ms` | Repeat until the next press. Hold and toggle stop after five minutes. |

Each pass releases any keys left down. Mouse moves are relative, up to 2048 units per axis per step. Positive values move right and down. Recording groups movement over 50 ms intervals inside the pad. Pointer acceleration, scaling and screen edges affect playback. No absolute positions or mouse buttons are saved.

### Onboard controls

Choose the exact model for manual instructions. Each named profile can have its own sequence list. Profile names and button labels are notes. They do not automatically bind keys or select hardware slots.

- **In noCUE**, if the browser blocks clipboard access, copy the selected sequence manually. See [Key assignments](../../docs/COMPATIBILITY.md#key-assignments).
- **On the keyboard**, confirm hardware mode and the intended profile. Another controller can put the keyboard into software mode, which changes how these controls work. If you cannot confirm the mode, skip manual recording. Follow the model guide and enter the keys yourself. Saving may replace the existing assignment. The keyboard controls timing and available destinations.
- **In PowerToys**, literal text is supported. Timed sequences and model notes stay out of the DSC export. No file from this editor should be loaded into a keyboard or firmware tool.

| Exact model | What Corsair documents |
| --- | --- |
| [K100 RGB](https://help.corsair.com/hc/en-us/articles/360050055212-How-to-Set-up-the-iCUE-control-wheel-of-your-K100-RGB-keyboard) | The control wheel records to G-keys. The [quick start guide](https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/NA_K100_RGB_Mechanical_QSG_AC.pdf#page=3) distinguishes onboard and software profiles. |
| [K70 MAX](https://www.corsair.com/uk/en/explorer/gamer/keyboards/k70-max/) | The profile switch and Windows Lock key control profile choice and macro recording. Tournament Mode disables custom macros. |
| [K70 CORE](https://www.corsair.com/uk/en/explorer/gamer/keyboards/k70-core/) and [K70 PRO TKL](https://www.corsair.com/uk/en/explorer/gamer/keyboards/k70-pro-tkl/) | Fn+F2 cycles hardware profiles. Corsair documents programming through iCUE. |
| [VANGUARD 96](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-96/) and [VANGUARD PRO 96](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-pro-96/) | Fn+F2 selects profiles and Fn+M records. An empty recording can clear a key. [Corsair Web Hub](https://www.corsair.com/uk/en/explorer/release-notes/webhub/webhub-v11431/) supports separate hardware profile exports and imports. Open the [vendor tool](https://www.corsair.com/web-hub) only when the keyboard is free of other controllers. |

Use US letter positions, digits, named punctuation such as Comma or Equals, F1–F24, arrows, Ctrl, Shift, Alt, Win, Enter, Esc, Tab, Space, Backspace, Insert, Delete, Home, End, PageUp and PageDown. Prefix right-side modifiers with R, as in RShift. Win+L and Ctrl+Alt+Delete are reserved. A macro accepts up to eight distinct keys per chord, 256 steps and 4096 bytes. Each pause can be up to 60 seconds, with five minutes of pauses in total across counted passes.

## Onboard lighting

[Open the profile editor](onboard.html) to rename a profile or slot, paint individual keys and zones, or adjust mouse sensitivity, default stage, lift distance and angle snapping. It runs locally and only reads and downloads JSON files. The separate [command-line tool](onboard.py) reads, saves and restores these settings on the device. Macro assignments, profile IDs, animated effects, firmware and active modes stay outside the write path.

**Experimental.** Tested with simulated devices only. A failed or interrupted write can leave names, colours or mouse settings partly changed. Start with the offline sample. Avoid repeated saves, keep recovery files and use a direct USB connection with stable power.

The command-line utility recognises 13 keyboard and seven mouse product IDs. Only the original K95 RGB offers three slots. Every other listed model has one.

| Corsair product ID | Keyboard | Stored lighting | Accepted 3.x version |
| --- | --- | --- | --- |
| `1B17` / `1B37` / `1B39` | K65 RGB / K65 LUX RGB / K65 RGB RAPIDFIRE | RGB | 3.08 |
| `1B13` / `1B33` / `1B38` | K70 RGB / K70 LUX RGB / K70 RGB RAPIDFIRE | RGB | 3.08 |
| `1B11` | Original K95 RGB | RGB | 3.08 |
| `1B4F` | K68 RGB | RGB | 3.24 |
| `1B20` | Original STRAFE RGB | RGB | 3.08 |
| `1B40` / `1B3F` | Wired K63 / K68 | Red brightness | 3.08 |
| `1B15` / `1B44` | STRAFE red, first / second version | Red brightness | 3.08 |

| Corsair product ID | Mouse | Static zones | DPI range | Accepted 3.x version |
| --- | --- | --- | --- | --- |
| `1B2E` | M65 PRO RGB | 2 | 100–12,000 | 3.06 |
| `1B1E` | Original SCIMITAR RGB | 4 | 100–12,000 | 3.04 |
| `1B12` | Original M65 RGB | 2 | 100–8,200 | 3.02 |
| `1B14` | SABRE RGB OPTICAL, first version | 3 | 100–6,400 | 3.02 |
| `1B19` | SABRE RGB LASER | 3 | 100–8,200 | 3.02 |
| `1B2F` | SABRE RGB | 3 | 100–10,000 | 3.04 |
| `1B32` | SABRE RGB OPTICAL, second version | 3 | 100–6,400 | 3.04 |

Check **Device Manager → Properties → Details → Hardware Ids** for `VID_1B1C` and the exact `PID`. Model suffixes matter. In addition to the specific 3.x releases above, the tool accepts firmware 1.20–2.xx. The wired K63, both K68 models and STRAFE red `1B44` can also use the same storage format from 1.00. The tool requires a stable USB serial number and a single matching vendor collection on interface 1 with 65-byte input and output reports. The mouse identification reply must match the known layout byte 1. It will stop if the device is busy or returns unexpected data. Leave cooling services running. If necessary use another computer free of lighting controllers.

### Offline keyboard drafts

Open [onboard.html](onboard.html) with `legacy.js`, `onboard.js`, `onboard.css` and `style.css` in the same folder and [json.js](../json.js) in its parent folder. Choose an **Offline keyboard**, choose **ANSI** or **ISO**, then select **Start offline draft**. No device, Python installation or backup is needed.

| Keyboard | Product ID | Draft contents |
| --- | --- | --- |
| K70 LUX red / K70 RAPIDFIRE red | `1B36` / `1B3A` | Firmware 3.08, slot 1 only. Profile name, slot name and red brightness from 0 to 255 per key. |
| K65 RGB / K70 RGB / original K95 RGB | `1B17` / `1B13` / `1B11` | A 512-colour lighting frame with eight levels per channel. |
| First STRAFE red | `1B15` | The same packed frame with eight levels of red. Green and blue stay dark. |

- Drag **Red brightness** or choose a **Brush** colour. Paint individual keys, **Paint WASD** or **Paint all**. Shift + click samples a key. **Undo** reverses one action and **Reset** returns to the opened draft. Each K70 name accepts up to 15 printable UTF-16 units.
- To preview an existing keyboard layout at reduced colour depth, start a draft first and choose **Copy colours from backup or draft**. Only matching keys change. Red drafts take the brightest RGB channel. When a colour falls between levels, the brush shows the requested value and its preview. The preview estimates brightness on screen.
- **Download draft** saves `nocue-<product ID>-draft.json`. Choose **Open backup or draft** to continue editing it later. You can download a file unchanged to check a round trip. The page has no autosave.

**Drafts are offline only.** A draft has no device identity, commands or recovery information. The editor blocks copying drafts into device backups. The Python utility rejects drafts for review, save and restore. Normal slot backups for the same RGB and STRAFE product IDs keep their original precision and export rules.

#### Draft file format

`nocue/legacy-lighting/1` is a noCUE JSON format for local editing. All drafts carry `format`, `pid` and `layout` (`ANSI` or `ISO`). Key positions come from the editor. Entries outside the visible layout survive editing.

- Red K70 drafts add `firmware` (`"0308"`), `slot` (`1`), `names` (`profile` and `slot`) and `brightness` (144 integers from 0 to 255). These are logical key addresses. The draft leaves out transport padding and hidden colour channels.
- Packed drafts add only `packed`, an array of 216 bytes. The red, green and blue planes each take 72 bytes. A channel value uses its top three bits as the level. The stored code is seven minus that level. Each byte holds the even address in its low nibble and the following odd address in its high nibble. Both codes must be 0–7. STRAFE red requires `0x77` for every green and blue byte. Decoding maps the levels evenly from 0 to 255 so encoding the result reproduces every original byte.

The [model list](../../crates/legacy/src/model.rs), [key layout](../../crates/legacy/src/layout.rs) and [lighting format](../../crates/legacy/src/lights.rs) provide the protocol facts. A packed frame previews static lighting only. Older onboard storage still needs a separate, verified transfer method.

### Try a sample

In the installed 0.4.0 preview, choose **Settings → Audio and onboard profiles → Edit profiles**. You can also open [onboard.html](onboard.html) directly. Choose **Try a K95 RGB** for a keyboard slot or **Try an M65 PRO RGB** for mouse settings. These samples need no Python or connected device. Exported sample edits are for offline review only.

To generate sample files for other supported devices, use Windows CPython 3.10 or later with its standard library. Copy the whole `integrations` folder to a writable location so that `../json.js` stays available, or use absolute paths for the JSON files. For example, in PowerShell from `integrations\keyboard`, run

```powershell
python -B onboard.py demo 1B11 3 sample.json
python -B onboard.py demo 1B2E 1 mouse.json
python -B onboard.py demo 1B40 1 red.json
```

Open [onboard.html](onboard.html), choose **Open backup or draft**, and select `sample.json`, `mouse.json` or `red.json`.

- **Profile name** is shared by all slots. **Slot name** belongs only to the selected slot. Each accepts up to 15 printable UTF-16 units. A shared rename requires the additional word `PROFILE` in the confirmation phrase.
- **Paint** a key or zone with the brush. Shift + click samples a colour. **Copy colours from another backup** matches physical key positions or mouse zone and stage numbers. The keyboard labels follow US positions, with extra ISO keys where present. A numbered zone can be in a different place on another mouse. Check the preview.
- **Red brightness** replaces the RGB brush on the four red keyboards. Set a level from 0 to 255 and paint individual keys. Firmware may display fewer distinct levels. Copying from an RGB board takes the highest of the three colour values. Hidden green and blue data on the target are preserved on both save and restore.
- **Mouse settings** lets you edit X and Y separately for Sniper and up to five enabled stages within the range in the table. **Copy DPI from another mouse** transfers only X and Y on stages enabled on both mice. If any transferred value exceeds the target’s range, the entire copy is skipped and your edits remain intact. A colour-only edit to a DPI stage preserves its X and Y. Disabled stages and the enable mask stay untouched.
- **Default DPI stage** can be any enabled stage from DPI1 through DPI5. A saved Sniper default stays read-only so the tool can safely put back the original settings. **Lift distance** uses five device levels from low to high. **Angle snapping** is either on or off. Changing any of these three settings adds `SETTINGS` to the confirmation phrase. Review the exact change before typing it.
- **Undo** reverses one operation. **Export edits** downloads `paint.json`. Review the downloaded file offline with

```powershell
python -B onboard.py review "$HOME\Downloads\paint.json"
```

Sample edits cannot be applied to hardware. A real edit contains a copy of the original slot data, including device and profile fingerprints and the saved names. Keep these files private. Version 1 keyboard files still work for colours and leave names untouched. Version 2 mouse files still support names, colours and X/Y DPI. They cannot change the default stage, lift distance or snapping. To edit these settings, read the mouse again to create a version 3 backup. If a previously read setting has changed, make a fresh backup before editing.

### Read, save and recover a real slot

1. Connect exactly one device with the selected ID. Substitute your own ID and slot below. **Read** checks the model, layout and firmware, then reads all supported settings twice. The backup contains the selected slot and the shared profile name.
2. Open the new `slot.json`, make edits and export. Use the actual download path throughout. Check the product, slot, fingerprint and every changed value in the preview.

```powershell
python -B onboard.py read 1B33 1 slot.json
# Edit slot.json in onboard.html and export your changes before continuing.
python -B onboard.py review "$HOME\Downloads\paint.json"
python -B onboard.py save "$HOME\Downloads\paint.json" --backup before.json
```

3. **Save** rereads the device, rejects stale edits, creates and verifies a new recovery file and asks for the exact phrase shown on the console. Only confirm if the details match. Keep the device connected until verification finishes. The tool rereads every captured setting and checks adjacent slots and profile IDs. It never retries a failed write. A save can change the stored colours without immediately changing live software lighting. Some keyboards display fewer shades.
4. If verification fails, keep both backups. Read again to a new filename. To put back the editable settings of the original slot, use the matching recovery file. Review any shared profile rename before confirming. **Restore** also requires a fresh backup, review, typed confirmation and readback. Stop if the device or profile has changed unexpectedly.

```powershell
python -B onboard.py restore before.json --backup current.json
```

If a version 3 mouse backup has a different default DPI stage, lift distance or angle snapping setting, the normal restore stops before writing. To restore those settings too, review the preview and use the explicit option below. Use a new recovery filename. Confirmation must include `SETTINGS`. A changed enable mask or an unfamiliar reply format prevents restoration even with this option.

```powershell
python -B onboard.py restore before.json --backup current-mouse.json --mouse-settings
```

### Protocol evidence and limits

The project checked the [listed firmware versions](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/FIRMWARE.unsigned) against the [NXP transport](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/usb_nxp.c) and [device exceptions](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/usb.h#L236-L288). An eligible version still needs matching identification, profile data and two stable reads. The utility never downloads firmware. Earlier 512-colour keyboards need a different control-transfer path. K63 Wireless, K95 Platinum and MK.2 models use a different onboard file format. This tool cannot safely back up or restore those records.

The supported hardware profiles follow ckb-next’s [keyboard list](https://github.com/ckb-next/ckb-next/wiki/Supported-Keyboards), [mouse list](https://github.com/ckb-next/ckb-next/wiki/Supported-Mice) and [protocol notes](https://github.com/ckb-next/ckb-next/wiki/Maintainers-Corsair-Protocol). The format and packet checks use protocol facts from [profile handling](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/profile_keyboard.c), [keyboard lighting](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/led_keyboard.c#L192-L304), [mouse lighting](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/led_mouse.c#L60-L104), [onboard mouse settings](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/dpi.c#L218-L302) and [lift distance levels](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/gui/kbperf.h#L29-L36). The [DPI range minimum](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/gui/kbperf.h#L46) and [per-model limits](https://github.com/ckb-next/ckb-next/blob/e22eaf2fba7f93764b4c6d4413bb83eeca75d10a/src/daemon/usb.c#L14-L30) apply to imported and edited values. Corsair lists the 12,000 DPI sensors for the [M65 PRO RGB](https://www.corsair.com/ca/en/p/gaming-mouse/ch-9300011-na/m65-pro-rgb-fps-gaming-mouse-a-black-ch-9300011-na) and [SCIMITAR RGB](https://www.corsair.com/ww/en/p/gaming-mouse/ch-9000091-ap/scimitar-rgb-optical-moba-mmo-gaming-mouse-ap-ch-9000091-ap). The Windows transport is independently implemented for noCUE. Other models and full onboard profile formats remain unsupported.

## Verification and limits

The [peripheral driver](../../crates/peripheral/src/keys.rs) selects who handles a key in software mode. Its [Bragi button file](../../crates/bragi/src/file.rs) is temporary. There is no verified way here to read, back up or replace onboard macro tables safely. This editor leaves those operations to the keyboard or its vendor tools.

Run `node --test integrations/keyboard/*.test.js` from the repository root with Node 24. Tests use a simulated page and synthetic events. They check both red K70s, all 512 packed colours, the red STRAFE channels, malformed drafts and isolation from device edits. Run `python -B -m unittest discover -s integrations/keyboard` for simulated USB replies, recovery, readback, device swaps and failed transfers. The Rust tests for `nocue-hands` use a fake desktop and service. The profile format was checked against Microsoft’s reference. Native remaps, browser recording, playback and DSC application have not been tested on live devices.
