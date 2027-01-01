# SPDX-License-Identifier: GPL-3.0-or-later
"""Research only. Match noCUE's USB inventory to signed LVFS stable metadata.

No hardware access, installer, firmware downloads, or update recommendations.
The catalogue can be old. A match does not identify an individual device.
For offline package comparison and recovery, see integrations/firmware/README.md.
"""

import argparse
import csv
from dataclasses import dataclass
from datetime import date, datetime, timezone
import hashlib
import json
import lzma
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from urllib.request import HTTPRedirectHandler, build_opener
import uuid
import xml.etree.ElementTree as ET
import zlib


ROOT = Path(__file__).resolve().parents[1]
INDEX = "firmware.xml.xz"
CA = "LVFS-CA.pem"
# Exact official PEM, https://github.com/fwupd/fwupd/blob/main/data/pki/LVFS-CA.pem
CA_SHA256 = "6b46718d04424994c07a2b158680b47c354c019d62cfaeec6745c8753c3b1321"
CDN = "https://cdn.fwupd.org/downloads/"
FILES = {
    CA: ("https://raw.githubusercontent.com/fwupd/fwupd/main/data/pki/" + CA, 8192),
    INDEX: (CDN + INDEX, 8 << 20),
    INDEX + ".jcat": (CDN + INDEX + ".jcat", 256 << 10),
}


class NoRedirects(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def strict_json(data):
    """Neither the first nor the last occurrence of a duplicate field is authoritative."""
    def unique_keys(pairs):
        result = dict(pairs)
        if len(result) != len(pairs):
            raise ValueError("duplicate JSON key")
        return result

    def invalid_number(_):
        raise ValueError("invalid JSON number")

    return json.loads(data, object_pairs_hook=unique_keys, parse_constant=invalid_number)


def read_export(path):
    limit = 4 << 20
    if not path.is_file():
        raise ValueError("expected a local JSON export")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if not 0 < len(data) <= limit:
        raise ValueError("empty or oversized JSON export")
    return strict_json(data)


def read_files(snapshot):
    files = {}
    for name, (url, limit) in FILES.items():
        source = (snapshot / name).open("rb") if snapshot else build_opener(NoRedirects).open(url, timeout=20)
        with source:
            data = source.read(limit + 1)
        if not 0 < len(data) <= limit:
            raise ValueError(f"unexpected size for {name}")
        files[name] = data
    return files


def signatures(data, digest):
    # LVFS may append this cache marker after the complete gzip member.
    gzip = zlib.decompressobj(31)
    raw = gzip.decompress(data, 1 << 20)
    if not gzip.eof or gzip.unused_data not in (b"", b"IHATECDN"):
        raise ValueError("invalid or oversized Jcat")
    items = strict_json(raw)["Items"]
    if not isinstance(items, list) or any(
            not isinstance(i, dict) or not isinstance(i.get("Id"), str)
            or not isinstance(i.get("AliasIds", []), list)
            or not all(isinstance(alias, str) for alias in i.get("AliasIds", [])) for i in items):
        raise ValueError("invalid Jcat entries")
    items = [i for i in items if i["Id"] == INDEX or INDEX in i.get("AliasIds", [])]
    if len(items) != 1:
        raise ValueError("expected one catalogue entry")
    blobs = items[0]["Blobs"]
    if not isinstance(blobs, list) or any(
            not isinstance(b, dict) or type(b.get("Kind")) is not int or not isinstance(b.get("Data"), str)
            for b in blobs):
        raise ValueError("invalid Jcat blobs")
    if [b["Data"] for b in blobs if b["Kind"] == 1] != [digest]:
        raise ValueError("catalogue digest mismatch")
    return [b["Data"].encode("ascii") for b in blobs if b["Kind"] == 3]


def openssl():
    if os.name == "nt":
        git = Path(os.environ["ProgramFiles"]) / "Git/usr/bin/openssl.exe"
        if git.is_file():
            return str(git)
    program = shutil.which("openssl")
    if not program or Path(program).resolve().parent == Path.cwd():
        raise ValueError("OpenSSL with CMS and codesign support is required")
    return program


def verify(files):
    if hashlib.sha256(files[CA]).hexdigest() != CA_SHA256:
        raise ValueError("unrecognised LVFS trust root")
    data = files[INDEX]
    candidates = signatures(files[INDEX + ".jcat"], hashlib.sha256(data).hexdigest())
    # A packaged copy can be under read-only Program Files.
    with tempfile.TemporaryDirectory(prefix="nocue-lvfs-") as temp:
        (Path(temp) / CA).write_bytes(files[CA])
        (Path(temp) / INDEX).write_bytes(data)
        for signature in candidates:
            result = subprocess.run(
                [openssl(), "cms", "-verify", "-binary", "-inform", "PEM", "-purpose", "codesign",
                 "-CAfile", CA, "-no-CApath", "-no-CAstore", "-content", INDEX],
                cwd=temp, input=signature, capture_output=True, timeout=20, check=False,
            )
            if result.returncode == 0 and result.stdout == data:
                return data
    raise ValueError("no valid LVFS code-signing signature (check OpenSSL and the catalogue files)")


def inventory():
    with (ROOT / "crates/known/devices.csv").open(encoding="utf-8-sig", newline="") as source:
        devices = {}
        for row in csv.DictReader(source):
            pid = row["pid"]
            if row["vid"] == "1B1C" and row["connection"].startswith("USB") and re.fullmatch("[0-9A-F]{4}", pid):
                if pid in devices or not row["name"]:
                    raise ValueError("ambiguous USB inventory")
                devices[pid] = row["name"]
        return devices


def guid(pid):
    return str(uuid.uuid5(uuid.NAMESPACE_DNS, rf"USB\VID_1B1C&PID_{pid}"))


def triplet(value):
    # Match nocue_core::firmware::version, including the two-byte build number.
    if not isinstance(value, str) or not re.fullmatch(r"[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,5}", value):
        raise ValueError("expected firmware version major.minor.build")
    numbers = tuple(map(int, value.split(".")))
    if (not any(numbers) or ".".join(map(str, numbers)) != value
            or any(n > limit for n, limit in zip(numbers, (255, 255, 65535)))):
        raise ValueError("invalid firmware version")
    return numbers


@dataclass(frozen=True)
class Release:
    pid: str
    released: date
    version: str
    component: str
    archive: tuple[int, str] | None


# Reviewed wired components only. A new catalogue entry cannot extend package support.
COMPONENTS = {
    "1BAC": "com.corsair.bora.firmware",
    "1B7A": "com.corsair.tongs.firmware",
    "1B79": "com.corsair.vise.firmware",
}


def archive_identity(device, release, pid):
    # LVFS also includes hashes for unpacked content. Only use the whole binary
    # archive's SHA-256 and download size, never its name, URL or inner image.
    if ([e.text for e in device.findall("id")] != [COMPONENTS.get(pid)]
            or len(device.findall("provides/firmware")) != 1
            or len(device.findall("requires/*")) != 1):
        return None
    binaries = release.findall("artifacts/artifact[@type='binary']")
    if len(binaries) != 1:
        return None
    digests = binaries[0].findall("checksum[@type='sha256']")
    sizes = binaries[0].findall("size[@type='download']")
    if len(digests) != 1 or len(sizes) != 1 or digests[0].get("target", "container") != "container":
        return None
    size, digest = sizes[0].text or "", digests[0].text or ""
    if not re.fullmatch("[1-9][0-9]{0,7}", size) or not re.fullmatch("[a-f0-9]{64}", digest):
        return None
    return int(size), digest


def identify_cab(path, releases):
    """Compare a local file to verified catalogue records without unpacking or executing it."""
    limit = 16 << 20
    if not path.is_file() or path.suffix.lower() != ".cab":
        raise ValueError("expected a local .cab file")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if not 0 < len(data) <= limit:
        raise ValueError("empty or oversized cabinet")
    identity = (len(data), hashlib.sha256(data).hexdigest())
    found = [r for r in releases if r.archive == identity]
    if len(found) != 1:
        raise ValueError("no unique cabinet match for this product in the verified catalogue")
    match, = found
    if sum((r.pid, r.version) == (match.pid, match.version) for r in releases) != 1:
        raise ValueError("ambiguous version in the verified catalogue")
    return match


def catalogue_root(data):
    stream = lzma.LZMADecompressor(format=lzma.FORMAT_XZ, memlimit=64 << 20)
    xml = stream.decompress(data, 48 << 20)
    if not stream.eof or stream.unused_data or b"<!DOCTYPE" in xml:
        raise ValueError("invalid or oversized catalogue")
    root = ET.fromstring(xml)
    if root.tag != "components" or root.get("origin") != "lvfs":
        raise ValueError("unexpected catalogue origin")
    return root


def catalogue_releases(root, devices):
    products = {guid(pid): pid for pid in devices}
    rows = []
    for device in root.findall("component[@type='firmware']"):
        if not device.findtext("id", "").startswith("com.corsair."):
            continue
        if not any(r.text == "vendor-id" and r.get("version") == "USB:0x1B1C" and r.get("compare") == "eq"
                   for r in device.findall("requires/firmware")):
            continue
        if [e.text for e in device.findall("custom/value[@key='LVFS::UpdateProtocol']")] != ["com.corsair.bp"]:
            continue
        if [e.text for e in device.findall("custom/value[@key='LVFS::VersionFormat']")] != ["triplet"]:
            continue
        ids = {products[f.text] for f in device.findall("provides/firmware[@type='flashed']") if f.text in products}
        if not ids:
            continue
        for release in device.findall("releases/release"):
            version = release.get("version", "")
            triplet(version)
            released = datetime.fromtimestamp(int(release.attrib["timestamp"]), timezone.utc).date()
            for pid in ids:
                rows.append(Release(pid, released, version, device.findtext("id"), archive_identity(device, release, pid)))
    return sorted(rows, key=lambda row: (row.pid, row.released, triplet(row.version)))


def releases(data, devices):
    return catalogue_releases(catalogue_root(data), devices)


def matches(data, devices):
    return [(r.pid, r.released, r.version) for r in releases(data, devices)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--online", action="store_true", help="fetch only the public catalogue, signatures and CA")
    mode.add_argument("--snapshot", type=Path, help="read the same three files from a local folder")
    parser.add_argument("--pid", type=str.upper, help="limit the report to a known Corsair USB product ID")
    args = parser.parse_args()
    devices = inventory()
    if args.pid is not None:
        if args.pid not in devices:
            parser.error("expected a four-digit Corsair product ID from the USB inventory")
        devices = {args.pid: devices[args.pid]}
    data = verify(read_files(args.snapshot))
    rows = matches(data, devices)
    print("Verified LVFS catalogue SHA-256", hashlib.sha256(data).hexdigest())
    print("Historical records only. Hardware compatibility and current vendor versions are unknown.")
    for pid, date, version in rows:
        print(f"1B1C:{pid}  {devices[pid]:<24}  {date}  {version}")
    if not rows:
        print("No matching catalogue record. This does not establish that a device is up to date.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError, RecursionError,
            ET.ParseError, lzma.LZMAError, zlib.error, subprocess.TimeoutExpired) as error:
        print(f"Firmware report unavailable. {error}", file=sys.stderr)
        sys.exit(1)
