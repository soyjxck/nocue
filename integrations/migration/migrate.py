# SPDX-License-Identifier: GPL-3.0-or-later
"""Review iCUE or portable profiles, add inactive scenes to a backup, or export a scene."""

import argparse
import copy
import hashlib
import json
import os
import stat
import sys
from collections import Counter
from dataclasses import dataclass
from pathlib import Path
from typing import Sequence

import cooling
from actions import BUTTON, playback
from backup import MAX_BACKUP, MIB, Backup, decode, device_id, effect, encode, lighting, option, require, valid_name
from icue import MAX_EXPORT, MAX_ITEMS, inspect_export

FORMAT = "noCUE scene"
PORTABLE_LIMIT = 2 * MIB
KEY_WARNING = ("Check every selected key and step. Shortcuts can change files or trigger actions in "
               "the foreground app. Only use trusted profiles and backups.")


@dataclass(frozen=True)
class Source:
    raw: bytes
    name: str | None
    lights: Sequence[str]
    keys: Sequence[str]
    options: Sequence[str]
    cooling_link: str | None

    def mapped(self):
        return bool(self.lights or self.keys or self.options) or self.cooling_link is not None


def _regular_name(path):
    reserved = os.path.isreserved(path) if hasattr(os.path, "isreserved") else path.is_reserved()
    return not reserved and ":" not in path.name


def _read(path, limit):
    require(_regular_name(path) and stat.S_ISREG(path.stat().st_mode),
            "Choose a regular file.")
    with path.open("rb") as src:
        data = src.read(limit + 1)
    size = f"{limit:,} bytes" if limit % MIB else f"{limit // MIB} MiB"
    require(len(data) <= limit, f"Choose a file up to {size}.")
    return data


def _write_new(path, chunks):
    require(_regular_name(path) and path.suffix.lower() in (".nocue", ".json"),
            "Choose a new .nocue or .json file.")
    # Exclusive creation also protects the source and base if an alias is supplied.
    out = path.open("xb")
    try:
        with out:
            for chunk in chunks:
                out.write(chunk)
    except BaseException:
        path.unlink(missing_ok=True)
        raise


def _known(base):
    devices = set(base.settings["devices"])
    zones = sorted(base.settings["lighting"]["zoneOverrides"])
    devices.update(z.partition("/")[0] for z in zones)
    buttons = set()
    opening = 0
    if base.keys is not None:
        for layer in (base.keys["usual"], *base.keys["scenes"].values()):
            devices.update(layer)
            buttons.update(f"{device}/{key}" for device, jobs in layer.items() for key in jobs)
            opening += sum(isinstance(job, dict) and "open" in job for jobs in layer.values() for job in jobs.values())
    options = {device: sorted(d["options"]) for device, d in base.settings["devices"].items() if d.get("options")}
    return {"devices": sorted(devices), "usual_lighting_overrides": zones, "assigned_buttons": sorted(buttons),
            "saved_device_options": options, "existing_open_jobs": opening,
            "cooling_profiles": cooling.targets(base.settings)}


def _button(device, button):
    require(device_id(device) and len(device.encode()) <= 256 and BUTTON.fullmatch(button),
            "Use DEVICE/BUTTON with a supported extra control such as g1 or side1.")


def _inventory(report):
    report["counts"] = {
        "available_lights": sum("effect" in i for i in report["items"].values()),
        "available_assignments": sum("job" in i for i in report["items"].values()),
        "available_options": sum("values" in i for i in report["items"].values()),
        "unsupported_items": sum("skipped" in i for i in report["items"].values()),
        "other_omissions": sum(report["other_fields_skipped"].values()),
    }
    return report


def _portable(scene, jobs, *, exporting=False):
    """Build a fresh allowlisted document. Never transfer original scene IDs or opaque jobs."""
    require(isinstance(scene, dict) and valid_name(scene.get("name")) and isinstance(jobs, dict),
            "Invalid scene name or assignments.")
    safe = {"name": scene["name"]}
    result = {"format": FORMAT, "version": 1, "scene": safe, "assignments": {}}
    items, counts, skipped, omitted = {}, Counter(), Counter(), []

    def add(prefix, target, **fields):
        require(len(items) < MAX_ITEMS, "Too many portable items.")
        counts[prefix] += 1
        items[f"{prefix}{counts[prefix]}"] = {"target": target, **fields}

    # Export omissions are reported without copying program paths, text payloads or media.
    # Portable files supplied for import have a closed schema, even for unmapped items.
    extras = set(scene) - {"name", "lighting", "options"}
    if exporting:
        skipped.update(extras - {"id"})
    else:
        require(not extras, "Unsupported portable scene fields.")
    report = {"profile": safe["name"], "format": FORMAT, "items": items}
    if "lighting" in scene:
        lights = safe["lighting"] = lighting(scene["lighting"])
        report["lighting"] = {"enabled": lights["enabled"], "brightness": lights["brightness"]}
        add("L", "*", effect=lights["effect"])
        for target, own in lights["zoneOverrides"].items():
            add("L", target, effect=own)
    options = scene.get("options", {})
    require(isinstance(options, dict) and len(options) <= 200, "Invalid scene options.")
    for device, settings in options.items():
        require(device_id(device) and isinstance(settings, dict) and len(settings) <= 200, "Invalid device options.")
        for key, value in settings.items():
            try:
                option(key, value)
            except ValueError as exc:
                if not exporting:
                    raise
                skipped["unsupported device option"] += 1
                if len(omitted) < MAX_ITEMS:
                    omitted.append({"target": f"{device}/{key[:200]}", "skipped": str(exc)})
                continue
            safe.setdefault("options", {}).setdefault(device, {})[key] = value
            add("O", f"{device}/{key}", values={key: value})
    for device, buttons in jobs.items():
        require(device_id(device) and isinstance(buttons, dict) and buttons, "Invalid assignment device.")
        for button, job in buttons.items():
            try:
                _button(device, button)
                steps = playback(job)
            except ValueError as exc:
                if not exporting:
                    raise
                skipped[str(exc)] += 1
                if len(omitted) < MAX_ITEMS:
                    omitted.append({"target": f"{device}/{button}", "skipped": str(exc)})
                continue
            require(counts["K"] < 512, "Too many assignments.")
            result["assignments"].setdefault(device, {})[button] = job
            add("K", f"{device}/{button}", job=job, playback=steps)
    report["other_fields_skipped"] = dict(sorted(skipped.items()))
    if omitted:
        report["omitted_targets"] = omitted
    return report, result


def _portable_bytes(result):
    content = encode(result) + b"\n"
    require(len(content) <= PORTABLE_LIMIT, "The portable profile exceeds 2 MiB.")
    return [content]


def export_scene(raw, scene_id=None, include_keys=False):
    base = Backup.read(raw)
    scenes = base.settings.get("scenes", [])
    fingerprint = hashlib.sha256(raw).hexdigest()
    if scene_id is None:
        require(not include_keys, "Select a scene before including assignments.")
        return {"source_sha256": fingerprint, "scenes": [{"id": s["id"], "name": s["name"]} for s in scenes],
                "has_keys": base.keys is not None, "targets": _known(base)}, None
    scene = next((s for s in scenes if s["id"] == scene_id), None)
    require(scene is not None, "Choose an existing scene ID. List the backup without --export-scene first.")
    require(not include_keys or base.keys is not None, "The backup has no key section.")
    jobs = base.keys["scenes"].get(scene_id, {}) if base.keys is not None else {}
    report, result = _portable(scene, jobs if include_keys else {}, exporting=True)
    if jobs and not include_keys:
        report["other_fields_skipped"]["assignments excluded by default"] = sum(map(len, jobs.values()))
    report["source_sha256"] = fingerprint
    report["export_scene"] = scene_id
    report["notice"] = "Portable noCUE JSON includes device IDs. Review it before sharing."
    if result["assignments"]:
        report["warnings"] = [KEY_WARNING]
    if not report["items"]:
        report["notice"] = "No supported items selected. Nothing can be exported."
        return _inventory(report), None
    report["review_code"] = hashlib.sha256(encode([fingerprint, scene_id, include_keys, result])).hexdigest()[:24]
    return _inventory(report), _portable_bytes(result)


def _inspect(raw):
    if raw.removeprefix(b"\xef\xbb\xbf").lstrip().startswith(b"{"):
        require(len(raw) <= PORTABLE_LIMIT, "Choose portable JSON up to 2 MiB.")
        doc = decode(raw, "portable profile")
        require(set(doc) == {"format", "version", "scene", "assignments"} and doc["format"] == FORMAT
                and type(doc["version"]) is int and doc["version"] == 1, "Expected noCUE scene JSON version 1.")
        report, _ = _portable(doc["scene"], doc["assignments"])
        require(report["items"], "No portable items found.")
    else:
        report = inspect_export(raw)
    report["source_sha256"] = hashlib.sha256(raw).hexdigest()
    return _inventory(report)


def _mapping(value, prefix, items):
    source, _, target = value.partition("=")
    require(source.startswith(prefix) and source in items and target, f"Use {prefix}1=TARGET from this report.")
    item = items[source]
    require("skipped" not in item, f"{source} cannot be converted. See its report.")
    return source, target, item


def _scene_id(source, name, base):
    # A deleted scene can leave keys behind. Never reactivate them, even if the
    # user restores only scenes. Keep the original ID for all other conversions.
    layers = base.keys["scenes"] if base is not None and base.keys is not None else {}
    for counter in range(len(layers) + 1):
        seed = [source, name, counter] if counter else [source, name]
        sid = "icue-" + hashlib.sha256(encode(seed)).hexdigest()[:32]
        if sid not in layers or base.has_scene(sid):
            return sid  # Backup.add still refuses an existing scene.
    raise ValueError("No free scene ID. Choose a different --name.")


def _prepare(report, base, devices, request, use_targets, include_keys):
    name = request.name if request.name is not None else report["profile"]
    lights, keys, options = request.lights, request.keys, request.options
    if use_targets:
        require(report.get("format") == FORMAT and not (lights or keys or options),
                "Use --use-targets with portable JSON and no manual light, key or option mappings.")

        def mappings(prefix):
            return [f"{source}={item['target']}" for source, item in report["items"].items() if source.startswith(prefix)]

        lights, options = mappings("L"), mappings("O")
        keys = mappings("K") if include_keys else []
    require(lights or keys or options or request.cooling_link is not None,
            "Map at least one item per source. Portable keys require --include-keys.")
    require(valid_name(name), "Choose a single-line --name of 1 to 60 characters.")
    require(len(lights) <= 501 and len(keys) <= 512 and len(options) <= MAX_ITEMS, "Too many mappings.")
    sid = _scene_id(report["source_sha256"], name, base)
    scene = {"id": sid, "name": name}
    assignments = {}
    selected = {"lighting": {}, "keys": {}, "options": {}}
    warnings = []
    if lights:
        if use_targets:
            config = scene["lighting"] = {**report["lighting"], "zoneOverrides": {}}
            warnings.append("The scene uses the exported brightness, enabled state and overrides.")
        elif base is None:
            config = scene["lighting"] = {"enabled": True, "brightness": 100, "zoneOverrides": {}}
            warnings.append("This portable scene starts with lights enabled at 100% brightness.")
        else:
            config = scene["lighting"] = copy.deepcopy(base.settings["lighting"])
            warnings.append("The scene copies usual lighting, including brightness and unmapped overrides. "
                            "A zone override takes priority over a device override, then the default effect.")
        zones = config["zoneOverrides"]
        if not config["enabled"] or config["brightness"] == 0:
            warnings.append("The scene keeps lights off.")
        for value in lights:
            source, target, item = _mapping(value, "L", report["items"])
            require(target not in selected["lighting"], "Choose only one layer per lighting target.")
            selected["lighting"][target] = source
            setting = effect(item["effect"])
            if target == "*":
                config["effect"] = setting
            else:
                parts = target.split("/")
                require(len(parts) <= 2 and all(device_id(p) for p in parts), "Use DEVICE or DEVICE/ZONE.")
                if base is not None and parts[0] not in devices:
                    warnings.append(f"{source} names a lighting device absent from the backup. Check its ID.")
                if target in zones:
                    warnings.append(f"{source} replaces an existing override only in the new scene.")
                zones[target] = setting
        require(len(zones) <= 500, "The new scene would exceed 500 lighting overrides.")
        require("effect" in config, "With --portable, also choose a default effect, such as --light L1=*.")
    if options:
        warnings.append("Check mouse model, DPI range, step size and option IDs. Unsupported values may be ignored.")
        for value in options:
            source, target, item = _mapping(value, "O", report["items"])
            device, _, key = target.partition("/")
            require(device_id(device) and key in item["values"], f"Use DEVICE and an option ID listed under {source}.")
            require(target not in selected["options"], "Choose only one value per mouse option.")
            if base is not None and device not in devices:
                warnings.append(f"{source} names a mouse absent from the backup. Check its ID.")
            selected["options"][target] = source
            scene.setdefault("options", {}).setdefault(device, {})[key] = option(key, item["values"][key])
        require(len(scene["options"]) <= 200, "The scene would exceed 200 option devices.")
    if keys:
        warnings.append(KEY_WARNING)
        for value in keys:
            source, target, item = _mapping(value, "K", report["items"])
            device, _, button = target.partition("/")
            _button(device, button)
            require(target not in selected["keys"], "Choose only one assignment per button.")
            if base is not None and device not in devices:
                warnings.append(f"{source} names a key device absent from the backup. Check its ID.")
            selected["keys"][target] = source
            assignments.setdefault(device, {})[button] = item["job"]
    report["new_scene"] = {"id": sid, "name": name, "selected": False, "mappings": selected}
    sources = dict.fromkeys(source for group in selected.values() for source in group.values())
    report["review_items"] = {source: {k: v for k, v in report["items"][source].items() if k != "job"}
                              for source in sources}
    report["unmapped"] = [s for s, item in report["items"].items() if s not in sources and "skipped" not in item]
    report["warnings"] = warnings
    return scene, assignments


def _batch(inputs, original, use_targets=False, include_keys=False, portable=False, curves=None):
    require(not include_keys or use_targets, "Use --include-keys with --use-targets or --export-scene.")
    require(1 <= len(inputs) <= 50, "Choose one to 50 profiles.")
    require(not portable or (len(inputs) == 1 and original is None and not use_targets),
            "Use --portable with one iCUE profile and no base.")
    require(original is not None or (curves is None and all(row.cooling_link is None for row in inputs)),
            "Cooling links and curve comparisons require --base with a fresh backup.")
    total = len(curves) if curves is not None else 0
    reports = []
    for request in inputs:
        total += len(request.raw)
        require(total <= 32 * MIB, "Choose profiles totalling at most 32 MiB.")
        reports.append(_inspect(request.raw))
        require(sum(len(r["items"]) for r in reports) <= MAX_ITEMS, "More than 2048 items in this batch.")
    report = reports[0] if len(reports) == 1 else {"profiles": reports}
    if len(reports) > 1:
        for index, profile in enumerate(reports, 1):
            profile["source_number"] = index
    require(not portable or report.get("format") != FORMAT, "Use --portable with an XML iCUE profile.")
    report["notice"] = ("Only mapped items will be included. No device detection, program links, "
                        "hardware profiles, new cooling rules or automatic activation.")
    base = None
    if original is not None:
        base = Backup.read(original)
        report["base_sha256"] = hashlib.sha256(original).hexdigest()
        report["base_targets"] = _known(base)
        report["base_has_keys"] = base.keys is not None
        if report["base_targets"]["existing_open_jobs"]:
            report["base_warning"] = ("The base has assignments that open programs, files or URLs. "
                                      "Replacing keys also restores those assignments. Review them in noCUE.")
    comparison = None
    if curves is not None:
        comparison = report["cooling_sources"] = cooling.compare(curves, report["base_targets"]["cooling_profiles"])
        require(len(comparison["items"]) + sum(len(r["items"]) for r in reports) <= MAX_ITEMS,
                "More than 2048 items in this batch.")
    if not use_targets and not any(request.mapped() for request in inputs):
        return report, None
    require(base is not None or portable, "Supply --base with a fresh, trusted noCUE backup or use --portable.")
    devices = set(report["base_targets"]["devices"]) if base is not None else set()
    changes = [comparison["source_sha256"]] if comparison is not None else []
    for item, request in zip(reports, inputs):
        scene, assignments = _prepare(item, base, devices, request, use_targets, include_keys)
        selected = item["new_scene"]["mappings"]
        if portable:
            _, result = _portable({k: v for k, v in scene.items() if k != "id"}, assignments)
            report["new_scene"].pop("id")
            report["review_code"] = hashlib.sha256(encode([report["source_sha256"], selected, result])).hexdigest()[:24]
            return report, _portable_bytes(result)
        link = request.cooling_link
        if link is not None:
            profiles = report["base_targets"]["cooling_profiles"]
            binding = cooling.select(link, profiles, comparison, item["warnings"])
            item["new_scene"]["cooling"] = binding
            scene["profileId"] = binding["profileId"]
        base.add(scene, assignments)
        changes.append(hashlib.sha256(encode([item["source_sha256"], scene, assignments, selected, link])).hexdigest())
    report["review_code"] = hashlib.sha256(encode([report["base_sha256"], changes])).hexdigest()[:24]
    matched = [r["new_scene"]["id"] for r in reports if r["new_scene"].get("cooling", {}).get("matched_curve")]
    return report, base.parts(any(r["new_scene"]["mappings"]["keys"] for r in reports), matched)


def plan(raw, original=None, name=None, lights=(), keys=(), options=(), use_targets=False, include_keys=False,
         portable=False, cooling_link=None, curves=None):
    return _batch([Source(raw, name, lights, keys, options, cooling_link)], original, use_targets, include_keys, portable, curves)


def _group(values, count):
    if count == 1:
        return [values]
    groups = [[] for _ in range(count)]
    for value in values:
        index, sep, rest = value.partition(":")
        require(sep and index.isascii() and index.isdigit() and len(index) <= 2 and 1 <= int(index) <= count,
                "For several profiles, prefix each mapping and name with its number, such as 2:L1=*.")
        groups[int(index) - 1].append(rest)
    return groups


def _run(args):
    count = len(args.profile)
    require(count <= 50, "Choose up to 50 profiles.")
    if args.export_scene is not None or (count == 1 and args.profile[0].suffix.lower() == ".nocue"):
        require(count == 1 and not (args.base or args.name or args.light or args.key or args.option
                                    or args.cooling or args.curves or args.use_targets or args.portable),
                "List or export from a single backup without a base, name or mappings.")
        return export_scene(_read(args.profile[0], MAX_BACKUP), args.export_scene, args.include_keys)
    groups = [_group(values, count) for values in (args.name, args.light, args.key, args.option, args.cooling)]
    inputs = []
    curves = _read(args.curves, cooling.MAX_CURVES_BYTES) if args.curves else None
    total = len(curves) if curves is not None else 0
    for path, names, lights, keys, options, links in zip(args.profile, *groups):
        require(len(names) <= 1, "Choose one name per scene.")
        require(len(links) <= 1, "Choose one cooling profile per scene.")
        raw = _read(path, MAX_EXPORT)
        total += len(raw)
        require(total <= 32 * MIB, "Choose profiles totalling at most 32 MiB.")
        inputs.append(Source(raw, names[0] if names else None, lights, keys, options, links[0] if links else None))
    original = _read(args.base, MAX_BACKUP) if args.base else None
    return _batch(inputs, original, args.use_targets, args.include_keys, args.portable, curves)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False,
                                     epilog="For batches, prefix each name and mapping with its source number, e.g. 2:L1=*.")
    parser.add_argument("profile", nargs="+", type=Path, help="XML .cueprofile, portable JSON, or a .nocue backup to list")
    parser.add_argument("--base", type=Path, help="Fresh noCUE backup to preserve")
    parser.add_argument("--name", action="append", default=[], help="Name for the new scene, up to 60 characters")
    parser.add_argument("--light", action="append", default=[], metavar="L1=DEVICE[/ZONE]",
                        help="Map one layer to a device, zone or * for the default effect. Repeat as needed.")
    parser.add_argument("--key", action="append", default=[], metavar="K1=DEVICE/BUTTON",
                        help="Map an assignment to an extra control. Repeat as needed.")
    parser.add_argument("--option", action="append", default=[], metavar="O1=DEVICE/OPTION",
                        help="Map a reviewed mouse option, such as O1=mouse/dpi.1.")
    parser.add_argument("--curves", type=Path, metavar="FILE",
                        help="Compare iCUE 5 cooling/configurations XML with profiles in --base.")
    parser.add_argument("--cooling", action="append", default=[], metavar="[C1=]PROFILE_ID",
                        help="Link a saved cooling profile or preset. With --curves, require a match such as C1=profile-2.")
    parser.add_argument("--export-scene", metavar="ID", help="Export a supported scene subset from a backup to JSON")
    parser.add_argument("--portable", action="store_true", help="Convert one XML export to portable JSON without a backup")
    parser.add_argument("--use-targets", action="store_true", help="Reuse portable JSON lighting and mouse settings")
    parser.add_argument("--include-keys", action="store_true", help="Include safe assignments on export or with --use-targets")
    parser.add_argument("--approve", help="Review code shown by a previous dry run with the same mappings")
    parser.add_argument("--output", type=Path, help="New .nocue backup or .json scene. Never overwrites a file.")
    args = parser.parse_args(argv)
    try:
        report, chunks = _run(args)
        if args.output is not None or args.approve is not None:
            require(chunks is not None and args.output is not None, "Select at least one item and supply --output.")
            suffix = ".json" if args.export_scene is not None or args.portable else ".nocue"
            require(args.output.suffix.lower() == suffix, f"Choose a new {suffix} file.")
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
