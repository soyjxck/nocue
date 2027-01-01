# SPDX-License-Identifier: GPL-3.0-or-later
"""Review saved Windows fwupdtool JSON and rehearse one upgrade. No device access or installation."""

import argparse
import json
import lzma
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
import zlib

from integrations.firmware import check, payload, update, windows_usb
from tools import firmware_report as report


# fwupdtool get-devices --json includes Releases, including non-upgrades.
# Only accept the reviewed Corsair flags and never pass the record to a tool.
FLAGS = {"updatable", "supported", "unsigned-payload", "can-emulation-tag",
         "reported", "notified", "require-ac", "only-version-upgrade", "only-explicit-updates"}
USB_ID = re.compile(r"USB\\VID_[0-9A-F]{4}&PID_[0-9A-F]{4}(?=&|$)")
STOP = "The update result is uncertain. Keep power connected. Do not retry. Contact Corsair."


def identifier(value):
    if not isinstance(value, str) or not re.fullmatch("[0-9a-f]{40}", value):
        raise update.Hold("Expected a complete fwupd device ID in the saved inventory.")
    return value


def check_group(devices, target, pid):
    """fwupd resolves the selected ID to a composite group. The default group ID is the device ID."""
    device_id = identifier(target.get("DeviceId"))
    group = identifier(target.get("CompositeId", device_id))
    expected = rf"USB\VID_1B1C&PID_{pid}"
    serial = target.get("Serial")
    seen = set()
    for item in devices:
        current = identifier(item.get("DeviceId"))
        composite = identifier(item.get("CompositeId", current))
        if current in seen:
            raise update.Hold("The inventory lists a device ID more than once.")
        seen.add(current)
        instances = item.get("InstanceIds", [])
        if not isinstance(instances, list) or not all(isinstance(v, str) for v in instances):
            raise update.Hold("The saved USB instance IDs are invalid.")
        usb = {match.group() for v in instances if (match := USB_ID.match(v.upper()))}
        if item is target:
            if (instances and usb != {expected}) or "ParentDeviceId" in item or "ParentId" in item:
                raise update.Hold("The selected mouse has a different USB identity or a parent device.")
            continue
        parents = {identifier(item[key]) for key in ("ParentDeviceId", "ParentId") if key in item}
        if ({device_id, group} & parents
                or {device_id, group} & {current, composite} or expected in usb
                or report.guid(pid) in (g.lower() for g in item.get("Guid", []))
                or (serial and isinstance(item.get("Serial"), str) and item["Serial"].upper() == serial.upper())):
            raise update.Hold("A second device shares the target identity or composite group.")


def inventory(path, pid):
    data = report.read_export(path)
    device = check.fwupd_device(data, pid)
    if "Serial" in device:
        windows_usb.serial_value(device["Serial"])
    check_group(data["Devices"], device, pid)
    guids = [g.lower() for g in device["Guid"]]
    other = {report.guid(p) for p in report.inventory() if p != pid}
    flags = device["Flags"]
    status = device.get("Status", "idle")
    if (len(set(guids)) != len(guids) or other.intersection(guids)
            or len(set(flags)) != len(flags) or set(flags) - FLAGS
            or (status != "idle" and not (type(status) is int and status == 1))
            or device.get("Problems", []) != [] or device.get("UpdateError", "") != ""
            or device.get("Branch", "") != ""):
        raise update.Hold("The mouse has conflicting IDs, unexpected flags or an unresolved update.")
    # Corsair BP encodes the major version in the least significant byte.
    for key in ("Version", "VersionBootloader"):
        if key in device or key + "Raw" in device:
            major, minor, build = report.triplet(device.get(key))
            expected = major | minor << 8 | build << 16
            raw = device.get(key + "Raw", expected)
            if type(raw) is not int or raw != expected:
                raise update.Hold("The text and numeric firmware versions disagree.")
    return device


def identity(device, version):
    if (device["Version"] != version or not {"supported", "unsigned-payload"} <= set(device["Flags"])
            or not device.get("Serial") or not device.get("VersionBootloader")):
        raise update.Hold(f"Expected one supported wired mouse at {version} with a serial and bootloader version.")
    return (device["DeviceId"], device.get("CompositeId", device["DeviceId"]),
            windows_usb.serial_value(device["Serial"]), device["VersionBootloader"])


def upgrade(device):
    target = identity(device, update.BEFORE)
    update.offer(device)
    release, = device["Releases"]
    # fwupd's release Size is the installed image size, separate from the cabinet.
    size = release.get("Size", update.RECORD.image_size)
    if (release.get("ReleaseId", update.RECORD.release_id) != update.RECORD.release_id
            or type(size) is not int or size != update.RECORD.image_size
            or release.get("Protocols", ["com.corsair.bp"]) != ["com.corsair.bp"]
            or "Checksums" in release or len(set(release["Flags"])) != len(release["Flags"])
            or any(not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}|[0-9a-f]{128}", c) for c in release["Checksum"])):
        raise update.Hold("The saved offer differs from the reviewed release.")
    after = report.triplet(update.AFTER)
    if (("VersionLowest" in device and report.triplet(device["VersionLowest"]) > after)
            or ("VersionHighest" in device and report.triplet(device["VersionHighest"]) < after)):
        raise update.Hold("The reviewed upgrade falls outside the recorded firmware limits.")
    return target


def local_package(args, device):
    if args.prepared:
        update.read_package(args.prepared, windows_usb.serial_value(device.get("Serial")))
        return
    if not args.snapshot or not args.snapshot.is_dir() or not args.cab.is_file() or args.cab.suffix.lower() != ".cab":
        raise update.Hold("Supply a local LVFS snapshot and cabinet.")
    record = payload.RECORDS[args.pid]
    update.verify_catalogue(report.read_files(args.snapshot), record)
    with args.cab.open("rb") as source:
        update.verify_cabinet(source.read(record.release.archive[0] + 1), record)


def review(args, result):
    if args.outcome and args.outcome != "completed":
        raise update.Hold(STOP)
    paths = [args.inventory] + ([args.recheck] if args.recheck else []) + (args.after or [])
    if any(path.samefile(previous) for i, path in enumerate(paths) for previous in paths[:i]):
        raise update.Hold("Each observation needs its own saved inventory.")

    before = inventory(args.inventory, args.pid)
    result["observed"] = before["Version"]
    record = payload.RECORDS[args.pid]
    result["historical"] = record.release.version
    current, listed = report.triplet(before["Version"]), report.triplet(record.release.version)
    result["recorded_is"] = "older" if current < listed else "newer" if current > listed else "equal"
    result["stages"].append("inventory")
    if args.nocue:
        update.candidate(report.read_export(args.nocue), before["Version"], args.pid)
        result["stages"].append("nocue")
    if args.prepared or args.snapshot:
        local_package(args, before)
        result["stages"].append("package")
    if not args.recheck:
        if current > listed:
            return "comparison", "The recorded version is newer than this historical release. Do not downgrade."
        if current == listed:
            return "comparison", "The recorded versions agree. This cannot identify the installed image."
        if not record.tested_from:
            return "comparison", "No reviewed starting version. Only an offline comparison is available."
        if before["Version"] != record.tested_from:
            return "comparison", "The recorded version is outside the reviewed upgrade. Do not downgrade."
        return "comparison", "The starting version matches the historical record. No upgrade was rehearsed."

    target = upgrade(before)
    result["stages"].append("offer")
    if upgrade(inventory(args.recheck, args.pid)) != target:
        raise update.Hold("The recorded mouse or bootloader changed before the update.")
    result["stages"].append("recheck")
    if not args.outcome:
        return "rehearsal", "The package and both recorded offers match. This cannot authorize installation."
    result["stages"].append("reported-completion")
    for stage, path in zip(("return", "readback"), args.after, strict=True):
        if identity(inventory(path, args.pid), update.AFTER) != target:
            raise update.Hold(STOP)
        result["stages"].append(stage)
    result["readback"] = update.AFTER
    return "readback-match", "Both return reports match the expected identity and version. Installation is unproven."


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--pid", type=str.upper, choices=sorted(payload.RECORDS), action=check.Once, required=True)
    parser.add_argument("--inventory", type=Path, action=check.Once, required=True, help="saved get-devices JSON")
    parser.add_argument("--nocue", type=Path, action=check.Once, help="compare a saved noCUE firmware report")
    package = parser.add_mutually_exclusive_group()
    package.add_argument("--snapshot", type=Path, action=check.Once, help="local signed LVFS snapshot folder")
    package.add_argument("--prepared", type=Path, action=check.Once, help="local SABRE PRO CS .nocupd package")
    parser.add_argument("--cab", type=Path, action=check.Once, help="local cabinet for --snapshot")
    parser.add_argument("--recheck", type=Path, action=check.Once, help="second pre-update inventory for a dry run")
    parser.add_argument("--outcome", choices=("completed", "interrupted", "failed", "unknown"), action=check.Once)
    parser.add_argument("--after", type=Path, nargs=2, action=check.Once, help="two saved return inventories")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    if bool(args.snapshot) != bool(args.cab):
        parser.error("--snapshot and --cab must be supplied together")
    if (args.prepared or args.recheck) and args.pid != update.PID:
        parser.error("only SABRE PRO CS 1B7A has a reviewed upgrade")
    if args.recheck and not (args.snapshot or args.prepared):
        parser.error("--recheck requires --prepared or --snapshot with --cab")
    if args.outcome == "completed" and not (args.recheck and args.after):
        parser.error("a completed rehearsal requires --recheck and --after with two files")
    if args.after and args.outcome != "completed":
        parser.error("--after requires --outcome completed")

    result = {"usb_id": "1B1C:" + args.pid, "native_write": False, "dry_run": True, "stages": []}
    try:
        action, message = review(args, result)
    except update.Hold as error:
        action, message = "hold", str(error)
    except (OSError, ValueError, TypeError, KeyError, OverflowError, RecursionError, subprocess.SubprocessError,
            lzma.LZMAError, ET.ParseError, zlib.error):
        action, message = "hold", "Could not verify the saved inventory, report or local package."
    if action == "hold" and args.outcome:
        message = STOP
    if args.json:
        print(json.dumps(dict(result, action=action, message=message), indent=2))
    else:
        print("Saved reports only. No hardware access or firmware writes.")
        print(result["usb_id"], action)
        if result["stages"]:
            print("Checked", ", ".join(result["stages"]))
        if "observed" in result:
            print("Recorded version", result["observed"], "Historical LVFS version", result["historical"])
        if "readback" in result:
            print("Recorded return version", result["readback"])
        print(message)
    return 3 if action == "hold" else 0


if __name__ == "__main__":
    raise SystemExit(main())
