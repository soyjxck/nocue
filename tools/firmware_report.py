# SPDX-License-Identifier: GPL-3.0-or-later
"""Research only. Match noCUE's USB inventory to signed LVFS stable metadata.

No hardware access, installer, firmware downloads, or update recommendations.
The catalogue can be old. A match does not identify an individual device.
"""

import argparse
import csv
from datetime import datetime, timezone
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
    items = [i for i in json.loads(raw)["Items"] if i["Id"] == INDEX or INDEX in i.get("AliasIds", [])]
    if len(items) != 1:
        raise ValueError("expected one catalogue entry")
    blobs = items[0]["Blobs"]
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
    work = ROOT / "artifacts" / "firmware"
    work.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=work) as temp:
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
        return {r["pid"]: r["name"] for r in csv.DictReader(source)
                if r["vid"] == "1B1C" and r["connection"].startswith("USB") and re.fullmatch("[0-9A-F]{4}", r["pid"])}


def guid(pid):
    return str(uuid.uuid5(uuid.NAMESPACE_DNS, rf"USB\VID_1B1C&PID_{pid}"))


def matches(data, devices):
    stream = lzma.LZMADecompressor(format=lzma.FORMAT_XZ, memlimit=64 << 20)
    xml = stream.decompress(data, 48 << 20)
    if not stream.eof or stream.unused_data or b"<!DOCTYPE" in xml:
        raise ValueError("invalid or oversized catalogue")
    root = ET.fromstring(xml)
    if root.tag != "components" or root.get("origin") != "lvfs":
        raise ValueError("unexpected catalogue origin")
    products = {guid(pid): pid for pid in devices}
    rows = []
    for device in root.findall("component[@type='firmware']"):
        if not device.findtext("id", "").startswith("com.corsair."):
            continue
        if not any(r.text == "vendor-id" and r.get("version") == "USB:0x1B1C" and r.get("compare") == "eq"
                   for r in device.findall("requires/firmware")):
            continue
        if device.findtext("custom/value[@key='LVFS::UpdateProtocol']") != "com.corsair.bp":
            continue
        if device.findtext("custom/value[@key='LVFS::VersionFormat']") != "triplet":
            continue
        ids = {products[f.text] for f in device.findall("provides/firmware[@type='flashed']") if f.text in products}
        for release in device.findall("releases/release"):
            version = release.get("version", "")
            if not re.fullmatch(r"[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,5}", version):
                raise ValueError("unexpected Corsair version format")
            date = datetime.fromtimestamp(int(release.attrib["timestamp"]), timezone.utc).date()
            rows.extend((pid, date, version) for pid in ids)
    return sorted(rows)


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
