# K95 RGB Platinum offline profiles

Open [the draft editor](index.html) directly in a current desktop browser. A sample loads immediately. Change a colour, reorder the layers or edit a macro, then use **Download draft** and reopen the JSON with **Open draft**. The editor needs no server or keyboard. Changes stay in this tab until downloaded.

**This tool does not read, write or restore a physical slot.** It inspects files you supply. A draft is a preview with editable notes. Keep the original files for recovery. Drafts and terminal output can contain private profile names and keystrokes.

The format evidence covers the **K95 RGB Platinum**, USB `1B1C:1B2D`, firmware **3.29**, bootloader **3.03**, UK/ISO layout. A slot file alone cannot prove device identity, firmware or layout. The original K95 RGB `1B11`, Platinum SE, Platinum XT, K63 Wireless and MK.2 models are outside this tool's scope.

## Convert a saved profile

Use Windows Python 3.10 or later with its standard library. Keep the four Python scripts together. Run the examples from this integration folder in PowerShell with copies of the inputs. Use full paths to a writable folder for your own files if noCUE is installed in Program Files.

1. For an iCUE 5 hardware profile, make a private copy of one `.cueprofiledata` file from the `Corsair\CUE5\hw_profiles` folder under your roaming application data. The tool never searches it. For an existing slot dump, see the other choices below.
2. Preview the draft. Omit `--output` to print the JSON without writing a file.

```powershell
python -B inspect_slot.py ".\copy.cueprofiledata"
```

3. Save to a fresh filename. Existing files are never replaced.

```powershell
python -B inspect_slot.py ".\copy.cueprofiledata" --output ".\desk.json"
```

4. Open [index.html](index.html), choose **Open draft** and select `desk.json`. Review the source, slot number, notes and settings before editing.

### Other input choices

| Available copy | Command to preview it |
| --- | --- |
| One saved model, with no embedded slot number | `python -B inspect_slot.py ".\PROFILE.ZIP"` |
| The same model as uncompressed UTF-8 XML | `python -B inspect_slot.py ".\profile.xml"` |
| A folder holding the binary files of one slot | `python -B inspect_slot.py ".\slot" --slot 2` |
| A numbered dump of the three slots | `python -B inspect_slot.py ".\dump" --slot 2` |
| The editable model from that same dump | `python -B inspect_slot.py ".\dump" --slot 2 --model` |

Each command accepts `--output ".\new-draft.json"`. Slot labels use 1, 2 and 3. The iCUE cache and numbered filenames use 0, 1 and 2 internally. A supplied slot label must match a cache's slot. For an unnumbered source, the label is your own annotation.

A plain slot folder needs `PROFILE.I`, `PROFILE.DAT`, `PROFILE.MAP`, `lghtcnt.cnt` and the associated macro and lighting files. Numbered dumps use names such as `slot1_PROFILE.I_read_000.bin` for the second slot. Use a single snapshot. Mixed or duplicate records can prevent inspection. The binary preview leaves a separate `PROFILE.ZIP` alone. Run with `--model` to inspect it independently. The previews can differ. No operation reconciles the two copies or establishes that either can safely be written back.

## What can be edited

- **Lighting** shows the top layer first. Change colours and opacity, adjust the LED list, enable, reorder or remove layers and add static layers. The draft allows five custom layers or a single preset. A disabled layer still counts. Binary animations show 128 colour samples. XML models show saved transition colours. The editor makes no prediction of physical timing or blending.
- **Indicators and Win Lock** displays available button colours and four shortcut flags. The fifth Win Lock bit is retained unchanged. Its effect has not been confirmed.
- **Assignments** shows remaps, combinations, media actions and macro steps. Stored text payloads are omitted. Macros can still disclose what was typed. Steps, button names, slots and playback labels are planning notes. Draft validation checks structure and size and does not certify that a keyboard can run the notes.
- **Download one-pass note** converts just the selected G1–G6 remap, combination or macro into a separate `noCUE.keyboard/1` library. In [Keyboard profiles](../keyboard/index.html), use **Import JSON** to review the note under **Macros & onboard profiles**. It contains no Windows remaps and makes no live assignment. If you later assign the sequence in noCUE, it plays once. A remap becomes a tap. Held, repeated, toggle and release-triggered playback modes are dropped. Inspect every step before using it.

A one-pass note accepts letters, digits, F1–F24, Ctrl, Shift and common navigation keys. Use one step per line, for example

```text
Down Ctrl
Tap K
Up Ctrl
180ms
Tap F13
```

Keys must be released and delays must be fixed. The note accepts up to eight simultaneous keys, 256 steps, 4096 characters, one minute per pause and five minutes total delay. For unsupported sequences, keep the full draft instead.

## Limits and evidence

The importer supports the local hardware profile XML version 506 and the advanced slot model version 203. `PROFILE.ZIP` contains a length followed by compressed XML. It never extracts archive entries. Ordinary software `.cueprofile` exports use the [migration tool](../migration/README.md). Missing objects, unsupported records and ambiguous inputs can stop a preview. The importer intentionally omits identities, paths, attached actions, text payloads, some playback parameters and unrelated settings.

Input and expanded XML are limited to 16 MiB each. XML accepts up to 180,000 elements and 80 levels without DTDs or entity declarations. A folder may have 1,024 entries. A draft accepts up to 2 MiB, 160 assignments and 4,096 events per sequence. Open only trusted, local copies.

The implementation uses independently written readers based on [davidedg's K95 Platinum protocol observations](https://github.com/davidedg/corsair-protocol/blob/master/devices/k95p.md), [binary records](https://github.com/davidedg/corsair-protocol/blob/master/formats/cape/README.md), [lighting cells](https://github.com/davidedg/corsair-protocol/blob/master/formats/cape/lighting-cells.md) and [compressed XML](https://github.com/davidedg/corsair-protocol/blob/master/formats/cape/profile-zip.md) (CC BY-SA 4.0). The [companion tool](https://github.com/davidedg/ckb-next-ddg/blob/master/tools/k95p-hwslot-tool/README.md) and its [cache converter](https://github.com/davidedg/ckb-next-ddg/blob/master/tools/k95p-hwslot-tool/icue-local-to-xml.py) document the dump naming and iCUE cache fields (GPL-2.0, format facts only).

**Tested with synthetic files and a simulated browser only.** No physical keyboard or complete customer dump was available. Real iCUE copies may contain additional properties, versions or shared object references. Windows USB reads, persistence and interrupted-write recovery remain unverified.

From the source repository root run

```powershell
python -B -m unittest discover -s integrations/platinum -v
node --test integrations/platinum/*.test.js
```
