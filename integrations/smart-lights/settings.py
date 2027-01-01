# SPDX-License-Identifier: GPL-3.0-or-later
"""Validation for the local bridge, the noCUE snapshot and saved pairing data."""

from dataclasses import dataclass, field
from ipaddress import IPv4Address, IPv4Network
import json
import os
from pathlib import Path
import re


class Error(Exception):
    """Safe to display. Never include request paths, server text or secret values."""


def require(condition, message="Invalid response. Check the device and its settings."):
    if not condition:
        raise Error(message)


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "Duplicate JSON key.")
        result[key] = value
    return result


def invalid_constant(_):
    raise Error("Expected a finite JSON number.")


def decode(raw):
    try:
        return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_keys, parse_constant=invalid_constant)
    except (ValueError, RecursionError):
        raise Error("Expected valid UTF-8 JSON.") from None


def read_file(path, limit):
    try:
        with path.open("rb") as stream:
            raw = stream.read(limit + 1)
    except OSError:
        raise Error("Cannot read the file.") from None
    require(len(raw) <= limit, "File is too large.")
    return decode(raw)


LAN = tuple(map(IPv4Network, ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")))


def address(value):
    try:
        ip = IPv4Address(value) if isinstance(value, str) else None
    except ValueError:
        ip = None
    require(ip and str(ip) == value and any(ip in net for net in LAN)
            and ip.packed[-1] not in (0, 255), "Use a private IPv4 address ending in 1 to 254.")
    return value


def hue_id(value):
    require(isinstance(value, str) and re.fullmatch(
        r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}", value),
        "Use a lower-case Hue v2 resource UUID.")
    return value


def label(value):
    return isinstance(value, str) and value.strip() and value.isprintable() and len(value) <= 128


@dataclass(frozen=True)
class Look:
    rgb: tuple[int, int, int] | None = None
    scene: str | None = None


def look(kind, value):
    if isinstance(value, str) and re.fullmatch(r"#[0-9a-fA-F]{6}", value):
        return Look(rgb=tuple(bytes.fromhex(value[1:])))
    require(kind in ("hue", "nanoleaf") and isinstance(value, dict) and value.keys() == {"scene"}
            and label(value["scene"]), "Use #RRGGBB. Only Hue and Nanoleaf accept device scenes.")
    return Look(scene=hue_id(value["scene"]) if kind == "hue" else value["scene"])


@dataclass(frozen=True)
class Controller:
    vendor: str
    name: str
    leds: int


@dataclass(frozen=True)
class Device:
    kind: str
    ip: str | None
    group: str | None
    default: Look
    scenes: dict[str, Look]
    controller: Controller | None = None


def devices(data):
    require(isinstance(data, dict) and data.keys() == {"devices"}
            and isinstance(data["devices"], list) and 1 <= len(data["devices"]) <= 16,
            "Specify 1 to 16 devices.")
    result = []
    for item in data["devices"]:
        require(isinstance(item, dict) and item.get("type") in ("hue", "nanoleaf", "govee", "openrgb"),
                "Use type hue, nanoleaf, govee or openrgb.")
        kind = item["type"]
        fields = {"type", "default", "scenes"}
        fields.update({"vendor", "name", "leds"} if kind == "openrgb" else {"ip"})
        if kind == "hue":
            fields.add("group")
        require(item.keys() == fields, f"Expected {kind} fields {', '.join(sorted(fields))}.")
        ip = group = controller = None
        if kind == "openrgb":
            vendor, name, leds = item["vendor"], item["name"], item["leds"]
            require((vendor == "" or label(vendor)) and label(name) and type(leds) is int and 1 <= leds <= 4096,
                    "Copy vendor, name and leds from the OpenRGB listing.")
            require(all(not d.controller or (d.controller.vendor, d.controller.name) != (vendor, name)
                        for d in result), "Use each OpenRGB controller only once.")
            controller = Controller(vendor, name, leds)
        else:
            ip = address(item["ip"])
            group = hue_id(item["group"]) if kind == "hue" else None
            require(all(d.ip != ip or (group and d.group and d.group != group) for d in result),
                    "Use each device or Hue group only once.")
        scenes = item["scenes"]
        require(isinstance(scenes, dict) and len(scenes) <= 50 and all(map(label, scenes)),
                "Map up to 50 noCUE scene IDs in scenes.")
        result.append(Device(kind, ip, group, look(kind, item["default"]),
                             {key: look(kind, value) for key, value in scenes.items()}, controller))
    return result


@dataclass(frozen=True)
class Snapshot:
    active: set[str]
    brightness: int


def snapshot(data):
    problem = "Invalid noCUE state. Check Dashboard and API and the service connection."
    require(isinstance(data, dict) and isinstance(data.get("controls"), dict)
            and isinstance(data.get("scenes"), list) and len(data["scenes"]) <= 50, problem)
    controls = data["controls"]
    power, level = controls.get("lights"), controls.get("brightness")
    require(type(power) is bool and type(level) is int and 0 <= level <= 100, problem)
    scenes = {}
    for row in data["scenes"]:
        require(isinstance(row, dict) and label(row.get("id")) and row["id"] not in scenes
                and type(row.get("active")) is bool, problem)
        scenes[row["id"]] = row["active"]
    return Snapshot({key for key, active in scenes.items() if active}, level if power else 0)


@dataclass(frozen=True)
class Target:
    brightness: int = 0
    look: Look | None = None


def target(device, state):
    # The API exposes active flags, not manual vs automatic precedence.
    match = next((v for k, v in device.scenes.items() if k in state.active), device.default)
    if not state.brightness or match.rgb == (0, 0, 0):
        return Target()
    return Target(state.brightness, match)


@dataclass(frozen=True)
class Access:
    token: str = field(repr=False)
    pin: str | None = None


def access(kind, token, pin=None):
    require(isinstance(token, str) and re.fullmatch(r"[A-Za-z0-9_-]{1,128}", token),
            "Invalid pairing token. Pair again.")
    if kind == "hue":
        require(isinstance(pin, str) and re.fullmatch("[0-9a-f]{64}", pin),
                "Missing or invalid Hue certificate fingerprint. Pair again.")
    return Access(token, pin)


def key_path(kind, ip):
    root = Path(os.environ["LOCALAPPDATA"]) if os.name == "nt" and os.getenv("LOCALAPPDATA") else Path.home()
    return root / "noCUE" / "smart-lights" / f"{kind}-{ip}.json"


def load_access(kind, ip):
    if kind in ("govee", "openrgb"):
        return None
    try:
        data = read_file(key_path(kind, ip), 4096)
        require(isinstance(data, dict))
        return access(kind, data.get("token"), data.get("pin"))
    except Error:
        raise Error(f"Cannot read pairing for {kind} {ip}. Check the saved key or pair again.") from None


def save_access(path, key):
    # Use the user's private profile on Windows, and owner-only permissions on POSIX.
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with open(path, "x", encoding="utf-8", opener=lambda p, flags: os.open(p, flags, 0o600)) as stream:
        json.dump({"token": key.token, "pin": key.pin}, stream)
