# SPDX-License-Identifier: GPL-3.0-or-later
"""Review an iCUE profile and append one inactive scene to a new noCUE backup."""

import argparse
import copy
import hashlib
import json
import re
import stat
import sys
import unicodedata
from pathlib import Path

from backup import MAX_BACKUP, Backup, encode, require
from icue import MAX_EXPORT, inspect_export

# Extra controls exposed in crates/{legacy,peripheral,headset}. No ordinary typing or primary buttons.
BUTTON = re.compile(
    r"g[1-6]|side(?:[1-9]|1[0-2])|fn\+(?:f[1-9]|f1[0-2]|left|right|up|down|l|m|n|x|period|slash)"
    r"|(?:dial|wheel)\.(?:left|right|press)|(?:left\.|right\.)?(?:back|forward)|middle|extra|stream\.deck"
    r"|sniper|(?:dpi|profile)(?:\.(?:up|down))?|volume\.(?:up|down)|mute|stop|play|next|previous"
    r"|brightness|lock|game|record|logo"
)


def _read(path, limit):
    require(stat.S_ISREG(path.stat().st_mode), "Choose a regular file.")
    with path.open("rb") as src:
        data = src.read(limit + 1)
    require(len(data) <= limit, f"Choose a file up to {limit // 1048576} MiB.")
    return data


def _write_new(path, chunks):
    require(path.suffix.lower() == ".nocue" and ":" not in path.name, "Choose a new .nocue file.")
    # Exclusive creation also protects the source and base if an alias is supplied.
    out = path.open("xb")
    try:
        with out:
            for chunk in chunks:
                out.write(chunk)
    except BaseException:
        path.unlink(missing_ok=True)
        raise


def _clean(text, limit):
    return (0 < len(text) <= limit and text.strip() == text and
            all(unicodedata.category(c) not in {"Cc", "Cf", "Cs", "Zl", "Zp"} for c in text))


def _known(base):
    devices = set(base.settings["devices"])
    zones = sorted(base.settings["lighting"]["zoneOverrides"])
    devices.update(z.partition("/")[0] for z in zones)
    buttons = set()
    if base.keys is not None:
        for layer in (base.keys["usual"], *base.keys["scenes"].values()):
            devices.update(layer)
            buttons.update(f"{device}/{key}" for device, jobs in layer.items() for key in jobs)
    return {"devices": sorted(devices), "usual_lighting_overrides": zones, "assigned_buttons": sorted(buttons)}


def _mapping(value, prefix, items):
    source, _, target = value.partition("=")
    require(source.startswith(prefix) and source in items and target, f"Use {prefix}1=TARGET from this report.")
    item = items[source]
    require("skipped" not in item, f"{source} cannot be converted. See its report.")
    return source, target, item


def _prepare(report, base, name, lights, keys, fingerprint):
    require(_clean(name, 60), "Choose a single-line --name of 1 to 60 characters.")
    require(len(lights) <= 501 and len(keys) <= 512, "Too many mappings.")
    sid = "icue-" + hashlib.sha256(encode([fingerprint, name])).hexdigest()[:32]
    scene = {"id": sid, "name": name}
    assignments = {}
    selected = {"lighting": {}, "keys": {}}
    warnings = []
    devices = set(report["base_targets"]["devices"])
    if lights:
        lighting = scene["lighting"] = copy.deepcopy(base.settings["lighting"])
        zones = lighting["zoneOverrides"]
        warnings.append("The scene copies current lighting, including brightness and unmapped overrides. "
                        "A zone override takes priority over a device override, then the default effect.")
        if not lighting.get("enabled", True) or lighting.get("brightness") == 0:
            warnings.append("The base lights are off. The scene keeps them off.")
        for value in lights:
            source, target, item = _mapping(value, "L", report["items"])
            require(target not in selected["lighting"], "Choose only one layer per lighting target.")
            selected["lighting"][target] = source
            # Include the defaults used by noCUE on restore so the size check accounts for them.
            effect = {"speed": 50, "reverse": False, "sensorId": "cooler.coolant", "low": 30.0, "high": 50.0,
                      **item["effect"]}
            if target == "*":
                lighting["effect"] = effect
            else:
                parts = target.split("/")
                require(len(parts) <= 2 and all(_clean(p, 200) for p in parts), "Use DEVICE or DEVICE/ZONE.")
                if parts[0] not in devices:
                    warnings.append(f"{source} names a lighting device absent from the backup. Check its ID.")
                if target in zones:
                    warnings.append(f"{source} replaces an existing override only in the new scene.")
                zones[target] = effect
        require(len(zones) <= 500, "The new scene would exceed 500 lighting overrides.")
    if keys:
        warnings.append("Check every selected key and step. Shortcuts can change files or trigger actions in "
                        "the foreground app. Only use trusted profiles and backups.")
        for value in keys:
            source, target, item = _mapping(value, "K", report["items"])
            device, _, button = target.partition("/")
            require(_clean(device, 200) and len(device.encode()) <= 256 and BUTTON.fullmatch(button),
                    "Use DEVICE/BUTTON with a supported extra control such as g1 or side1.")
            require(target not in selected["keys"], "Choose only one assignment per button.")
            if device not in devices:
                warnings.append(f"{source} names a key device absent from the backup. Check its ID.")
            selected["keys"][target] = source
            assignments.setdefault(device, {})[button] = item["job"]
    report["new_scene"] = {"id": sid, "name": name, "selected": False, "mappings": selected}
    sources = dict.fromkeys(source for group in selected.values() for source in group.values())
    report["review_items"] = {sid: {k: v for k, v in report["items"][sid].items() if k != "job"}
                              for sid in sources}
    report["warnings"] = warnings
    report["review_code"] = hashlib.sha256(encode([fingerprint, report["base_sha256"], scene,
                                                    assignments, selected])).hexdigest()[:24]
    return base.parts(scene, assignments)


def plan(raw, original=None, name=None, lights=(), keys=()):
    report = inspect_export(raw)
    fingerprint = report["source_sha256"] = hashlib.sha256(raw).hexdigest()
    report["counts"] = {
        "available_lights": sum("effect" in i for i in report["items"].values()),
        "available_assignments": sum("job" in i for i in report["items"].values()),
        "unsupported_items": sum("skipped" in i for i in report["items"].values()),
    }
    report["notice"] = ("Only explicitly mapped items will be included. No device detection, program links, "
                        "hardware profiles, fan settings or automatic activation.")
    if original is not None:
        base = Backup.read(original)
        report["base_sha256"] = hashlib.sha256(original).hexdigest()
        report["base_targets"] = _known(base)
        report["base_has_keys"] = base.keys is not None
    if not lights and not keys:
        return report, None
    require(original is not None, "Supply --base with a fresh, trusted noCUE backup.")
    return report, _prepare(report, base, name if name is not None else report["profile"], lights, keys, fingerprint)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("profile", type=Path, help="One UTF-8 XML .cueprofile export")
    parser.add_argument("--base", type=Path, help="Fresh noCUE backup to preserve")
    parser.add_argument("--name", help="Name for the new scene, up to 60 characters")
    parser.add_argument("--light", action="append", default=[], metavar="L1=DEVICE[/ZONE]",
                        help="Map one layer to a device, zone or * for the default effect. Repeat as needed.")
    parser.add_argument("--key", action="append", default=[], metavar="K1=DEVICE/BUTTON",
                        help="Map an assignment to an extra control. Repeat as needed.")
    parser.add_argument("--approve", help="Review code shown by a previous dry run with the same mappings")
    parser.add_argument("--output", type=Path, help="New .nocue backup. Never overwrites a file.")
    args = parser.parse_args(argv)
    try:
        raw = _read(args.profile, MAX_EXPORT)
        original = _read(args.base, MAX_BACKUP) if args.base else None
        report, chunks = plan(raw, original, args.name, args.light, args.key)
        if args.output is not None or args.approve is not None:
            require(chunks is not None and args.output is not None, "Map at least one item and supply --output.")
            require(args.approve == report["review_code"],
                    "Run without --output and --approve, review the report, then use its --approve code.")
            _write_new(args.output, chunks)
            report["saved"] = str(args.output)
        print(json.dumps(report, indent=2, ensure_ascii=True))
        return 0
    except (OSError, ValueError) as exc:
        print(f"Migration failed. {ascii(str(exc))}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
