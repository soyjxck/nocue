# SPDX-License-Identifier: GPL-3.0-or-later
"""Check a Corsair device firmware route or recover a handoff using local evidence only."""

import argparse
import hashlib
import json
import lzma
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
import zlib

from tools import firmware_report as report


# Keep these aligned with nocue_core::firmware::supported. Only the service
# can check live descriptors, identity, mode, competing owners and reservations.
HANDOFF = frozenset("""
    1BAC 1B7A 1B79 1B9E 2B03 1B7C 1B7D 1BC5 1BFE 2B05 1BAF 1BC3 2B0D 2B0E
    1BCF 1BFD 1BFF 2B0A 2B01 1BC0 2B14 1BB3 1BC4 1BD4 1BB9
""".split())
# The published utility list names models, not USB IDs. Never use a family
# match to grant the noCUE handoff, pair a receiver or identify a package.
VENDOR_ONLY = frozenset("""
    1BC6 2B04 1B6E 2B02 1BB6 1BD3 1BB5 1BD6 1B98 2B22
    0A8F 0A97 2A0F 1B62 1BA6 1BDC 2B00 2A02 2A08
""".split())
MODELS = ("https://www.corsair.com/us/en/explorer/gamer/accessories/"
          "corsair-firmware-update-utility-everything-you-need-to-know/")
HELP = "https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware"
LCD_HELP = "https://help.corsair.com/hc/en-us/articles/4418659064077"
RECOVERY = {
    "running": "Keep the device connected, the PC awake and the updater open until it finishes.",
    "interrupted": "The result is uncertain. Keep power connected. Do not retry or force an update.",
    "missing": "The original device is missing. Do not plug in a replacement to finish the check.",
    "bootloader": "Normal firmware has not returned. Do not load an image or try another updater.",
    "changed": "The identity or mode changed. Do not resume a different device.",
    "skipped": "No update was attempted.",
    "finished": "The updater reported completion.",
}


def product_id(value):
    match = re.fullmatch(r"USB\\VID_1B1C&PID_([0-9A-F]{4})(?:&REV_[0-9A-F]{4})?(?:&MI_[0-9A-F]{2})?",
                         value.upper())
    if not match:
        raise argparse.ArgumentTypeError(r"expected USB\VID_1B1C&PID_XXXX without a path or serial")
    return match.group(1)


def unique_keys(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate key in fwupd export")
    return result


def fwupd_version(path, pid):
    """Read a saved fwupdmgr get-devices --json result. It cannot prove current state."""
    if pid not in report.COMPONENTS:
        raise ValueError("fwupd export comparison is limited to the three reviewed wired mice")
    limit = 4 << 20
    if not path.is_file():
        raise ValueError("expected a local fwupd JSON file")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if len(data) > limit:
        raise ValueError("oversized fwupd export")
    export = json.loads(data, object_pairs_hook=unique_keys)
    devices = export.get("Devices") if isinstance(export, dict) else None
    if not isinstance(devices, list) or not all(isinstance(d, dict) for d in devices):
        raise ValueError("expected a fwupd device list")
    guid = report.guid(pid)
    matches = []
    for device in devices:
        guids = device.get("Guid", [])
        if not isinstance(guids, list) or not all(isinstance(g, str) for g in guids):
            raise ValueError("invalid fwupd GUID list")
        if guid in guids:
            matches.append(device)
    if len(matches) != 1:
        raise ValueError("expected one matching wired mouse in the fwupd export")
    device = matches[0]
    for key, value in (("VendorId", "USB:0x1B1C"), ("Protocol", "com.corsair.bp")):
        # Older fwupd exports use singular strings. Reject conflicting forms.
        if ((key not in device and key + "s" not in device)
                or device.get(key, value) != value or device.get(key + "s", [value]) != [value]):
            raise ValueError("wrong or missing fwupd vendor or protocol")
    flags = device.get("Flags")
    if (device.get("Plugin") != "corsair" or device.get("VersionFormat") != "triplet"
            or not isinstance(flags, list) or not all(isinstance(f, str) for f in flags)
            or "updatable" not in flags or {"is-bootloader", "needs-bootloader", "emulated"}.intersection(flags)
            or device.get("Problems") or device.get("UpdateError")
            or device.get("UpdateState", "unknown") not in ("unknown", "success")
            or device.get("ParentDeviceId") or device.get("ParentId")
            or set(device["Guid"]) & {report.guid(other) for other in report.COMPONENTS if other != pid}):
        raise ValueError("fwupd did not report an unambiguous wired mouse in normal mode")
    version = device.get("Version")
    report.triplet(version)
    return version


def route(pid):
    if pid in HANDOFF:
        return "nocue-handoff", [
            "Windows can check this model in Devices. Only continue if noCUE offers Check with Corsair.",
            "Use one direct USB connection and have another input device ready. Close iCUE.",
            "Choose Pause and open Corsair. Wait for noCUE to release the device, then confirm it in the browser.",
            "Keep it connected and the PC awake. After the check or update ends, close the tab and use Verify and resume.",
        ]
    if pid in VENDOR_ONLY:
        return "vendor-list", [
            "Read only in noCUE. Corsair lists this model family. Confirm the exact variant with Corsair.",
            "noCUE cannot reserve all required interfaces or paired devices. Do not start an updater alongside noCUE.",
            "Check the vendor list and ask Corsair about an independent update and recovery procedure.", MODELS,
        ]
    if pid in {"0C1C", "0C32", "0C1D", "0C3C", "0C3D", "0C3E", "0C33", "0C39"}:
        return "read-only", [
            "Keep cooling active. The Commander controller and ELITE LCD are separate firmware targets.",
            "Cooling continuity during recovery is unverified. Do not try an update on a live CPU cooler.", LCD_HELP,
        ]
    return "read-only", ["No verified noCUE firmware route for this ID. Ask Corsair about this exact device.", HELP]


def recovery(pid, state, before, after):
    notes = [RECOVERY[state]]
    if state in {"finished", "skipped"} and pid in HANDOFF:
        if after and report.triplet(after) < report.triplet(before):
            notes.append("The reported version is older. Do not resume.")
        elif state == "skipped" and after and after != before:
            notes.append("The version changed unexpectedly. Do not resume.")
        else:
            if after:
                notes.append("The version is unchanged." if before == after else "The reported version increased.")
            notes.append("Only after the updater has ended, close its tab and keep the original device connected.")
            notes.append("If noCUE paused it, use Devices > Resume control > Verify and resume. "
                         "If verification fails, keep it paused and contact Corsair.")
            return "verify-in-nocue", notes
    notes.append("Leave any noCUE pause in place. Do not clear it to retry.")
    if state != "running":
        notes.extend(["Contact Corsair with the product ID, known versions and the last updater step.", HELP])
    return "hold", notes


def check(args):
    pid = args.pid
    name = report.inventory().get(pid)
    if name is None:
        raise ValueError("unknown Corsair USB ID. Keep any pause in place and ask Corsair for help")
    result = {"usb_id": f"1B1C:{pid}", "model": name, "native_write": False}
    if args.installed is not None:
        report.triplet(args.installed)
        result["installed"] = args.installed
    if args.recover:
        if args.readback is not None:
            report.triplet(args.readback)
            result["readback"] = args.readback
        result["outcome"] = args.recover
        result["action"], result["steps"] = recovery(pid, args.recover, args.installed, args.readback)
        return result

    result["action"], result["steps"] = route(pid)
    if args.fwupd:
        result["installed"] = fwupd_version(args.fwupd, pid)
        result["steps"] = ["Version from a saved fwupd export. The Corsair plugin reports unsigned payloads.",
                           "A saved inventory cannot authorize an update. Ask Corsair about recovery for this revision.", HELP]
        result["action"] = "fwupd-report"
    if args.snapshot:
        catalogue = report.verify(report.read_files(args.snapshot))
        result["catalogue_sha256"] = hashlib.sha256(catalogue).hexdigest()
        records = report.releases(catalogue, {pid: name})
        if args.cab:
            cabinet = report.identify_cab(args.cab, records)
            result["cabinet_sha256"] = cabinet.archive[1]
            result["component"] = cabinet.component
            result["action"] = "cabinet-report"
            result["steps"] = ["Only the archive bytes match. No payload signature or board revision was verified.",
                               "Do not use this file to update or recover a device."]
            records = [cabinet]
        result["history"] = []
        for row in records:
            entry = {"version": row.version, "date": row.released.isoformat()}
            if "installed" in result:
                current, listed = report.triplet(result["installed"]), report.triplet(row.version)
                entry["installed_is"] = "older" if current < listed else "newer" if current > listed else "equal"
            result["history"].append(entry)
        result["steps"].append("LVFS history cannot establish current availability, device compatibility or recovery.")
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--pid", type=str.upper, help="four-digit Corsair USB product ID")
    target.add_argument("--hardware-id", type=product_id, dest="pid", help="Windows USB hardware ID without a serial")
    before = parser.add_mutually_exclusive_group()
    before.add_argument("--installed", metavar="VERSION", help="current version or version before the handoff")
    before.add_argument("--fwupd", type=Path, help="saved fwupdmgr get-devices JSON, for reviewed wired mice")
    parser.add_argument("--snapshot", type=Path, help="local signed LVFS catalogue folder")
    parser.add_argument("--cab", type=Path, help="compare one local cabinet against --snapshot")
    parser.add_argument("--recover", choices=RECOVERY, help="what happened during the vendor handoff")
    parser.add_argument("--readback", metavar="VERSION", help="reported version after a completed or skipped check")
    parser.add_argument("--json", action="store_true", help="output a shareable JSON report")
    args = parser.parse_args(argv)
    if args.cab and (not args.snapshot or args.pid not in report.COMPONENTS):
        parser.error("--cab requires --snapshot and a reviewed wired mouse ID (1BAC, 1B7A or 1B79)")
    if args.recover and (args.snapshot or args.fwupd):
        parser.error("recovery uses the handoff outcome, independent of catalogues and fwupd")
    if args.readback is not None and (args.recover not in {"finished", "skipped"} or not args.installed):
        parser.error("--readback requires --installed and --recover finished or skipped")
    try:
        result = check(args)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError, RecursionError,
            ET.ParseError, lzma.LZMAError, zlib.error, subprocess.TimeoutExpired) as error:
        print(f"Firmware check unavailable. {error}", file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps(result, indent=2))
    else:
        print(result["usb_id"], result["model"])
        print("Device firmware only. No native writes. Settings > Updates is for the noCUE app.")
        for key, label in (("installed", "Installed"), ("readback", "Readback"), ("component", "LVFS component"),
                           ("catalogue_sha256", "Verified catalogue SHA-256"), ("cabinet_sha256", "Cabinet SHA-256")):
            if key in result:
                print(label, result[key])
        if result.get("history") == []:
            print("No matching LVFS record. Update status is unknown.")
        for entry in result.get("history", []):
            relation = f"  Installed version is {entry['installed_is']}." if "installed_is" in entry else ""
            print("LVFS", entry["date"], entry["version"] + relation)
        for step in result["steps"]:
            print(step)
    return 3 if result["action"] == "hold" else 0


if __name__ == "__main__":
    sys.exit(main())
