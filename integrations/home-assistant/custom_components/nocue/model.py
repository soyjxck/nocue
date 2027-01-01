# SPDX-License-Identifier: GPL-3.0-or-later
"""Translate the public /api/state snapshot into indexed readings and choices."""

from collections import Counter
from dataclasses import dataclass, field
from math import isfinite
from typing import Any


@dataclass(frozen=True)
class Reading:
    name: str
    kind: str
    value: str | float | bool | None
    attributes: dict[str, Any] | None = None


@dataclass
class Snapshot:
    sensors: dict[str, Reading] = field(default_factory=dict)
    binary: dict[str, Reading] = field(default_factory=dict)
    scenes: dict[str, str] = field(default_factory=dict)
    active: list[str] = field(default_factory=list)
    settings: dict[str, str | int | bool] = field(default_factory=dict)
    choices: dict[str, dict[str, str]] = field(default_factory=dict)


def _text(value: Any) -> str:
    if not isinstance(value, str):
        raise ValueError("Expected text")
    return value


def _flag(value: Any) -> bool:
    if not isinstance(value, bool):
        raise ValueError("Expected a flag")
    return value


def _number(value: Any) -> float | None:
    # A missing reading is unknown. Zero can be a genuine stopped fan.
    if type(value) in (int, float) and isfinite(value):
        return value
    return None


def _rows(value: Any) -> list[dict]:
    if not isinstance(value, list) or not all(isinstance(row, dict) for row in value):
        raise ValueError("Expected a list of objects")
    return value


def _catalog(rows: list[dict]) -> dict[str, str]:
    """Index by the ID sent back to noCUE. Select labels need to be unique."""
    names = Counter(_text(row["name"]) for row in rows)
    result = {}
    used = set()
    for row in rows:
        key = _text(row["id"])
        if not key or key in result:
            raise ValueError("Missing or duplicate choice ID")
        label = row["name"] or key
        if names[label] > 1:
            label = f"{label} ({key})"
        while label in used:
            label += " (2)"
        result[key] = label
        used.add(label)
    return result


def _named(rows: list[dict]):
    # Unlike sensors, devices and channels have no public IDs. Preserve identity
    # across unrelated reordering. Identical names need an occurrence number.
    counts = Counter()
    for row in rows:
        kind, name = _text(row["kind"]), _text(row["name"])
        counts[kind, name] += 1
        n = counts[kind, name]
        yield f"{kind}:{n}:{name}", name if n == 1 else f"{name} ({n})", row


def _telemetry(state: Snapshot, data: dict) -> None:
    for row in _rows(data["sensors"]):
        key = _text(row["key"])
        kind = _text(row["kind"])
        name = _text(row["name"]) or key
        value = _number(row["value"])
        if kind == "switch":
            flag = bool(value) if value is not None else None
            state.binary[f"sensor:{key}"] = Reading(name, kind, flag)
        else:
            state.sensors[f"sensor:{kind}:{key}"] = Reading(name, kind, value)

    for key, name, row in _named(_rows(data["channels"])):
        for field_name, suffix, kind in (
            ("rpm", "speed", "speed"),
            ("duty", "duty", "percent"),
            ("target", "target", "percent"),
        ):
            state.sensors[f"channel:{field_name}:{key}"] = Reading(
                f"{name} {suffix}", kind, _number(row[field_name]), {"kind": row["kind"]}
            )

    devices = _rows(data["devices"])
    for key, name, row in _named(devices):
        state.binary[f"device:{key}"] = Reading(
            f"{name} connected", "connectivity", _flag(row["connected"]),
            {field: row[field] for field in ("kind", "firmware", "zones")},
        )
    state.sensors["connected"] = Reading(
        "Connected devices", "count", sum(row["connected"] for row in devices)
    )


def _status(state: Snapshot, data: dict) -> None:
    cooling = _text(data["cooling"])
    if cooling not in ("normal", "disconnected", "critical", "failsafe", "blocked"):
        raise ValueError("Unknown cooling status")
    state.sensors["cooling"] = Reading("Cooling status", "text", cooling)
    state.binary["cooling_problem"] = Reading(
        "Cooling problem", "problem", cooling in ("critical", "failsafe", "blocked")
    )
    alerts = [
        {"level": _text(row["level"]), "message": _text(row["message"])}
        for row in _rows(data["alerts"])
    ]
    levels = Counter(row["level"] for row in alerts)
    priorities = ("critical", "warning", "info")
    if levels.keys() - set(priorities):
        raise ValueError("Unknown alert severity")
    severity = next((s for s in priorities if levels[s]), "none")
    state.sensors["alerts"] = Reading(
        "Alerts", "count", len(alerts), {"severity": severity, "alerts": alerts}
    )
    state.binary["alert"] = Reading(
        "Warning or critical alert", "problem", severity in ("warning", "critical"),
        {"severity": severity},
    )
    preset = data["preset"]
    edge = data.get("edge")
    style = None
    if preset is not None and isinstance(edge, dict):
        style = {k: edge[k] for k in ("columns", "brightness", "contrast", "charts") if k in edge}
    state.sensors["preset"] = Reading(
        "XENEON EDGE preset", "text", "none" if preset is None else _text(preset), style
    )


def _configuration(state: Snapshot, data: dict) -> None:
    settings = data["controls"]
    effective = _text(data["profile"])
    state.sensors["profile"] = Reading(
        "Effective cooling profile", "text", effective or None,
        {"base_profile": _text(settings["profile"])} if settings is not None else None,
    )
    if settings is None:
        # Live telemetry can arrive before the service sends the configuration.
        return
    brightness = settings["brightness"]
    if type(brightness) is not int or not 0 <= brightness <= 100:
        raise ValueError("Invalid brightness")
    state.settings = {"lights": _flag(settings["lights"]), "brightness": brightness}
    for key in ("profile", "effect"):
        state.choices[key] = _catalog(_rows(settings[key + "s"]))
        state.settings[key] = _text(settings[key])

    scenes = _rows(data["scenes"])
    state.scenes = _catalog(scenes)
    state.active = [row["id"] for row in scenes if _flag(row["active"])]
    state.sensors["active_scenes"] = Reading(
        "Active scenes", "count", len(state.active),
        {"ids": state.active, "names": [state.scenes[key] for key in state.active]},
    )


def parse_state(data: Any) -> Snapshot:
    """Fail an incomplete poll instead of synthesizing a healthy empty system."""
    state = Snapshot()
    try:
        _status(state, data)
        _telemetry(state, data)
        _configuration(state, data)
    except (KeyError, TypeError, ValueError, OverflowError) as err:
        raise ValueError("Invalid noCUE state") from err
    return state
