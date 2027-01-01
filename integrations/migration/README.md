# Move iCUE profiles and noCUE scenes offline

Use [migrate.py](migrate.py) with Python 3.10 or newer. It uses only the standard library. It reads files you name, previews changes as JSON and creates a **new** file only after review. It never contacts the service, detects devices, runs keys, follows profile paths or starts programs.

| Starting point | Result |
| --- | --- |
| One or more iCUE software exports and your fresh noCUE backup | A new `.nocue` backup with one inactive scene per export |
| Those files and a copy of iCUE 5's `cooling\configurations` | A comparison with saved noCUE cooling profiles and optional links from new scenes |
| One iCUE export without a backup | A portable noCUE scene in `.json`, using `--portable` |
| A noCUE backup | A list of scenes, or one portable scene with `--export-scene ID` |
| Portable JSON and your fresh noCUE backup | A new backup using the stored targets or your own mappings |

The portable format belongs to this tool. iCUE cannot read it. Keep your original `.cueprofile` files. The tool does not write iCUE XML, read installed databases or unpack archives.

## Try a preview

Run PowerShell from the repository root, or set `$tool` to the full path of the installed script under `integrations\migration`. Keep the five Python scripts together, including [cooling.py](cooling.py). Use a private writable folder for your inputs and outputs.

```powershell
$tool = 'integrations/migration/migrate.py'
python -B $tool --help

# The example profile is included in the source checkout.
$source = 'integrations/migration/fixtures/desk.cueprofile'
python -B $tool $source
```

The example has two lighting layers, an F13 macro, a Shift+B remap and a launch action that is always skipped. A preview writes nothing. Check the entries in `items` and their IDs. A `skipped` reason disqualifies an item. `notes` describe approximations. `other_fields_skipped` counts omitted properties and metadata separately. The report can expose device IDs, profile names and macro sequences.

## Import into noCUE

1. [Export a software profile in iCUE](https://help.corsair.com/hc/en-us/articles/9399098258189-iCUE-How-to-Import-and-Export-iCUE-Profiles). Include the lighting, actions and mouse settings you want. Choose plain UTF-8 XML.
2. In noCUE, open **Settings → Backups and migration → Save backup…**. Keep this fresh backup for rollback. Use your own trusted backup. It can contain private text, pictures, serial numbers, paths and existing assignments that launch programs.
3. Inspect the source alongside the backup. `base_targets` lists known devices, usual lighting overrides, assigned buttons, saved option IDs and cooling profiles. These are saved settings, so a missing target may still exist. No live capability check is made.

```powershell
$source = '.\Desk.cueprofile'
$base = '.\Before.nocue'
python -B $tool $source --base $base
```

4. Pick the IDs you want. For common triggers such as G18 and MouseG12, `suggested_button` gives a possible noCUE button ID. Check your device before using it. The following examples use invented device IDs. Replace them with your own. Repeat each flag as needed. A target can receive only one mapping of each kind.

| Mapping | Effect in the new scene |
| --- | --- |
| `--light 'L1=board/keys'` | Cover one entire zone. Individual LED masks are lost. |
| `--light 'L2=mouse'` | Change a device default. Its zone overrides still win. |
| `--light 'L2=*'` | Change the default for all lights. Device and zone overrides still win. |
| `--key 'K1=board/g1'` | Use a supported extra control as the trigger, only in this scene. |
| `--key 'K2=mouse/side2'` | Use a mouse side button. The mouse must expose this control. |
| `--option 'O1=mouse/dpi.1'` | Set the first DPI step. Use an ID shown under this item's `values`. |
| `--option 'O1=mouse/dpi1'` | Use the first stage of a legacy mouse instead. |
| `--cooling 'balanced'` | Follow the built-in Balanced cooling profile when you activate this scene. |

```powershell
$maps = @('--light', 'L1=board/keys', '--light', 'L2=mouse', '--key', 'K1=board/g1')
python -B $tool $source --base $base @maps
```

5. Review `new_scene`, `review_items`, `unmapped` and `warnings`. **Read every key event.** Even ordinary shortcuts can change files or trigger actions in another app. Leave out any mapping you do not trust. Re-run the preview after changes. Add `--name 'Desk copy'` to resolve a name conflict.

```powershell
$code = Read-Host 'Paste review_code from the preview you checked'
python -B $tool $source --base $base @maps --approve $code --output '.\WithDesk.nocue'
```

6. In **Review backup…**, open the output and check the scene list. Expect **Replace scenes**. Cancel if you see **Replace settings**. This operation replaces **all** scenes, including the existing ones in your base. The current selection, cooling, usual lighting, screens and permissions stay in place. Only pictures required by those scenes are added. Pick the new scene manually when ready.
7. To restore mapped keys, also review the existing actions and tick **Also replace all key assignments and macros** during that same review. This replaces **every** assignment, including those for other scenes. Leave it unchecked to keep your current keys. If you changed scenes or keys since saving the base, start again with a fresh backup.

The converter only prepares a file for the [backup review](../../crates/user/src/backup.rs) and [selective restore](../../crates/user/src/backup/restore.rs) workflow. Never put a backup or portable file in place of the service settings or per-user keys.

## Link an existing cooling profile

Leave out `--cooling` to leave cooling alone. To link a profile manually, use one exact ID from `base_targets.cooling_profiles`. This can be a built-in preset (`quiet`, `balanced`, `performance` or `max`) or a custom profile. Read the saved fan and pump rules and any channel or group overrides before choosing.

To check a custom profile against iCUE, first use **Import from iCUE…** in noCUE, review the curves under **Cooling** and save a fresh backup. Provide a copy of the iCUE 5 `cooling\configurations` XML file explicitly. The converter never searches your account. Supply your own file paths and replace the example IDs with a pair from `cooling_sources.items` and its `matching_profile_ids`.

```powershell
$curves = '.\configurations'
python -B $tool $source --base $base --curves $curves
$maps = @('--curves', $curves, '--cooling', 'C1=profile-2', '--light', 'L1=board/keys')
python -B $tool $source --base $base @maps
$code = Read-Host 'Paste review_code after checking the curve, target and scene'
python -B $tool $source --base $base @maps --approve $code --output '.\WithCoolingLink.nocue'
```

With `--curves`, each cooling link must match both the fan and pump rules after [noCUE's import adjustments](../../crates/engine/src/curves.rs). Names can differ. Profiles with extra group or channel overrides cannot match. The tool compares software configurations only and skips presets, shared records and damaged points. It reports missing or uncertain sensors, including cases where noCUE substitutes coolant. Check adjusted points, the 50% pump minimum and the default of full pump speed when a separate pump curve is absent. Fixed fan targets of 300–6000 RPM require valid speed feedback. Affected channels run at full speed without it.

Only the existing profile ID goes into the inactive scene. The converter never creates or changes a cooling rule, selects the scene, edits a critical temperature or changes device permissions.

For an XML match, the converter marks the scene in the backup header. Before applying it, the development app compares the saved fan, pump, group and individual rules with the current profile. Renaming the profile is fine. If the rules changed, repeat the conversion with a fresh backup. A direct link without `--curves` follows the chosen profile without that comparison.

Check the linked profile before activating the scene. A later edit to that profile changes what the scene does. Portable JSON always omits cooling links. You can choose a local link when importing it.

## Convert several profiles together

Put all sources before the flags. In a batch, prefix every mapping and name with its one-based source number. Item IDs start over for each source, except for the shared comparison from `--curves`. For example, `--cooling '2:C1=profile-2'` links the second scene to a match for the first curve. The report has a `profiles` list in command-line order. Each source needs at least one mapping and a unique scene name. The whole batch gets one review code. One invalid mapping or capacity error prevents the entire write.

```powershell
$sources = @('.\Desk.cueprofile', '.\Game.cueprofile')
python -B $tool @sources --base $base
$maps = @('--light', '1:L1=*', '--light', '2:L2=mouse', '--key', '2:K1=board/g1', '--name', '2:Game')
python -B $tool @sources --base $base @maps
$code = Read-Host 'Paste review_code after checking both scenes'
python -B $tool @sources --base $base @maps --approve $code --output '.\Both.nocue'
```

## Export and reuse a portable scene

**From iCUE without a backup**, supply explicit mappings and `--portable`. For lighting, include one default target `*`. This creates a complete lighting snapshot with lights enabled at 100% brightness. To retain your usual brightness and overrides, use manual mappings against a backup instead.

```powershell
$maps = @('--portable', '--light', 'L2=*', '--light', 'L1=board/keys', '--key', 'K1=board/g1')
python -B $tool $source @maps
$code = Read-Host 'Paste review_code after checking the portable scene'
python -B $tool $source @maps --approve $code --output '.\Desk.json'
```

**From a backup**, list the scenes and choose an exact ID. By default only supported lighting and mouse settings are exported. Add `--include-keys` on both runs for supported scene assignments. Check `omitted_targets` for skipped controls and options. If nothing transferable remains, no file is offered.

```powershell
python -B $tool '.\WithDesk.nocue'
$id = Read-Host 'Paste the scene id'
$exportArgs = @('--export-scene', $id, '--include-keys')
python -B $tool '.\WithDesk.nocue' @exportArgs
$code = Read-Host 'Paste review_code after checking the export'
python -B $tool '.\WithDesk.nocue' @exportArgs --approve $code --output '.\FromBackup.json'
```

**To import JSON**, preview it first. Use `--use-targets` to reuse its complete lighting snapshot and supported mouse options. Add `--include-keys` to reuse its assignments. When changing device IDs, omit both flags and map individual items with `--light`, `--option` and `--key` as above. A batch can use stored targets if every source is portable.

```powershell
python -B $tool '.\Desk.json' --base $base
$importArgs = @('--base', $base, '--use-targets', '--include-keys', '--name', 'Desk copy')
python -B $tool '.\Desk.json' @importArgs
$code = Read-Host 'Paste review_code after checking the import'
python -B $tool '.\Desk.json' @importArgs --approve $code --output '.\Imported.nocue'
```

Open the result with **Review backup…** as above. A review code binds the input snapshots and proposed changes. It helps catch accidental edits and does not authenticate the files. Existing destinations are never overwritten.

## What transfers

- **Lighting** supports basic and advanced software layers, static and solid colours, gradients and waves with saved transitions, rainbow variants, some DRAM effects, pulses, ripple, visor, blink, watercolor and other named effects with readable palettes. The [parser](icue.py) accepts `#AARRGGBB`, `#RRGGBB` and normalized `rgb(...)` and `rgba(...)`. Opacity and brightness flatten against black. Animation timing, direction, blending and individual LEDs are approximate or lost. A dimmed rainbow wave becomes a six-colour wave. Blink becomes a softer breathing effect. Shared objects can reuse an earlier validated software layer or effect of the same type. Triggered, disabled, ambiguous or unreadable layers are skipped. Manual lighting mappings start from usual lighting. With no lighting mapping, the scene leaves lights alone.
- **Mouse settings** come from embedded `dpiModes`, older inline `dpiMode` and `dpiModeAdditional` records with readable stages, and angle snapping. A DPI property containing only a reference supplies no numbers. Check the reported model and mode. Map enabled stages, sniper, vertical DPI, separate-axis switch and default stage individually. Current drivers use `dpi.1` to `dpi.5`, `dpi.y.1` to `dpi.y.5`, `dpi.separate`, `dpi.sniper` and `dpi.step`. The `dpi.count` option appears when all five stage states are known and enabled steps start at 1 with no gaps. Legacy drivers use `dpi1` to `dpi5`, `dpi0` for sniper and `stage`. Use `snap` only where supported. A default-stage mapping selects a stage without setting its sensitivity. Check the device's range and increment. The tool accepts 100–33000 DPI and never rounds to a different value. The live driver may ignore unsupported values. Indicator colours and snapping strength stay out.
- **Keys** include held remaps, combinations and once-only keyboard macros with balanced presses, releases and fixed pauses. The [allowlist](actions.py) includes letters, digits, F1–F24, navigation, Ctrl, Shift, selected punctuation, keypad and media keys. Only supported extra controls can trigger them. No imported launch, text, random delay, repeat, toggle, attached action, Win, Alt or Enter is allowed. Any unsupported step excludes the whole assignment. The base needs a key section even when empty.
- **Other settings** such as linked programs, automatic triggers, embedded cooling modes, hardware profiles, factory actions, device permissions, media, audio and firmware remain outside the transfer. Existing settings and jobs in a trusted base stay in its backup. `base_targets.existing_open_jobs` counts existing assignments that open programs, files or URLs.
- **Portable JSON version 1** contains only `format` set to `noCUE scene`, `version`, `scene` and `assignments`. The scene uses the [actual noCUE fields](../../crates/core/src/scene.rs) `name`, optional `lighting` and optional `options`. Assignments are indexed by device ID and button ID using [noCUE jobs](../../crates/hands/src/job.rs). All 29 noCUE effect kinds can round-trip. Device and sensor IDs and key sequences can still be private. No original scene ID, usual key layer, paths from launch jobs or pictures are exported. Unsupported JSON fields and unsafe jobs fail validation even when unmapped.

## Limits and offline verification

Profile XML is limited to 16 MiB and the cooling file to 16,000,000 bytes. Both have limits of 250,000 elements and 96 levels. DTDs and entity declarations are refused. Portable JSON is limited to 2 MiB. A batch accepts up to 50 profiles, 32 MiB total and 2,048 items including the optional cooling comparison. Backups are limited to 128 MiB. The tool checks [framing and checksums](../../crates/user/src/backup/file.rs), version, metadata, lighting, counts and size. Pictures are preserved byte for byte. It assumes a trusted base saved by noCUE and does not validate every pre-existing job, cooling rule or picture.

Combined limits include 50 scenes, 60 characters per name, 500 overrides per scene, eight colours per effect, 200 devices with scene options, 512 jobs, eight simultaneous keys, 256 steps, 60 seconds per pause, five minutes of pauses, and 1 MiB each for settings and keys including restore overhead.

Run the [offline tests](test_migrate.py) from the repository root. They use synthetic XML, in-memory backups and an independent wire reader. No device, service or network connection is needed.

```powershell
python -B -m unittest discover -s integrations/migration -v
```

A maintainer with a Windows source checkout can also run the existing opt-in Rust interoperability test against a simulated PC with Python 3.10+ on PATH.

```powershell
cargo test --locked -p nocue-user --lib python_migration_restores_an_inactive_scene_and_its_assignments -- --ignored
```

Development checks covered public examples of [older software profiles](https://github.com/thadguidry/iCUE_profiles/blob/master/SatisfactoryGame.cueprofile), [iCUE 4 lighting, mouse stages and remaps](https://github.com/nplacenp/iCueCustomProfiles/blob/master/FOCUS.cueprofile) and [iCUE 5 lighting and remaps](https://github.com/sanuantony/AutoHotKeyWorkflows/blob/main/F13%20Profile.cueprofile). The tool and tests never fetch or distribute these examples.
