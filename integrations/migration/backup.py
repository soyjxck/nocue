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


def require(ok, message):
    if not ok:
        raise ValueError(message)


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def _object(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), "The backup has duplicate JSON fields.")
    return value


def _decode(data):
    try:
        obj = json.loads(bytes(data).decode(), object_pairs_hook=_object)
        require(isinstance(obj, dict), "Expected an object.")
        encode(obj)  # Refuse non-finite numbers and unpaired surrogates.
        return obj
    except (ValueError, RecursionError) as exc:
        raise ValueError("Invalid backup JSON. Make a fresh backup.") from exc


def _picture(data):
    require(len(data) >= 4, "Incomplete picture.")
    size, = struct.unpack_from("<I", data)
    require(size <= 4096 and 0 < len(data) - 4 - size <= 32 * MIB, "Invalid picture size.")
    about = _decode(data[4:4 + size])
    require(isinstance(about.get("name"), str) and isinstance(about.get("id"), str)
            and re.fullmatch("[a-f0-9]{32}", about["id"]), "Invalid picture metadata.")


def _sections(raw):
    require(len(raw) <= MAX_BACKUP and raw.startswith(MAGIC), "Choose a noCUE backup up to 128 MiB.")
    data = memoryview(raw)
    start = len(MAGIC)
    seen = set()
    pictures = 0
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
            pictures += 1
            require(pictures <= 256, "Too many pictures.")
            _picture(payload)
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

    @classmethod
    def read(cls, raw):
        sections = list(_sections(raw))
        meta = {tag: _decode(data) for tag, data in sections if tag in (b"HEAD", b"KEYS", b"SETT")}
        head, settings, keys = meta[b"HEAD"], meta[b"SETT"], meta.get(b"KEYS")
        for doc in (head, settings):
            require(type(doc.get("version")) is int and doc["version"] == 1, "Choose a v1 noCUE backup.")
        require(all(isinstance(head.get(field, ""), str) for field in ("made", "program")),
                "Invalid backup header.")
        for field in ("lighting", "devices", "scene", "cooling", "screens", "screen", "general"):
            require(isinstance(settings.get(field), dict), "Use a complete backup saved by noCUE.")
        lighting = settings["lighting"]
        require(isinstance(lighting.get("enabled"), bool) and type(lighting.get("brightness")) is int
                and 0 <= lighting["brightness"] <= 100 and isinstance(lighting.get("effect"), dict)
                and isinstance(lighting.get("zoneOverrides"), dict), "Invalid lighting settings.")
        scenes = settings.get("scenes", [])
        require(isinstance(scenes, list) and all(isinstance(s, dict) and isinstance(s.get("id"), str)
                and isinstance(s.get("name"), str) for s in scenes), "Invalid scenes.")
        if keys is not None:
            _jobs(keys)
        return cls(settings, keys, sections)

    def parts(self, scene, assignments):
        """Prepare every change and check size limits before opening the destination."""
        scenes = self.settings.get("scenes", [])
        require(len(scenes) < 50, "The backup already has 50 scenes.")
        require(all(s["name"].casefold() != scene["name"].casefold() for s in scenes),
                "That scene name is taken. Choose a different --name.")
        sid = scene["id"]
        require(all(s["id"].strip().lower() != sid for s in scenes)
                and self.settings["scene"].get("id") != sid
                and (self.keys is None or sid not in self.keys["scenes"]),
                "This scene ID is already in use. Choose a different --name.")
        head = {"version": 1, "program": "noCUE iCUE migration", "made": datetime.now().strftime("%Y-%m-%d %H:%M")}
        updates = {b"HEAD": encode(head), b"SETT": encode({**self.settings, "scenes": [*scenes, scene]})}
        require(len(updates[b"SETT"]) + len(b'{"restore":}') <= MIB, "The settings exceed the restore limit.")
        if assignments:
            require(self.keys is not None, "The backup lacks key assignments. Save a fresh backup with keys.")
            keys = {**self.keys, "scenes": {**self.keys["scenes"], sid: assignments}}
            _jobs(keys)
            updates[b"KEYS"] = encode(keys)
        chunks = [MAGIC]
        for tag, data in self.sections:
            payload = updates.get(tag, data)
            require(len(payload) <= LIMITS[tag], "The new settings exceed noCUE's 1 MiB limit.")
            chunks.extend(_frame(tag, payload))
        require(sum(map(len, chunks)) <= MAX_BACKUP, "The new backup would exceed 128 MiB.")
        return chunks
