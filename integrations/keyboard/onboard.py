# SPDX-License-Identifier: GPL-3.0-or-later
"""Back up, review and change onboard profiles. See README.md before use.

Wire facts only from ckb-next, src/daemon/{led_keyboard.c,profile_keyboard.c,
profile.c,profile_mouse.c,led_mouse.c,dpi.c,nxp_proto.h,structures.h,usb.h,
usb.c,usb_nxp.c}, src/gui/kbperf.h and FIRMWARE.unsigned (GPL-2.0-only).
Model, firmware and sensitivity data only. Key addresses and identification
follow noCUE crates/legacy/src/{layout,model,wire}.rs. No software-mode takeover.
"""
import argparse
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import time

MODELS = {
    "1B17": "K65 RGB", "1B37": "K65 LUX RGB", "1B39": "K65 RGB RAPIDFIRE",
    "1B13": "K70 RGB", "1B33": "K70 LUX RGB", "1B38": "K70 RGB RAPIDFIRE",
    "1B11": "K95 RGB", "1B4F": "K68 RGB", "1B20": "STRAFE RGB",
    "1B40": "K63 (wired red)", "1B3F": "K68 (red)",
    "1B15": "STRAFE (red, first version)", "1B44": "STRAFE (red)",
    "1B2E": "M65 PRO RGB", "1B1E": "SCIMITAR RGB", "1B12": "M65 RGB",
    "1B14": "SABRE RGB OPTICAL (first version)", "1B19": "SABRE RGB LASER",
    "1B2F": "SABRE RGB", "1B32": "SABRE RGB OPTICAL",
}
RED = {"1B40", "1B3F", "1B15", "1B44"}
STRAFE = {"1B20", "1B15", "1B44"}
# Number of non-DPI RGB zones, upper DPI limit, known 3.x revision.
MOUSE_SPECS = {
    "1B2E": (2, 12000, "0306"), "1B1E": (4, 12000, "0304"), "1B12": (2, 8200, "0302"),
    "1B14": (3, 6400, "0302"), "1B19": (3, 8200, "0302"),
    "1B2F": (3, 10000, "0304"), "1B32": (3, 6400, "0304"),
}
MICE = {pid: spec[0] for pid, spec in MOUSE_SPECS.items()}
STAGES = ("Sniper", "DPI1", "DPI2", "DPI3", "DPI4", "DPI5")
V1_BACKUP, V1_EDIT = "nocue/onboard/1", "nocue/paint/1"
BACKUP, EDIT = "nocue/onboard/2", "nocue/paint/2"
MOUSE_BACKUP, MOUSE_EDIT = "nocue/onboard/3", "nocue/paint/3"
FORMATS = {V1_BACKUP: V1_EDIT, BACKUP: EDIT, MOUSE_BACKUP: MOUSE_EDIT}
SETTINGS = {"default": (2, "Default DPI"), "lift": (3, "Lift distance"), "snap": (4, "Angle snapping")}
MAX_FILE = 32768
DEMO = "0" * 64


def require(condition, text):
    if not condition:
        raise ValueError(text)


def check_target(pid, slot):
    require(type(pid) is str and pid in MODELS, "Unsupported device product ID.")
    require(type(slot) is int and 1 <= slot <= (3 if pid == "1B11" else 1),
            "Only the original K95 RGB has slots 2 and 3.")


def check_revision(version, layout, pid):
    minimum = "0100" if pid in {"1B4F", "1B3F", "1B40", "1B44"} else "0120"
    # NXP 3.x changed endpoint enumeration. Accept only individually listed
    # releases, with the same exclusive collection, identity and reply checks.
    release = MOUSE_SPECS[pid][2] if pid in MICE else ("0324" if pid == "1B4F" else "0308")
    require(type(version) is str and re.fullmatch(r"[0-9]{4}", version)
            and (minimum <= version < "0300" or version == release), "Unsupported firmware for this device.")
    if pid in MICE:
        require(layout == 1, "Unknown mouse report layout.")
    require(type(layout) is int and 0 <= layout <= 4, "Unknown physical layout.")


def rows(pid, layout):
    """Physical positions. Omit indicators, mode controls and unassigned channels."""
    if pid in MICE:
        count = MICE[pid]
        return [[[f"Zone{i+1}", i] for i in range(count)],
                [[name, count + i] for i, name in enumerate(STAGES)]]
    iso = layout in (1, 2)
    letters = [
        ("Esc F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12", [0,12,24,36,48,60,72,84,96,108,120,132,6]),
        ("Grave 1 2 3 4 5 6 7 8 9 0 - = Backspace", [1,13,25,37,49,61,73,85,97,109,121,133,7,31]),
        ("Tab Q W E R T Y U I O P [ ] Backslash", [2,14,26,38,50,62,74,86,98,110,122,134,90,102]),
        ("Caps A S D F G H J K L Semicolon Quote ISO1 Enter", [3,15,27,39,51,63,75,87,99,111,123,135,114,126]),
        ("LShift ISO2 Z X C V B N M , . / RShift", [4,16,28,40,52,64,76,88,100,112,124,136,79]),
        ("LCtrl Win Alt Space AltGr RWin Menu RCtrl", [5,17,29,53,89,101,113,91]),
        ("Print Scroll Pause Ins Home PgUp Del End PgDn", [18,30,42,54,66,78,43,55,67]),
        ("Left Up Down Right", [115,103,127,139]),
    ]
    if pid not in ("1B17", "1B37", "1B39", "1B40"):
        letters.extend([
            ("Num N/ N* N- N7 N8 N9 N+ N4 N5 N6 N1 N2 N3 NEnter N0 N.",
             [80,92,104,116,9,21,33,128,57,69,81,93,105,117,140,129,141]),
        ])
    if pid == "1B11":
        letters.append((" ".join(f"G{i}" for i in range(1, 19)),
                        [10,22,34,46,58,70,82,94,106,118,59,71,83,95,107,119,131,143]))
    omit = (102,) if iso else (16, 114)
    return [[[name, i] for name, i in zip(names.split(), slots, strict=True) if i not in omit]
            for names, slots in letters]


def colour(value):
    return type(value) is str and re.fullmatch(r"#[0-9A-F]{6}", value)


def encode_name(text):
    require(type(text) is str and text.isprintable() and len(text.encode("utf-16-le")) <= 30,
            "Names must fit 15 printable UTF-16 units.")
    return text.encode("utf-16-le").ljust(32, b"\0")


def decode_name(payload):
    name = payload.decode("utf-16-le").rstrip("\0")
    require(encode_name(name) == payload, "Unexpected name padding.")
    return name


def enabled(mouse, stage):
    return bool(mouse["mask"] & (1 << stage))


def validate_mouse(mouse, extended, pid):
    maximum = MOUSE_SPECS[pid][1]
    fields = {"mask", "default", "lift", "snap", "stages"}
    if extended:
        fields.add("snapByte")
        require(type(mouse) is dict and type(mouse.get("snapByte")) is int and mouse["snapByte"] in (0, 5),
                "Unknown angle snapping reply.")
    require(type(mouse) is dict and set(mouse) == fields
            and all(type(mouse[k]) is int for k in ("mask", "default", "lift", "snap"))
            and 0 < mouse["mask"] <= 63 and 0 <= mouse["default"] <= 5
            and enabled(mouse, mouse["default"]) and 1 <= mouse["lift"] <= 5 and mouse["snap"] in (0, 1)
            and type(mouse["stages"]) is list and len(mouse["stages"]) == 6, "Unknown mouse settings.")
    for i, pair in enumerate(mouse["stages"]):
        require(type(pair) is list and len(pair) == 2 and all(type(n) is int for n in pair)
                and (all(100 <= n <= maximum for n in pair) or (not enabled(mouse, i) and pair == [0, 0])),
                f"Each enabled DPI stage needs X and Y between 100 and {maximum}.")


def validate(data):
    require(type(data) is dict and type(data.get("format")) is str and data["format"] in FORMATS,
            "Expected a noCUE onboard backup.")
    fields = {"format", "pid", "slot", "firmware", "layout", "device", "profile", "rows", "colors"}
    require(fields <= data.keys(), "Incomplete backup.")
    pid = data["pid"]
    check_target(pid, data["slot"])
    check_revision(data["firmware"], data["layout"], pid)
    extended = data["format"] == MOUSE_BACKUP
    require(not extended or pid in MICE, "Version 3 is only for supported mice.")
    if data["format"] != V1_BACKUP:
        fields.add("names")
        labels = data.get("names")
        require(type(labels) is dict and set(labels) == {"profile", "slot"}, "Expected both profile names.")
        for label in labels.values():
            encode_name(label)
    else:
        require(pid not in MICE and pid not in RED and pid not in ("1B4F", "1B20"),
                "Version 1 did not support this model.")
    if pid in MICE:
        fields.add("mouse")
        require(extended or pid in ("1B2E", "1B1E"), "Version 2 did not support this mouse.")
        validate_mouse(data.get("mouse"), extended, pid)
    require(fields == data.keys(), "Unexpected backup field.")
    for key in ("device", "profile"):
        require(type(data[key]) is str and re.fullmatch("[0-9a-f]{64}", data[key]), "Invalid identity.")
    expected = rows(pid, data["layout"])
    require(data["rows"] == expected, "Positions do not match the device.")
    # Always use our own address table, even for JSON numbers comparing equal to integers.
    data["rows"] = expected
    count = MICE[pid] + 6 if pid in MICE else 144
    require(type(data["colors"]) is list and len(data["colors"]) == count
            and all(map(colour, data["colors"])), "Invalid colour data.")
    return data


def keymap(data):
    return {name: i for row in data["rows"] for name, i in row
            if name not in STAGES or enabled(data["mouse"], STAGES.index(name))}


def setting_changes(source, target):
    if "mouse" not in source:
        return []
    before, after = source["mouse"], target["mouse"]
    require(before["mask"] == after["mask"] and before.get("snapByte") == after.get("snapByte"),
            "A read-only mouse setting changed.")
    changes = [name for name in SETTINGS if before[name] != after[name]]
    if changes:
        require(source["format"] == target["format"] == MOUSE_BACKUP,
                "Read a fresh mouse backup to change these settings.")
    if "default" in changes:
        # A Sniper default could not safely be restored by this editor.
        require(before["default"] != 0 and after["default"] != 0 and enabled(before, after["default"]),
                "Only enabled ordinary DPI stages can be selected or restored as the default.")
    return changes


def edited(document):
    require(type(document) is dict and {"format", "source", "changes"} <= document.keys(),
            "Expected an edit exported from onboard.html.")
    source = validate(document["source"])
    legacy = source["format"] == V1_BACKUP
    allowed = {"format", "source", "changes"}
    if not legacy:
        allowed.add("names")
    if "mouse" in source:
        allowed.add("dpi")
    if source["format"] == MOUSE_BACKUP:
        allowed.add("settings")
    require(document.keys() <= allowed and document["format"] == FORMATS[source["format"]],
            "Edit format does not match the backup.")
    updates = document["changes"]
    keys = keymap(source)
    require(type(updates) is dict and updates.keys() <= keys.keys() and all(map(colour, updates.values())),
            "An edit refers to an unknown position or colour.")
    target = deepcopy(source)
    for key, value in updates.items():
        index = keys[key]
        if source["pid"] in RED:
            require(value[3:] == "0000", "This keyboard supports red brightness only.")
            value = value[:3] + source["colors"][index][3:]
        target["colors"][index] = value
    if "names" in document:
        labels = document["names"]
        require(type(labels) is dict and labels.keys() <= source["names"].keys(), "Invalid name selection.")
        target["names"].update(labels)
    if "dpi" in document:
        dpi = document["dpi"]
        require(type(dpi) is dict and dpi.keys() <= keys.keys() & set(STAGES), "Unknown or disabled DPI stage.")
        for name, pair in dpi.items():
            target["mouse"]["stages"][STAGES.index(name)] = pair
    if "settings" in document:
        settings = document["settings"]
        require(type(settings) is dict and settings and settings.keys() <= SETTINGS.keys(),
                "Unknown mouse setting.")
        target["mouse"].update(settings)
        require(settings.get("default") != 0, "Sniper cannot be selected as the default.")
    validate(target)
    setting_changes(source, target)
    return source, target


def read_json(path):
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "Repeated JSON field.")
        return result

    require(path.is_file(), "Select a regular JSON file.")
    with path.open("rb") as file:
        data = file.read(MAX_FILE + 1)
    require(len(data) <= MAX_FILE, "File exceeds 32 KiB.")
    return json.loads(data.decode("utf-8"), object_pairs_hook=unique)


def backup(path, data):
    # No overwriting a previous backup. Fail before the first persistent command on any I/O error.
    with path.open("x", encoding="utf-8") as file:
        json.dump(data, file, separators=(",", ":"))
        file.write("\n")
        file.flush()
        os.fsync(file.fileno())
    require(read_json(path) == data, "Could not verify the backup.")


def ask(link, request, expected=None):
    request = bytes(request)
    reply = link.query(request.ljust(64, b"\0"))
    require(len(reply) == 64 and reply.startswith(expected or request[:4]),
            "Unexpected device reply. Check the model and firmware.")
    return reply


def identify(link, pid):
    info = ask(link, [14, 1])
    require(info[12:14] == b"\x1c\x1b" and int.from_bytes(info[14:16], "little") == int(pid, 16)
            and info[20] == (0xc1 if pid in MICE else 0xc0), "USB and device identities differ.")
    firmware = f"{int.from_bytes(info[8:10], 'little'):04X}"
    check_revision(firmware, info[23], pid)
    return firmware, info[23]


def read_colors(link, slot, prefixed):
    planes = []
    for plane in (1, 2, 3):
        ask(link, [14, 0x14, 3, 1, 1, slot, plane])
        values = bytearray()
        for index, length in enumerate((60, 60, 24), 1):
            request = bytes([255, index, length, 0])
            header = b"\x0e" + request[:3] if prefixed else request
            values.extend(ask(link, request, header)[4:4 + length])
        planes.append(values)
    return ["#" + bytes(rgb).hex().upper() for rgb in zip(*planes, strict=True)]


def read_mouse(link, pid):
    def get(field):
        return ask(link, [14, 0x13, field, 1])

    # Onboard records use selector 1. Retain a returned snap parameter so it must
    # remain stable across both reads, confirmation and verification.
    mask = get(5)
    require(not any(mask[5:]), "Unknown DPI mask record.")
    mouse = {"mask": mask[4]}
    for name, (field, label) in SETTINGS.items():
        reply = get(field)
        if name == "snap":
            require(reply[5] in (0, 5) and not any(reply[6:]), "Unknown angle snapping record.")
            mouse["snapByte"] = reply[5]
        else:
            require(not any(reply[5:]), f"Unknown record for {label}.")
        mouse[name] = reply[4]
    mouse["stages"] = []
    colors = []
    for zone in range(MICE[pid]):
        reply = get(0x10 + zone)
        require(not any(reply[7:]), "Unknown mouse lighting record.")
        colors.append("#" + reply[4:7].hex().upper())
    for stage in range(6):
        reply = get(0xd0 + stage)
        require(reply[4] == 0 and not any(reply[12:]), "Unknown DPI record.")
        mouse["stages"].append([int.from_bytes(reply[i:i+2], "little") for i in (5, 7)])
        colors.append("#" + reply[9:12].hex().upper())
    return mouse, colors


def capture(link, pid, slot):
    """Read every slot, so a save has to preserve neighbouring modes as well."""
    check_target(pid, slot)
    firmware, layout = identify(link, pid)
    prefixed = firmware >= "0205" or (pid == "1B33" and firmware >= "0204")
    modes = 3 if pid == "1B11" else 1
    ids = [ask(link, [14, 0x15, 1, i])[4:24] for i in range(modes + 1)]
    names = []
    for index in range(modes + 1):
        reply = ask(link, [14, 0x16, 1, index])
        require(not any(reply[36:]), "Unknown profile name record.")
        names.append(decode_name(reply[4:36]))
    extra = {"names": {"profile": names.pop(0), "slot": names.pop(slot - 1)}}
    if pid in MICE:
        extra["mouse"], mouse_colors = read_mouse(link, pid)
        colors = [mouse_colors]
    else:
        colors = [read_colors(link, i, prefixed) for i in range(1, modes + 1)]
    # Bind the selected mode to the IDs even when two slots have identical colours.
    # This detects mix-ups. Digests are not signatures on backup files.
    identity = bytes.fromhex(pid + firmware) + bytes([layout, slot]) + b"".join(ids)
    version = MOUSE_BACKUP if pid in MICE else BACKUP
    data = validate(dict(format=version, pid=pid, slot=slot, firmware=firmware, layout=layout,
                         device=hashlib.sha256(link.serial.encode("utf-8")).hexdigest(),
                         profile=hashlib.sha256(identity).hexdigest(),
                         rows=rows(pid, layout), colors=colors.pop(slot - 1), **extra))
    return data, (names, colors)


def read_stable(link, pid, slot):
    before = capture(link, pid, slot)
    require(before == capture(link, pid, slot), "The slot changed during reading. Try a fresh read.")
    return before


def setting_label(key, value):
    if key == "default":
        return STAGES[value]
    if key == "snap":
        return "On" if value else "Off"
    return str(value)


def show(source, target):
    print(f"{MODELS[source['pid']]} ({source['pid']})   slot {source['slot']}   "
          f"firmware {source['firmware']}   device {source['device'][:12]}")
    count = 0
    for field, label in [("profile", "Profile name (shared across slots)"), ("slot", "Slot name")]:
        if "names" in source and source["names"][field] != target["names"][field]:
            print(f"  {label}   {source['names'][field]!a} -> {target['names'][field]!a}")
            count += 1
    keys = keymap(source)
    colors = target["colors"]
    changed = {i for i, rgb in enumerate(colors) if rgb != source["colors"][i]}
    require(changed <= set(keys.values()), "Reserved or disabled channel changed.")
    for key, i in keys.items():
        if i in changed:
            before, after = source["colors"][i], colors[i]
            if source["pid"] in RED:
                require(before[3:] == after[3:], "Unsupported change to a hidden lighting channel.")
                print(f"  {key:>9}   Red {int(before[1:3], 16)} -> {int(after[1:3], 16)}")
            else:
                print(f"  {key:>9}   {before} -> {after}")
    if "mouse" in source:
        for name in setting_changes(source, target):
            before = setting_label(name, source["mouse"][name])
            after = setting_label(name, target["mouse"][name])
            print(f"  {SETTINGS[name][1]}   {before} -> {after}")
            count += 1
        for i, before in enumerate(source["mouse"]["stages"]):
            after = target["mouse"]["stages"][i]
            if before != after:
                print(f"  {STAGES[i]:>9}   X/Y {before[0]}/{before[1]} -> {after[0]}/{after[1]}")
                count += 1
    print(f"{len(changed) + count} changes.")
    return bool(changed or count)


def confirm(phrase):
    require(sys.stdin.isatty() and sys.stdout.isatty(), "Run in an interactive console to confirm.")
    print("This writes device memory. An interruption may leave partial changes.")
    return input(f"Type {phrase} to continue: ") == phrase


def mouse_packets(current, target):
    zones = MICE[current["pid"]]
    for i in range(zones):
        if current["colors"][i] != target["colors"][i]:
            yield bytes([7, 0x13, 0x10 + i, 1]) + bytes.fromhex(target["colors"][i][1:])
    for stage, before in enumerate(current["mouse"]["stages"]):
        pair = target["mouse"]["stages"][stage]
        rgb = target["colors"][zones + stage]
        if pair != before or rgb != current["colors"][zones + stage]:
            require(enabled(current["mouse"], stage), "Cannot change a disabled DPI stage.")
            yield (bytes([7, 0x13, 0xd0 + stage, 1, 0]) + pair[0].to_bytes(2, "little")
                   + pair[1].to_bytes(2, "little") + bytes.fromhex(rgb[1:]))

    # Commit stages before selecting a new one. The snap setter requires the
    # fixed 05 parameter even when a query reports only its boolean state.
    for name in setting_changes(current, target):
        field = SETTINGS[name][0]
        suffix = b"\x05" if name == "snap" else b""
        yield bytes([7, 0x13, field, 1, target["mouse"][name]]) + suffix


def packets(current, target):
    slot = current["slot"]
    for index, key in [(0, "profile"), (slot, "slot")]:
        if current["names"][key] != target["names"][key]:
            yield bytes([7, 0x16, 1, index]) + encode_name(target["names"][key])
    if current["pid"] in MICE:
        yield from mouse_packets(current, target)
    elif current["colors"] != target["colors"]:
        rgb = [bytes.fromhex(value[1:]) for value in target["colors"]]
        for plane in range(3):
            channel = bytes(value[plane] for value in rgb)
            for index, offset in enumerate((0, 60, 120), 1):
                page = channel[offset:offset + 60]
                yield bytes([127, index, len(page), 0]) + page
            yield bytes([7, 0x14, 3, 1, 1, slot, plane + 1])
        if current["pid"] in STRAFE:  # Original STRAFE models require an end-of-colour-save command.
            yield bytes([7, 0x14, 4, 1, 1])


def target_for(current, source, desired, restoring, restore_settings):
    # Legacy backups never had names. They may only edit or restore colours.
    if source["format"] == V1_BACKUP:
        source = dict(source, format=BACKUP, names=current["names"])
        if not restoring:
            desired = dict(desired, format=BACKUP, names=current["names"])
    if source["format"] == BACKUP and "mouse" in source:
        # v2 mouse snapshots predate snap record validation and never allowed
        # these settings to be edited. Compare every value they did record.
        def upgrade(data):
            return dict(data, format=MOUSE_BACKUP, mouse=dict(data["mouse"], snapByte=current["mouse"]["snapByte"]))

        require(not restore_settings and not setting_changes(current, upgrade(source)),
                "Mouse settings differ from this version 2 file. Read a fresh backup.")
        source = upgrade(source)
        if not restoring:
            desired = upgrade(desired)
            require(not setting_changes(source, desired), "Mouse settings require a fresh backup.")
    if not restoring:
        require(current == source, "Different or stale backup. Read the slot again and reapply your edits.")
        return validate(desired)
    # Restore only editable fields. Reject changes to identity, enabled stages or hardware policy.
    restored = deepcopy(current)
    restored["names"] = source["names"]
    for i in keymap(current).values():
        color = source["colors"][i]
        if current["pid"] in RED:
            color = color[:3] + current["colors"][i][3:]
        restored["colors"][i] = color
    if "mouse" in restored:
        if setting_changes(current, source):
            require(restore_settings, "Mouse settings differ. Review the backup and add --mouse-settings to restore them.")
            for name in SETTINGS:
                restored["mouse"][name] = source["mouse"][name]
        for i in range(6):
            if enabled(current["mouse"], i):
                restored["mouse"]["stages"][i] = source["mouse"]["stages"][i]
    require(dict(restored, colors=source["colors"]) == source, "Different device, profile, slot or mouse settings.")
    return validate(restored)


def apply(link, source, desired, path, restoring=False, approve=confirm, restore_settings=False):
    pid, slot = source["pid"], source["slot"]
    current, other = read_stable(link, pid, slot)
    require(not restore_settings or restoring and source["format"] == MOUSE_BACKUP,
            "Only version 3 mouse backups support --mouse-settings.")
    target = target_for(current, source, desired, restoring, restore_settings)
    if not show(current, target):
        return
    # Make all reports before writing. No raw commands or addresses are supplied by files.
    reports = [packet.ljust(64, b"\0") for packet in packets(current, target)]
    require(reports and all(len(packet) == 64 for packet in reports), "Invalid write plan.")
    backup(path, current)
    print(f"Verified recovery file {path}")
    verb = "RESTORE" if restoring else "SAVE"
    scope = " PROFILE" if target["names"]["profile"] != current["names"]["profile"] else ""
    if setting_changes(current, target):
        scope += " SETTINGS"
    require(approve(f"{verb} {pid} {slot}{scope}"), "Cancelled before writing.")
    require(capture(link, pid, slot) == (current, other), "Device changed during confirmation.")
    require(read_json(path) == current, "Recovery file changed during confirmation.")
    try:
        time.sleep(0.1)
        for packet in reports:
            link.send(packet)
        time.sleep(0.1)
        require(read_stable(link, pid, slot) == (target, other),
                "Readback does not match the expected contents.")
    except (OSError, ValueError, KeyboardInterrupt) as exc:
        raise ValueError(f"Save unverified. A partial change is possible. Keep {path} and read again. {exc}") from exc
    print("Saved. Profile IDs, names and all captured settings verified.")


def sample(pid, slot):
    check_target(pid, slot)
    layout = 1 if pid in MICE else 0
    count = MICE[pid] + 6 if pid in MICE else 144
    data = dict(format=BACKUP, pid=pid, slot=slot, firmware="0205", layout=layout,
                names={"profile": "Desktop", "slot": f"Mode {slot}"}, device=DEMO, profile=DEMO,
                rows=rows(pid, layout), colors=["#700000" if pid in RED else "#194853"] * count)
    if pid in MICE:
        data["format"] = MOUSE_BACKUP
        data["mouse"] = dict(mask=63, default=2, lift=3, snap=0, snapByte=5,
                             stages=[[n, n] for n in (400, 800, 1600, 2400, 3200, 6400)])
    return validate(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    for name in ("read", "demo"):
        cmd = actions.add_parser(name)
        cmd.add_argument("pid", choices=MODELS, type=str.upper)
        cmd.add_argument("slot", type=int)
        cmd.add_argument("output", type=Path)
    for name in ("review", "save", "restore"):
        cmd = actions.add_parser(name)
        cmd.add_argument("file", type=Path)
        if name != "review":
            cmd.add_argument("--backup", type=Path, required=True)
        if name == "restore":
            cmd.add_argument("--mouse-settings", action="store_true", help="Also restore default DPI, lift and angle snapping from a v3 backup")
    args = parser.parse_args()
    if args.action in ("read", "demo"):
        pid, slot = args.pid, args.slot
        check_target(pid, slot)
        if args.action == "demo":
            backup(args.output, sample(pid, slot))
            return
    else:
        document = read_json(args.file)
        if args.action == "restore":
            source, target = validate(document), None
            require(not args.mouse_settings or source["format"] == MOUSE_BACKUP,
                    "Only version 3 mouse backups support --mouse-settings.")
        else:
            source, target = edited(document)
        if args.action == "review":
            show(source, target)
            return
        require(source["device"] != DEMO, "Demo files are offline only.")
        pid, slot = source["pid"], source["slot"]
    require(sys.platform == "win32", "Device access requires Windows.")
    from onboard_hid import open_keyboard
    with open_keyboard(pid) as link:
        if args.action == "read":
            data, _ = read_stable(link, pid, slot)
            backup(args.output, data)
            print(f"Verified {MODELS[pid]} slot {slot}. Open {args.output} in onboard.html.")
        else:
            apply(link, source, target, args.backup, restoring=args.action == "restore",
                  restore_settings=getattr(args, "mouse_settings", False))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RecursionError, EOFError, KeyboardInterrupt) as error:
        sys.exit(f"Stopped. {error}")
