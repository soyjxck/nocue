# SPDX-License-Identifier: GPL-3.0-or-later
"""noCUE v1 framing. Keep pictures as views into a single bounded snapshot."""

import json
import re
import struct
import unicodedata
import zlib
from dataclasses import dataclass
from datetime import datetime

# crates/user/src/backup{.rs,/file.rs}, crates/core/src/ipc.rs
MAGIC = b"noCUE backup\n"
MIB = 1024 * 1024
MAX_BACKUP = 128 * MIB
LIMITS = {b"HEAD": 4096, b"SETT": MIB, b"KEYS": MIB, b"PICT": 4 + 4096 + 32 * MIB, b"DONE": 0}
# EffectKind and EffectSettings in crates/core/src/config.rs. No imported executable
# code, media, or device commands. Every new effect is normalised before review.
EFFECTS = frozenset("""
    off static gradient breathing heartbeat strobe colorCycle randomColors relay
    rainbowWave pastelRainbow colorWave spiral marquee spinner arc visor pingPong
    figureEight wipe gate stack rain ripple watercolor nebula flicker storm temperature
""".split())
DEFAULT_EFFECT = {"kind": "static", "colors": ["#FFFFFF"], "speed": 50, "reverse": False,
                  "sensorId": "cooler.coolant", "low": 30.0, "high": 50.0}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def clean(text, limit):
    return (isinstance(text, str) and 0 < len(text) <= limit and text.strip() == text
            and all(unicodedata.category(c) not in {"Cc", "Cf", "Cs", "Zl", "Zp"} for c in text))


def valid_name(text):
    # Match rules.rs text() for display names. Joiners are valid in names, unlike IDs.
    return (isinstance(text, str) and 0 < len(text) <= 60 and text.strip() == text
            and all(unicodedata.category(c) not in {"Cc", "Cs", "Zl", "Zp"} for c in text))


def device_id(text):
    return clean(text, 200) and "/" not in text and text != "*"


def effect(value):
    require(isinstance(value, dict) and "kind" in value and value.keys() <= DEFAULT_EFFECT.keys(),
            "Unknown or missing effect fields.")
    result = {**DEFAULT_EFFECT, **value}
    colors = result["colors"]
    require(isinstance(result["kind"], str) and result["kind"] in EFFECTS
            and isinstance(colors, list) and 1 <= len(colors) <= 8
            and all(isinstance(c, str) and re.fullmatch("#[a-fA-F0-9]{6}", c) for c in colors)
            and type(result["speed"]) is int and 0 <= result["speed"] <= 100
            and isinstance(result["reverse"], bool) and clean(result["sensorId"], 401)
            and all(type(result[k]) in (int, float) for k in ("low", "high"))
            and 0 <= result["low"] <= 10000 and result["low"] + 1 <= result["high"] <= 10001,
            "Invalid effect, palette, speed or sensor range.")
    return result


def lighting(value):
    require(isinstance(value, dict) and set(value) == {"enabled", "brightness", "effect", "zoneOverrides"}
            and isinstance(value["enabled"], bool) and type(value["brightness"]) is int
            and 0 <= value["brightness"] <= 100 and isinstance(value["zoneOverrides"], dict)
            and len(value["zoneOverrides"]) <= 500, "Invalid scene lighting.")
    zones = {}
    for target, setting in value["zoneOverrides"].items():
        require(all(device_id(p) for p in target.split("/")) and target.count("/") <= 1,
                "Invalid lighting target.")
        zones[target] = effect(setting)
    return {**value, "effect": effect(value["effect"]), "zoneOverrides": zones}


def option(key, value):
    """Only reversible mouse options with known scene types. Never arbitrary OptionValue data."""
    require(isinstance(value, dict) and len(value) == 1, "Invalid mouse setting.")
    kind, number = next(iter(value.items()))
    if key in ("snap", "dpi.light", "dpi.separate"):
        require(kind == "switch" and isinstance(number, bool), "Expected a mouse switch.")
    elif key == "dpi.step":
        require(kind == "choice" and isinstance(number, str) and number in ("1", "2", "3", "4", "5"),
                "Invalid active DPI step.")
    else:
        require(key in ("stage", "dpi.count") or re.fullmatch(r"dpi(?:[0-5]|\.(?:sniper|(?:y\.)?[1-5]))", key),
                "Only supported, reversible mouse options can be moved.")
        require(kind == "number" and type(number) is int, "Expected a numeric mouse setting.")
        if key in ("stage", "dpi.count"):
            require(1 <= number <= 5, "Invalid DPI stage or count.")
        else:
            require(100 <= number <= 33000, "Unsupported DPI value.")
    return value


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def _object(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), "Duplicate JSON fields.")
    return value


def _integer(value):
    # Bound work even on Python builds without a decimal digit limit.
    require(len(value) <= 20, "Oversized integer.")
    return int(value)


def decode(data, label="backup"):
    try:
        obj = json.loads(bytes(data).decode("utf-8-sig"), object_pairs_hook=_object, parse_int=_integer)
        require(isinstance(obj, dict), "Expected an object.")
        # Also bound nesting before copying or pretty-printing any untrusted values.
        pending = [(obj, 0)]
        while pending:
            node, depth = pending.pop()
            require(depth <= 64, "JSON is too deeply nested.")
            if isinstance(node, (dict, list)):
                children = node.values() if isinstance(node, dict) else node
                pending.extend((child, depth + 1) for child in children if isinstance(child, (dict, list)))
        encode(obj)  # Refuse non-finite numbers and unpaired surrogates.
        return obj
    except (ValueError, RecursionError) as exc:
        raise ValueError(f"Invalid {label} JSON. Check the file.") from exc


def _picture(data):
    require(len(data) >= 4, "Incomplete picture.")
    size, = struct.unpack_from("<I", data)
    require(size <= 4096 and 0 < len(data) - 4 - size <= 32 * MIB, "Invalid picture size.")
    about = decode(data[4:4 + size])
    require(isinstance(about.get("name"), str) and isinstance(about.get("id"), str)
            and re.fullmatch("[a-f0-9]{32}", about["id"]), "Invalid picture metadata.")
    return about["id"]


def _sections(raw):
    require(len(raw) <= MAX_BACKUP and raw.startswith(MAGIC), "Choose a noCUE backup up to 128 MiB.")
    data = memoryview(raw)
    start = len(MAGIC)
    seen = set()
    pictures = set()
    while True:
        require(start + 16 <= len(data), "Incomplete backup.")
        tag, size = struct.unpack_from("<4sQ", data, start)
        require(size <= LIMITS.get(tag, -1), "Unknown or oversized backup section.")
        require((tag == b"HEAD") == (not seen) and (tag == b"PICT" or tag not in seen),
                "Missing header or duplicate backup section.")
        seen.add(tag)
        end = start + 12 + size
        require(end + 4 <= len(data), "Incomplete backup section.")
        crc, = struct.unpack_from("<I", data, end)
        require(crc == zlib.crc32(data[start:end]), "Backup checksum failed. Make a fresh backup.")
        payload = data[start + 12:end]
        if tag == b"PICT":
            picture = _picture(payload)
            require(picture not in pictures and len(pictures) < 256, "Duplicate or excessive pictures.")
            pictures.add(picture)
        yield tag, payload
        start = end + 4
        if tag == b"DONE":
            require(b"SETT" in seen and start == len(data), "Missing settings or trailing data.")
            return


def _frame(tag, payload):
    header = struct.pack("<4sQ", tag, len(payload))
    crc = zlib.crc32(payload, zlib.crc32(header))
    return header, payload, struct.pack("<I", crc)


def _job_id(value):
    # This also bounds the size of repeated IDs in the target list shown for review.
    require(value.strip() and len(value.encode()) <= 256
            and not any(unicodedata.category(c) == "Cc" for c in value), "Invalid assignment ID.")


def _jobs(keys):
    require(isinstance(keys.get("usual"), dict) and isinstance(keys.get("scenes"), dict),
            "Invalid key assignments in the base backup.")
    total = 0
    # Account for the indentation added by crates/hands/src/storage.rs on restore.
    pretty_bytes = 40
    for scene in keys["scenes"]:
        _job_id(scene)
    for layer in (keys["usual"], *keys["scenes"].values()):
        require(isinstance(layer, dict), "Invalid key assignment layer.")
        pretty_bytes += 16
        for device, buttons in layer.items():
            _job_id(device)
            require(isinstance(buttons, dict), "Invalid device assignments.")
            for button in buttons:
                _job_id(button)
            total += len(buttons)
            pretty_bytes += 24 + 10 * len(buttons)
    require(total <= 512, "The combined backup would exceed 512 key assignments.")
    require(len(encode(keys)) + pretty_bytes <= MIB, "The key assignments may exceed 1 MiB on restore.")


@dataclass
class Backup:
    settings: dict
    keys: dict | None
    sections: list
    matched_cooling: list[str]

    @classmethod
    def read(cls, raw):
        sections = list(_sections(raw))
        meta = {tag: decode(data) for tag, data in sections if tag in (b"HEAD", b"KEYS", b"SETT")}
        head, settings, keys = meta[b"HEAD"], meta[b"SETT"], meta.get(b"KEYS")
        for doc in (head, settings):
            require(type(doc.get("version")) is int and doc["version"] == 1, "Choose a v1 noCUE backup.")
        require(all(isinstance(head.get(field, ""), str) for field in ("made", "program")),
                "Invalid backup header.")
        for field in ("lighting", "devices", "scene", "cooling", "screens", "screen", "general"):
            require(isinstance(settings.get(field), dict), "Use a complete backup saved by noCUE.")
        # Keep the original JSON, including omitted defaults, after validation.
        lighting(settings["lighting"])
        chosen = settings["scene"]
        require((chosen.get("id") is None or clean(chosen.get("id"), 64))
                and type(chosen.get("at", 0)) is int and 0 <= chosen.get("at", 0) < 2**64,
                "Invalid active scene.")
        scenes = settings.get("scenes", [])
        require(isinstance(scenes, list) and len(scenes) <= 50
                and all(isinstance(s, dict) and isinstance(s.get("id"), str) and 1 <= len(s["id"]) <= 64
                        and isinstance(s.get("name"), str) and 1 <= len(s["name"]) <= 60 for s in scenes)
                and len({s["id"].strip().lower() for s in scenes}) == len(scenes), "Invalid or duplicate scenes.")
        matched = head.get("matchedCooling", [])
        scene_ids = {s["id"] for s in scenes}
        require(isinstance(matched, list) and len(matched) <= len(scene_ids)
                and all(isinstance(sid, str) and sid in scene_ids for sid in matched)
                and len(set(matched)) == len(matched), "Invalid or duplicate matched cooling scene IDs.")
        require(all(isinstance(d, dict) and isinstance(d.get("options", {}), dict)
                    and (d.get("control") is None or isinstance(d["control"], bool))
                    for d in settings["devices"].values()), "Invalid device settings.")
        if keys is not None:
            _jobs(keys)
        return cls(settings, keys, sections, matched)

    def has_scene(self, sid):
        return any(s["id"].strip().lower() == sid for s in self.settings.get("scenes", []))

    def add(self, scene, assignments):
        """Stage changes in the in-memory snapshot. The original file stays read-only."""
        scenes = self.settings.setdefault("scenes", [])
        require(len(scenes) < 50, "The backup already has 50 scenes.")
        require(all(s["name"].casefold() != scene["name"].casefold() for s in scenes),
                "That scene name is taken. Choose a different --name.")
        sid = scene["id"]
        require(not self.has_scene(sid) and (self.settings["scene"].get("id") or "").lower() != sid
                and (self.keys is None or sid not in self.keys["scenes"]),
                "This scene ID is already in use. Choose a different --name.")
        scenes.append(scene)
        require(len(encode(self.settings)) + len(b'{"restoreIfUnchanged":}') <= MIB,
                "The settings exceed the restore limit.")
        if assignments:
            require(self.keys is not None, "The backup lacks key assignments. Save a fresh backup with keys.")
            self.keys["scenes"][sid] = assignments
            _jobs(self.keys)

    def parts(self, keys_changed, matched_scenes):
        """Check the complete output before opening a destination."""
        head = {"version": 1, "program": "noCUE iCUE migration", "made": datetime.now().strftime("%Y-%m-%d %H:%M")}
        # A previous migration can be the base. Restore must recheck its links too.
        if self.matched_cooling or matched_scenes:
            head["matchedCooling"] = self.matched_cooling + matched_scenes
        updates = {b"HEAD": encode(head), b"SETT": encode(self.settings)}
        require(len(updates[b"HEAD"]) <= LIMITS[b"HEAD"], "The backup header would exceed 4 KiB.")
        if keys_changed:
            updates[b"KEYS"] = encode(self.keys)
        chunks = [MAGIC]
        for tag, data in self.sections:
            payload = updates.get(tag, data)
            require(len(payload) <= LIMITS[tag], "The new settings exceed noCUE's 1 MiB limit.")
            chunks.extend(_frame(tag, payload))
        require(sum(map(len, chunks)) <= MAX_BACKUP, "The new backup would exceed 128 MiB.")
        return chunks
