# Bring iCUE lighting and keys into a noCUE scene

This offline tool reads **one exported software profile** and adds one manually selected scene to a **new** copy of a trusted noCUE v1 backup. It leaves the active scene alone. Only the layers and actions you map are added. It never runs a macro, starts a program, connects to devices, contacts the service or searches for installed iCUE files.

Use Python 3.10 or newer. There are no packages to install. Run the commands below from the repository root.

In noCUE 0.3.0, choose **Settings → Backups and migration → Save backup…**. After conversion, choose **Review backup…** and open the new file. The app lists the scenes and asks to **Replace scenes**. Your current selection, cooling, usual lighting, screen settings, device permissions and other settings stay in place. Only pictures required by the scenes are added. The app verifies the file and asks for confirmation even when it carries the migration label.

## Try it without a backup

```powershell
python -B integrations/migration/migrate.py integrations/migration/fixtures/desk.cueprofile
```

The fixture contains two lighting layers, a short F13 macro, a Shift+B remap and an unsupported launch action. Inspect the JSON report for their IDs, colours, exact key steps, timing and reasons for omissions. A preview writes nothing.

## Bring over your own profile

1. [Export a profile from iCUE](https://help.corsair.com/hc/en-us/articles/9399098258189-iCUE-How-to-Import-and-Export-iCUE-Profiles) with lighting effects and assignments included. Use a plain UTF-8 XML `.cueprofile` file.
2. Make a **fresh backup in noCUE** and keep it for rollback. Use your own backup. It may include device serials, private text, paths, pictures and existing actions including program launches. The report can show IDs and macro sequences. Keep these files and the report private.
3. Inspect the export with the backup. The tool lists known device IDs, usual lighting overrides and already assigned buttons under `base_targets`. A backup only lists saved settings. Check any missing IDs against the IDs your noCUE device exposes. No device is queried. The example uses invented IDs.

```powershell
$tool = 'integrations/migration/migrate.py'
$source = '.\Desk.cueprofile'
$base = '.\Before.nocue'
python -B $tool $source --base $base
```

4. Pick the items you want by their report IDs. Repeat `--light` and `--key` as needed. Supply `--name` to change the new scene's name. Inspect `new_scene`, `review_items`, `warnings` and `review_code` near the end of the report.

```powershell
$maps = @('--light', 'L1=board/keys', '--light', 'L2=mouse', '--key', 'K1=board/g1')
python -B $tool $source --base $base @maps
```

| Example argument | What changes in the new scene |
| --- | --- |
| `--light 'L1=board/keys'` | The named zone receives the entire layer. Any iCUE LED mask is lost. |
| `--light 'L2=mouse'` | The device default changes. More specific zone overrides still win. |
| `--light 'L2=*'` | The default effect changes. Existing device and zone overrides still win. |
| `--key 'K1=board/g1'` | Assigns the reviewed action only while the scene is active. |
| `--key 'K2=mouse/side2'` | Uses a mouse side button as the trigger. |

5. **Read every proposed key event before approving.** Even ordinary shortcuts can change files or trigger actions in the foreground app. Remove any mapping you do not trust and preview again. Use the review code from the final preview. Changes to either input, the scene name or the mappings require another review. The code helps catch accidental changes and does not authenticate the files.

```powershell
$code = Read-Host 'Paste the review_code after checking the preview'
python -B $tool $source --base $base @maps --approve $code --output '.\WithDesk.nocue'
```

6. Choose **Review backup…** and open the output file. Check the list carefully. **Replace scenes** replaces **all** scenes with the ones in the file, including those from your base backup. To bring over mapped keys, review their actions and tick **Also replace all key assignments and macros**. This replaces every assignment, including existing assignments for other scenes. Leave it unchecked to keep your keys. If the review says **Replace settings**, cancel and check that you opened the converter output. If you edited any scenes or keys since making the base, repeat the conversion with a fresh backup. Choose the new scene manually when ready. To add more exports before restoring, use the previous output as the next base and choose a new output filename each time.

The converter only creates a file. The noCUE backup API provides [save and open](../../crates/user/src/backup.rs) and [selective restore](../../crates/user/src/backup/restore.rs). A build without those controls needs a backup-capable front end to complete steps 2 and 6. Never replace the service configuration or per-user keys file with a backup.

## What carries over

- **Profiles** become scenes with the exported name or your chosen name. The tool adds no automatic triggers, cooling profile or device permissions. With a lighting mapping, the scene starts from a snapshot of usual lighting, including brightness, enabled state and all unmapped overrides. Without a lighting mapping, the new scene leaves lighting alone.
- **RGB** supports static and solid colours, common rainbow, rainbow wave and spiral layers, and some colour-transition and wave palettes. Legacy `#AARRGGBB`, `#RRGGBB` and normalized `rgb(...)` and `rgba(...)` values are accepted. Static opacity and brightness are flattened against black. Animations approximate the palette using noCUE effects. Layer blending, individual LED masks, custom transition times, reactive effects and precise motion are lost. Select one effect per target.
- **Keys** support simple held keyboard remaps and once-only, on-press keyboard macros with balanced presses, releases and fixed pauses. Physical keys include A–Z, digits, F1–F24, arrows, Ctrl, Shift, Escape, Tab, Space, minus, equals, Home, End, Page Up and Page Down. See the [key list](actions.py) and [extra button IDs](migrate.py). The target must be a supported extra control for your device, such as `g1`, `side2` or `dial.press`. A stored assignment alone cannot enable an unsupported button. Keys require a base backup that includes assignments, even if the list is empty.
- **Omissions** appear in `items` as `skipped` or as counts by property in `other_fields_skipped`. Unsupported events discard their entire assignment. No launch, text, mouse action, random delay, repeat, toggle, attached action, Win, Alt or Enter is imported. Program links, hardware and factory assignments, device memory, DPI, cooling, display media, audio and other settings from iCUE stay out. This tool does not parse archives, folders or installed databases. Keep the original exports.

## Limits and verification

The input limits are 16 MiB of UTF-8 XML, 250,000 elements, 96 levels, 2,048 layers and assignments, and 128 MiB per backup. DTDs and entity declarations are refused. The converter checks [section framing and checksums](../../crates/user/src/backup/file.rs), metadata and version, retains picture payloads byte for byte and preserves existing settings and assignments. It assumes the base was saved by noCUE. It does not validate every existing job, setting or media format.

Combined limits include 50 scenes, 60 characters per scene name, 500 lighting overrides per scene, eight colours per effect, 512 jobs, up to eight simultaneous keys, 256 macro events, 60 seconds per delay, five minutes of delays in total, and 1 MiB each for settings and assignments with space for restore formatting. Oversized conversions fail before the destination opens. An existing file is never overwritten.

Run the [offline tests](test_migrate.py) with the synthetic [profile](fixtures/desk.cueprofile) and in-memory backups.

```powershell
python -B -m unittest discover -s integrations/migration -v
```

To check the full Rust → Python → Rust workflow with the same fixture and a simulated PC, run the opt-in interoperability test from a Windows source checkout with Python 3.10 or newer on PATH.

```powershell
cargo test -p nocue-user --lib python_migration_restores_an_inactive_scene_and_its_assignments -- --ignored
```

The tests independently decode the generated wire format and check preservation, review codes, omissions, corrupt input and limits. They do not run a service, restore a live backup or play any keys. The parser was also checked against public [older software actions](https://github.com/thadguidry/iCUE_profiles/blob/master/SatisfactoryGame.cueprofile), [iCUE 4 lighting and remaps](https://github.com/nplacenp/iCueCustomProfiles/blob/master/FOCUS.cueprofile) and [iCUE 5 lighting and remaps](https://github.com/sanuantony/AutoHotKeyWorkflows/blob/main/F13%20Profile.cueprofile). These files are not distributed or downloaded by the converter or tests.
