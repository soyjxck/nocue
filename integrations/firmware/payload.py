# SPDX-License-Identifier: GPL-3.0-or-later
"""Check three pinned LVFS archives and their individual firmware images in memory."""

from dataclasses import dataclass
from datetime import date
import hashlib
import re
import struct
import zlib

from tools import firmware_report as report


@dataclass(frozen=True)
class Record:
    release: report.Release
    component_id: str
    release_id: str
    image_name: str
    image_size: int
    image_sha256: str
    tested_from: str | None = None


# Reviewed LVFS stable catalogue, 2026-12-30. Each archive hash covers the
# complete cabinet. The separate content hash covers only the named image.
RECORDS = {
    "1BAC": Record(
        report.Release("1BAC", date(2022, 5, 26), "1.6.26", "com.corsair.bora.firmware",
                       (106366, "18e704500e50fdf0fb247987fc11bf16460cbb8594611a5c4af0af857d5c7a20")),
        "11333", "13700", "corsair-bora-firmware-1.6.26.bin", 82408,
        "7d9d634ad0dca44ca4c7cc815960b7826763a800615b041b469bf8e41de48571"),
    "1B7A": Record(
        report.Release("1B7A", date(2022, 5, 26), "1.15.25", "com.corsair.tongs.firmware",
                       (68276, "fea6923757f83c54fbf082210467a48e6fd195874c46ae46972a68fad4535a68")),
        "11335", "13702", "corsair-tongs-firmware-1.15.25.bin", 44312,
        "cad9fcddaa4a3b877bdb4b5facc4d393966eacf2d8ee1dea3cb256733e3e980f", "1.9.23"),
    "1B79": Record(
        report.Release("1B79", date(2022, 8, 25), "1.15.30", "com.corsair.vise.firmware",
                       (73539, "f883d5dd93df957f467d178555a31820cfc08859487c40a63d42a8c72187687d")),
        "12875", "15306", "corsair-vise-firmware-1.15.30.bin", 49580,
        "6bbb1688b585f168904b82b2a6abec13bb577761ef7ffbe61d50e721c46ac660"),
}


def check_record(root, record):
    """Require the signed content fields and any OEM test on the very same release."""
    target = record.release
    if report.catalogue_releases(root, [target.pid]) != [target]:
        raise ValueError("unexpected LVFS release or hardware requirements")
    guid = report.guid(target.pid)
    devices = [c for c in root.findall("component") if c.get("id") == record.component_id
               or c.findtext("id") == target.component
               or any(f.text == guid for f in c.findall("provides/firmware"))]
    if len(devices) != 1:
        raise ValueError("ambiguous LVFS component")
    device, = devices
    releases = device.findall("releases/release")
    if (device.get("id") != record.component_id or device.findtext("id") != target.component
            or len(releases) != 1 or releases[0].get("id") != record.release_id):
        raise ValueError("unexpected LVFS release")
    release, = releases
    hashes = release.findall("checksum[@type='sha256'][@target='content']")
    sizes = release.findall("artifacts/artifact[@type='binary']/size[@type='installed']")
    if ([(h.get("filename"), h.text) for h in hashes] != [(record.image_name, record.image_sha256)]
            or [s.text for s in sizes] != [str(record.image_size)]):
        raise ValueError("unexpected LVFS content")
    if record.tested_from:
        results = release.findall("artifacts/artifact[@type='binary']/testing/test_result")
        tests = [t for t in results if t.get("date") == "2022-09-21"
                 and [(v.get("id"), v.text) for v in t.findall("vendor_name")] == [("999", "Corsair")]
                 and [(v.get("version"), v.text) for v in t.findall("os")] == [("22.04", "ubuntu")]
                 and [v.text for v in t.findall("custom/value[@key='FromOEM']")] == ["x"]]
        if len(tests) != 1 or [v.text for v in tests[0].findall("previous_version")] != [record.tested_from]:
            raise ValueError("missing or ambiguous Corsair upgrade test")


# Microsoft [MS-CAB] 2.1-2.4 and [MS-MCI] 2. Only a single, self-contained
# folder of stored or MSZIP data. Never use member names as filesystem paths.
HEADER = struct.Struct("<4sIIIIIBBHHHHH")
FOLDER = struct.Struct("<IHH")
MEMBER = struct.Struct("<IIH4xH")
BLOCK = struct.Struct("<IHH")


def _image(data, record):
    magic, r1, size, r2, files, r3, minor, major, folders, count, flags, _, index = HEADER.unpack_from(data)
    if (magic != b"MSCF" or size != len(data) or (major, minor) != (1, 3) or folders != 1
            or any((r1, r2, r3, flags, index)) or files != HEADER.size + FOLDER.size or not 1 <= count <= 32):
        raise ValueError("unsupported cabinet")
    start, blocks, method = FOLDER.unpack_from(data, HEADER.size)
    if method not in (0, 1) or not 1 <= blocks <= 8 or not files < start < size:
        raise ValueError("unsupported cabinet folder")
    pos, total = files, 0
    names = set()
    image = None
    for _ in range(count):
        length, offset, folder, attributes = MEMBER.unpack_from(data, pos)
        pos += MEMBER.size
        end = data.find(b"\0", pos, start)
        name = data[pos:end]
        if (end < 0 or not re.fullmatch(rb"[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,199}", name)
                or name.lower() in names or folder or attributes & 0x40 or offset != total):
            raise ValueError("unexpected cabinet member")
        names.add(name.lower())
        pos = end + 1
        total += length
        if name.lower().endswith(b".bin"):
            if image is not None or name != record.image_name.encode("ascii") or length != record.image_size:
                raise ValueError("unexpected firmware image")
            image = slice(offset, total)
    if pos != start or image is None or total > 8 * 32768:
        raise ValueError("invalid cabinet contents")

    output = bytearray()
    for _ in range(blocks):
        # The signed and pinned SHA-256 covers every block, including its
        # optional legacy checksum. Bound even the output of a single block.
        _, packed, unpacked = BLOCK.unpack_from(data, pos)
        pos += BLOCK.size
        if not 0 < packed <= 32780 or not 0 < unpacked <= 32768 or pos + packed > size:
            raise ValueError("invalid cabinet block length")
        block = data[pos:pos + packed]
        pos += packed
        if method == 1:
            if not block.startswith(b"CK"):
                raise ValueError("invalid MSZIP signature")
            stream = zlib.decompressobj(-15, zdict=bytes(output[-32768:]))
            block = stream.decompress(block[2:], unpacked + 1)
            if not stream.eof or stream.unused_data:
                raise ValueError("invalid MSZIP data")
        if len(block) != unpacked:
            raise ValueError("inconsistent cabinet block length")
        output.extend(block)
    if pos != size or len(output) != total:
        raise ValueError("inconsistent cabinet data length")
    return output[image]


def check_archive(data, record):
    # The small, hard-coded archive allowlist is checked BEFORE parsing any
    # cabinet structures. No code path extracts an untrusted local archive.
    if (len(data), hashlib.sha256(data).hexdigest()) != record.release.archive:
        raise ValueError("unexpected LVFS cabinet")
    try:
        image = _image(data, record)
    except (struct.error, zlib.error) as error:
        raise ValueError("invalid cabinet") from error
    if hashlib.sha256(image).hexdigest() != record.image_sha256:
        raise ValueError("unexpected firmware image digest")
