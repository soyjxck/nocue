# Keyboard profiles

Open [index.html](index.html) directly in a current desktop browser. Keep the two JavaScript files and the stylesheet beside it. No server, service connection or build step is needed. To try a sample, choose **Import JSON** and open [the two-profile library](fixtures/library.json).

The page only works with files you choose. It never records keys, installs a hook, sends input, opens hardware, changes Windows settings or edits a live configuration. It makes no network requests. The manual links open external pages when selected.

## Remap ordinary keys in Windows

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

**Macros & onboard profiles** stores a button label and the sequence you want to use. Choose the exact model for manual instructions. Each named profile can have its own sequence list. Profile names and button labels are notes. They do not automatically bind keys or select hardware slots.

- **In noCUE**, choose **Copy**, then paste into **Devices → your keyboard → Key assignments → Shortcut or macro** for a supported extra button. If the browser blocks clipboard access, copy the selected text manually. A single shortcut is held until release. A sequence like `Ctrl+C, 200ms, Ctrl+V` plays once. Keep noCUE running in the tray. See [Key assignments](../../docs/COMPATIBILITY.md#key-assignments).
- **On the keyboard**, confirm hardware mode and the intended profile. Another controller can put the keyboard into software mode, which changes how these controls work. If you cannot confirm the mode, skip manual recording. Follow the model guide and enter the keys yourself. Saving may replace the existing assignment. The keyboard controls timing and available destinations.
- **In PowerToys**, literal text is supported. Timed sequences and model notes stay out of the DSC export. No file from this editor should be loaded into a keyboard or firmware tool.

| Exact model | What Corsair documents |
| --- | --- |
| [K100 RGB](https://help.corsair.com/hc/en-us/articles/360050055212-How-to-Set-up-the-iCUE-control-wheel-of-your-K100-RGB-keyboard) | The control wheel records to G-keys. The [quick start guide](https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/NA_K100_RGB_Mechanical_QSG_AC.pdf#page=3) distinguishes onboard and software profiles. |
| [K70 MAX](https://www.corsair.com/uk/en/explorer/gamer/keyboards/k70-max/) | The profile switch and Windows Lock key control profile choice and macro recording. Tournament Mode disables custom macros. |
| [K70 CORE](https://www.corsair.com/uk/en/explorer/gamer/keyboards/k70-core/) and [K70 PRO TKL](https://www.corsair.com/uk/en/explorer/gamer/keyboards/k70-pro-tkl/) | Fn+F2 cycles hardware profiles. Corsair documents programming through iCUE. |
| [VANGUARD 96](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-96/) and [VANGUARD PRO 96](https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-pro-96/) | Fn+F2 selects profiles and Fn+M records. An empty recording can clear a key. [Corsair Web Hub](https://www.corsair.com/uk/en/explorer/release-notes/webhub/webhub-v11431/) supports separate hardware profile exports and imports. Open the [vendor tool](https://www.corsair.com/web-hub) only when the keyboard is free of other controllers. |

For macro notes, use letters at US positions, digits, F1–F24, arrows, Ctrl, Shift, Alt, Win, Enter, Esc, Tab, Space, Backspace, Insert, Delete, Home, End, PageUp and PageDown. A note accepts up to eight distinct keys together, 256 steps and 4096 bytes. Each pause can be up to 60 seconds, with five minutes of pauses in total.

## Verification and limits

The [peripheral driver](../../crates/peripheral/src/keys.rs) selects who handles a key in software mode. Its [Bragi button file](../../crates/bragi/src/file.rs) is temporary. There is no verified way here to read, back up or replace onboard macro tables safely. This editor leaves those operations to the keyboard or its vendor tools.

Run `node --test integrations/keyboard/*.test.js` from the repository root with Node 24. Tests use synthetic fixtures. No keyboard, PowerToys instance or active noCUE configuration is required. The profile format was checked against Microsoft’s reference. Playback, live DSC application and physical keyboard behaviour have not been tested.
