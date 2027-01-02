# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare iCUE 5 fan and pump rules with a trusted backup. Only a scene reference can be written."""

import hashlib
import math
import re

from backup import clean, require, valid_name
from icue import MAX_ITEMS, _field, cereal

# crates/engine/src/{catalog,curves,rules}.rs, crates/core/src/{config,device}.rs
MAX_CURVES_BYTES = 16_000_000
PRESETS = ("quiet", "balanced", "performance", "max")
RPM_WARNING = "An RPM target needs a fan with a valid speed reading. Affected channels otherwise run at full speed."
OVERRIDES = ("overrides", "fanOverrides", "groups")


def _rpm(value):
    require(type(value) is int and 300 <= value <= 6000, "Fan targets must be between 300 and 6000 RPM.")
    return {"kind": "rpm", "targetRpm": value}


def _saved_rule(rule, pump=False):
    """Compare only the fields used by the selected mode, including serde defaults."""
    require(isinstance(rule, dict), "Invalid saved cooling rule.")
    kind = rule.get("kind", "fixed")
    if kind == "rpm":
        require(not pump, "A pump cannot use an RPM target.")
        return _rpm(rule.get("targetRpm"))
    minimum = 50 if pump else 0

    def percent(value):
        require(type(value) is int and minimum <= value <= 100, "Invalid saved duty.")
        return value

    if kind == "fixed":
        return {"kind": "fixed", "fixedPercent": percent(rule.get("fixedPercent", 100))}
    sensor = rule.get("sensorId", "cooler.coolant")
    points = rule.get("points")
    require(kind == "curve" and clean(sensor, 401) and isinstance(points, list) and 1 <= len(points) <= 16,
            "Invalid saved curve.")
    result = []
    for point in points:
        require(isinstance(point, dict), "Invalid saved point.")
        temp = point.get("temperature")
        duty = percent(point.get("percent", 100))
        require(type(temp) in (int, float) and 0 <= temp <= 120
                and (not result or (result[-1]["temperature"] < temp and result[-1]["percent"] <= duty)),
                "Invalid saved point or curve order.")
        result.append({"temperature": temp, "percent": duty})
    return {"kind": "curve", "sensorId": sensor, "points": result}


def targets(settings):
    result = {key: {"name": key.title(), "built_in": True} for key in PRESETS}
    profiles = settings["cooling"].get("profiles", [])
    require(isinstance(profiles, list) and len(profiles) <= 50, "Invalid cooling profile list.")
    seen = set(PRESETS)
    for profile in profiles:
        require(isinstance(profile, dict) and clean(profile.get("id"), 64)
                and valid_name(profile.get("name")), "Invalid cooling profile ID or name.")
        key = profile["id"]
        require(key.casefold() not in seen, "Ambiguous cooling profile ID. Save a fresh backup.")
        seen.add(key.casefold())
        entry = result[key] = {"name": profile["name"]}
        try:
            fans = _saved_rule(profile.get("fans", {}))
            pump = _saved_rule(profile.get("pump", {}), pump=True)
            for field in OVERRIDES:
                rules = profile.get(field, {})
                require(isinstance(rules, dict), "Invalid saved overrides.")
                if rules:
                    entry[field] = {target: _saved_rule(rule) for target, rule in rules.items()}
            entry.update(fans=fans, pump=pump)
        except ValueError as exc:
            entry["skipped"] = str(exc)
    return result


def _sensor(value):
    # The device serial in the middle is private and is deliberately absent from reports.
    match = re.fullmatch(r"vid<[^<>]*>pid<([^<>]*)>.*senstype<([^<>]*)>(?:sensindex<([^<>]*)>)?", value)
    if not value:
        return "cooler.coolant", False
    require(match, "Unreadable sensor ID.")
    product, kind, index = match.groups()
    if product == "000002" and kind.startswith("Temperature"):
        return "cpu.temperature", True
    if product == "000007" and kind == "Temperature":
        return "gpu.temperature", True
    require(kind == "temperature", "Unsupported sensor.")
    if product in ("3100", "3122"):
        if index == "1":
            return "cooler.probe", True
        if index in (None, "", "0"):
            return "cooler.coolant", True
    return "cooler.coolant", False


def _number(node, field, maximum):
    raw = _field(node, field, "").strip()
    reason = f"Invalid {field}. Check the curve in noCUE."
    require(re.fullmatch(r"[0-9eE.+-]{1,48}", raw), reason)
    try:
        value = float(raw)
    except ValueError as exc:
        raise ValueError(reason) from exc
    require(0 <= value <= maximum, reason)
    return value


def _percent(node, field):
    # Rust rounds positive halves up.
    fraction, whole = math.modf(_number(node, field, 100))
    return int(whole) + (fraction >= 0.5)


def _points(rows, minimum, notes):
    # Refuse damaged points instead of guessing which repairs the app made.
    given = []
    for point in rows:
        enabled = _field(point, "enabled", "true").strip()
        require(enabled in ("true", "false"), "Invalid point switch.")
        if enabled == "true":
            given.append((_number(point, "sensorValue", 120), _percent(point, "rpmPercents")))
    fastest = minimum
    by_temp = {}
    for temp, percent in sorted(given):
        fastest = max(fastest, percent)
        by_temp[temp] = fastest
    points = list(by_temp.items())
    if len(points) > 16:
        size = len(points)
        points = [(points[i * size // 16][0], points[(i + 1) * size // 16 - 1][1]) for i in range(16)]
    if given != points:
        name = "Pump" if minimum else "Fan"
        notes.append(f"{name} points adjusted to noCUE limits. Check the resulting temperatures and speeds.")
    return [{"temperature": temp, "percent": duty} for temp, duty in points]


def _source_rules(data, notes):
    mode = _field(data, "fanMode", "").strip()
    pump_rows = [row for row in data.findall("pumpCurve") if len(row)]
    require(len(pump_rows) <= 1, "Ambiguous pump curves.")
    pump_points = _points(pump_rows[0], 50, notes) if pump_rows else []
    if mode == "Custom" or pump_points:
        sensor, known = _sensor(_field(data, "sensorId", "").strip())
    if mode == "FixedRpm":
        raw = _field(data, "fixedRpm", "").strip()
        fans = _rpm(int(raw) if re.fullmatch("[0-9]{1,5}", raw) else None)
        notes.append(RPM_WARNING)
    elif mode == "FixedPercentage":
        fans = {"kind": "fixed", "fixedPercent": _percent(data, "fixedPercents")}
    elif mode == "Custom":
        lists = data.findall("customModePoints")
        require(len(lists) == 1, "Missing or ambiguous fan curve.")
        points = _points(lists[0], 0, notes)
        require(points, "No enabled fan points.")
        if not known:
            notes.append("The sensor is uncertain. noCUE substitutes coolant. Check every temperature.")
        fans = {"kind": "curve", "sensorId": sensor, "points": points}
    else:
        raise ValueError("Unsupported fan mode.")
    if pump_points and known:
        pump = {"kind": "curve", "sensorId": sensor, "points": pump_points}
    else:
        pump = {"kind": "fixed", "fixedPercent": 100}
        if pump_points:
            notes.append("Uncertain pump sensor. noCUE uses full pump speed.")
    return fans, pump


def _known_versions(root, stores):
    # cereal normally emits each class version just once, even across devices.
    if any(v.text != "500" for v in root.findall("value0/cereal_class_version")):
        return False
    versions = (("cereal_class_version", "503"), ("base/cereal_class_version", "303"),
                ("customModePoints/*/cereal_class_version", "301"))
    return all(v.text == expected for store in stores for data in store.iterfind("base/configurations/*/ptr_wrapper/data")
               for path, expected in versions for v in data.iterfind(path))


def compare(raw, profiles):
    """Software configurations only. The app assigns fresh IDs on import, so compare both rules."""
    require(len(raw) <= MAX_CURVES_BYTES, "Choose cooling XML up to 16,000,000 bytes.")
    root = cereal(raw)
    stores = root.findall("value0/storages/*/value/software/ptr_wrapper/data")
    require(stores and any(s.find("base/configurations") is not None for s in stores),
            "Choose iCUE 5 cooling/configurations with software settings.")
    items = {}
    result = {"source_sha256": hashlib.sha256(raw).hexdigest(), "items": items, "presets_skipped": 0, "warnings": []}
    if not _known_versions(root, stores):
        result["warnings"].append("Unfamiliar iCUE cooling version. Check all fan and pump settings before use.")
    for store in stores:
        require(_field(store, "isHardware", "false") == "false", "Expected a software cooling store.")
        for obj in store.findall("base/configurations/*"):
            if obj.findtext("ptr_wrapper/data/base/predefined") == "true":
                result["presets_skipped"] += 1
                continue
            require(len(items) < MAX_ITEMS, "Too many cooling configurations.")
            item = items[f"C{len(items) + 1}"] = {"notes": [], "matching_profile_ids": []}
            try:
                rows = obj.findall("ptr_wrapper/data")
                require(len(rows) == 1 and len(rows[0].findall("base")) == 1, "Shared or missing configuration.")
                data = rows[0]
                require(_field(data, "base/predefined") == "false", "Unknown preset flag.")
                item["name"] = _field(data, "base/name", "").strip()[:60] or "iCUE curve"
                fans, pump = _source_rules(data, item["notes"])
                item.update(fans=fans, pump=pump)
                item["matching_profile_ids"] = [
                    key for key, saved in profiles.items()
                    if saved.get("fans") == fans and saved.get("pump") == pump
                    and not any(field in saved for field in OVERRIDES)
                ]
                if not item["matching_profile_ids"]:
                    item["notes"].append("No match. Import and review this curve in noCUE, then save a fresh backup.")
            except ValueError as exc:
                item["skipped"] = str(exc)
    return result


def select(mapping, profiles, comparison, warnings):
    if comparison is None:
        source, key = None, mapping
    else:
        source, _, key = mapping.partition("=")
        item = comparison["items"].get(source)
        require(item is not None and key in item["matching_profile_ids"],
                "With --curves, use C1=PROFILE_ID from that curve's matching_profile_ids.")
        warnings.extend(comparison["warnings"])
        warnings.extend(item["notes"])
    require(key in profiles and "skipped" not in profiles[key], "Choose an exact cooling profile ID from base_targets.")
    target = profiles[key]
    warnings.append("This scene selects an existing cooling profile when activated. Check it again in noCUE before use.")
    if any(field in target for field in OVERRIDES):
        warnings.append("This profile has group or channel overrides. Check them under base_targets.")
    overrides = (rule for field in OVERRIDES for rule in target.get(field, {}).values())
    if source is None and (target.get("fans", {}).get("kind") == "rpm" or any(rule["kind"] == "rpm" for rule in overrides)):
        warnings.append(RPM_WARNING)
    return {"profileId": key, "name": target["name"], "matched_curve": source}
