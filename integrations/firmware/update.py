# SPDX-License-Identifier: GPL-3.0-or-later
"""Audit three LVFS mouse releases. Prepare SABRE PRO CS on Windows and install with Linux fwupd."""

import argparse
from dataclasses import dataclass
import hashlib
import http.client
import lzma
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
import zlib

from integrations.firmware import check, payload, windows_usb
from tools import firmware_report as report


# Stable LVFS component 11335, release 13702. Corsair's FromOEM test on
# 2022-09-21 records this exact previous version. Never infer another route.
PID = "1B7A"
RECORD = payload.RECORDS[PID]
RELEASE = RECORD.release
BEFORE = RECORD.tested_from
AFTER = RELEASE.version
SIZE, DIGEST = RELEASE.archive
FILENAME = f"{DIGEST}-corsair-tongs-{AFTER}.cab"
PACKAGE = b"noCUE\x00v1\x001B1C:1B7A\x001.9.23\x001.15.25\x00"
METADATA_FILES = (report.CA, report.INDEX, report.INDEX + ".jcat")
MANAGER = "/usr/bin/fwupdmgr"
MANAGER_ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"}
USB = Path("/sys/bus/usb/devices")
SUPPLIES = Path("/sys/class/power_supply")
ROUTE = f"Corsair SABRE PRO CS (USB 1B1C:{PID}) from {BEFORE} to {AFTER}"
RECOVERY = ("The update result is uncertain. Keep the mouse connected and the PC awake. "
            "Let fwupd finish. Do not retry or force recovery. Contact Corsair at " + check.SUPPORT)


class Hold(Exception):
    """A short message safe to print without disclosing device identifiers."""


def verify_catalogue(files, record):
    root = report.catalogue_root(report.verify(files))
    try:
        payload.check_record(root, record)
    except ValueError:
        raise Hold("The signed LVFS catalogue no longer matches the reviewed release or test history.") from None


def catalogue(snapshot=None, record=None):
    files = report.read_files(snapshot)
    verify_catalogue(files, record or RECORD)
    return files


def candidate(data, expected=BEFORE, pid=PID):
    inventory = report.inventory()
    state, versions = check.nocue_data(data, inventory)
    if state["blocked"] or state["paused"] or state["needsAttention"]:
        raise Hold("Resolve the current firmware check in noCUE first.")
    if expected is not None and versions.get(pid) != expected:
        raise Hold(f"The report must show one {inventory[pid]} at {expected}.")
    if pid not in versions:
        raise Hold("The original mouse is missing. Check Devices and leave any pending pause in place.")
    return state, versions


def saved(path, snapshot):
    candidate(report.read_export(path))
    catalogue(snapshot)
    print(f"Saved version and signed catalogue match the reviewed upgrade for {ROUTE}.")
    print("A saved report cannot confirm the connected device or allow installation. Use --check for live readings.")


def windows_status(expected=BEFORE, pid=PID):
    # Only the installed sibling CLI. Never look in PATH or take an executable
    # from an argument. No USB access, pause or handoff request here.
    cli = report.ROOT / "nocuectl.exe"
    if not cli.is_file() or cli.resolve() != cli:
        raise Hold("Run this check from the installed noCUE folder, or use --nocue with a saved report.")
    result = subprocess.run([str(cli), "--json", "firmware"], cwd=report.ROOT, stdin=subprocess.DEVNULL,
                            capture_output=True, check=True, timeout=15)
    if not 0 < len(result.stdout) <= 4 << 20:
        raise Hold("Unexpected noCUE response size.")
    return candidate(report.strict_json(result.stdout), expected, pid)


def windows_check():
    before = windows_device(BEFORE)
    catalogue()
    if windows_device(BEFORE) != before:
        raise Hold("The mouse or firmware report changed during the check. Review Devices.")
    print(f"noCUE and the signed LVFS catalogue match the reviewed upgrade for {ROUTE}.")
    print("Use Devices > Check with Corsair to confirm current availability. No firmware was installed.")


def windows_device(expected, pid=PID):
    """Require the same unique USB identity on both sides of the service query."""
    try:
        serial = windows_usb.serial(pid)
        state, versions = windows_status(expected, pid)
        if windows_usb.serial(pid) != serial:
            raise Hold("The mouse changed during verification. Stop and review Devices.")
        return serial, state, versions
    except (OSError, ValueError):
        raise Hold(f"Could not confirm one healthy USB mouse ({pid}) with a unique serial. Review Devices.") from None


def audit(pid, snapshot, cabinet, live):
    """Read-only. No release selected here can flow into preparation or installation."""
    if live and sys.platform != "win32":
        raise Hold("A live audit requires Windows with noCUE installed.")
    record = payload.RECORDS[pid]
    release = record.release
    before = windows_device(None, pid) if live else None
    catalogue(snapshot, record)
    if cabinet:
        if cabinet.suffix.lower() != ".cab" or not cabinet.is_file():
            raise Hold("Choose a local LVFS .cab file.")
        with cabinet.open("rb") as source:
            verify_cabinet(source.read(release.archive[0] + 1), record)
    if live and windows_device(None, pid) != before:
        raise Hold("The USB mouse or firmware report changed during the audit. Review Devices.")
    print(f"Signed LVFS release {record.release_id} for {report.inventory()[pid]} (USB 1B1C:{pid}), "
          f"version {release.version} dated {release.released}.")
    if cabinet:
        print(f"Cabinet and firmware image match. Checked {record.image_size:,} image bytes in memory.")
    else:
        print("No cabinet or firmware image was supplied.")
    if live:
        version = before[2][pid]
        print(f"The connected mouse reported {version} twice.")
        if report.triplet(version) > report.triplet(release.version):
            print("The installed version is newer. Do not downgrade.")
        elif version == release.version:
            print("The versions agree. This cannot confirm the installed image.")
        else:
            print("The installed version is older. Use Devices > Check with Corsair to check availability.")
    if record.tested_from:
        print(f"Corsair recorded an upgrade test from {record.tested_from} on Linux.")
    else:
        print("No reviewed starting version. Preparation and installation are unavailable for this model.")
    print("This historical record cannot confirm current availability or a safe update. No firmware was installed.")


def tag(salt, serial):
    # Prevent accidental substitution without storing a raw serial. This tag
    # is not authorization. Only the live fwupd offer and signed data qualify.
    return hashlib.sha256(PACKAGE + salt + serial.upper().encode("ascii")).digest()


def write_package(path, files, cabinet, serial):
    # Fixed, bounded records. No paths, executable commands or archive extraction.
    salt = os.urandom(16)
    with path.open("xb") as dest:
        dest.write(PACKAGE + salt + tag(salt, serial))
        for name in METADATA_FILES:
            data = files[name]
            dest.write(len(data).to_bytes(4, "big"))
            dest.write(data)
        dest.write(cabinet)


def read_package(path, serial):
    if path.suffix.lower() != ".nocupd" or not path.is_file():
        raise Hold("Choose a prepared .nocupd file.")
    with path.open("rb") as source:
        if source.read(len(PACKAGE)) != PACKAGE:
            raise Hold("Unrecognized update package.")
        salt = source.read(16)
        if len(salt) != 16 or source.read(32) != tag(salt, serial):
            raise Hold("The prepared package does not match the connected mouse.")
        files = {}
        for name in METADATA_FILES:
            size = int.from_bytes(source.read(4), "big")
            if not 0 < size <= report.FILES[name][1]:
                raise Hold("Invalid package metadata length.")
            files[name] = source.read(size)
            if len(files[name]) != size:
                raise Hold("Incomplete package metadata.")
        cabinet = source.read(SIZE + 1)
    verify_catalogue(files, RECORD)
    verify_cabinet(cabinet)
    return cabinet


def prepare_windows(path):
    if path.suffix.lower() != ".nocupd" or path.exists():
        raise Hold("Choose a new .nocupd file in a writable folder.")
    before = windows_device(BEFORE)
    files = catalogue()
    cabinet = download()
    if windows_device(BEFORE) != before:
        raise Hold("The device or service state changed. No update package was saved.")
    write_package(path, files, cabinet, before[0])
    read_package(path, before[0])
    print(f"Saved and rechecked the signed catalogue, cabinet and firmware image for {ROUTE}.")
    print("Keep this file private. Use --install --prepared FILE on Linux. Windows has not flashed the mouse.")


def verify_windows(path):
    first = windows_device(None)
    read_package(path, first[0])
    time.sleep(1)
    if windows_device(None) != first:
        raise Hold("The mouse or firmware report changed. The result is uncertain. Do not retry the update.")
    version = first[2][PID]
    if version == BEFORE:
        raise Hold(f"The original mouse still reports {BEFORE}. No upgrade confirmed. Review Devices before proceeding.")
    if version != AFTER:
        raise Hold(f"The original mouse reports {version} instead of {AFTER}. Do not downgrade or retry. Contact Corsair.")
    print(f"The original mouse reported {AFTER} twice. The package matches. Check pointer movement.")
    print("Version readings cannot prove which installer or firmware bytes were used.")


@dataclass(frozen=True)
class Connection:
    port: str
    serial: str
    number: str


def connection():
    matches = []
    for port in USB.iterdir():
        # Include hub paths when counting, then require a direct connection.
        if not re.fullmatch(r"[0-9]+-[0-9]+(?:\.[0-9]+)*", port.name):
            continue
        if ((port / "idVendor").read_text("ascii").strip().upper() == "1B1C"
                and (port / "idProduct").read_text("ascii").strip().upper() == PID):
            matches.append(port)
    if len(matches) != 1 or "." in matches[0].name:
        raise Hold("Connect exactly one SABRE PRO CS directly to the PC.")
    port, = matches
    serial = (port / "serial").read_text("ascii").strip()
    number = (port / "devnum").read_text("ascii").strip()
    if (not re.fullmatch(r"[A-Za-z0-9_-]{6,128}", serial) or len(set(serial.lower())) < 2
            or serial.lower() in ("unknown", "default", "123456", "12345678", "1234567890")
            or not re.fullmatch(r"[1-9][0-9]{0,2}", number)):
        raise Hold("The USB connection or serial number could not be verified.")
    return Connection(port.name, serial, number)


def query(*args):
    # Use the system bus, never an environment-selected endpoint or executable.
    result = subprocess.run([MANAGER, *args, "--json"], cwd="/", env=MANAGER_ENV,
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=30, check=True)
    if not 0 < len(result.stdout) <= 4 << 20:
        raise Hold("Unexpected fwupd response size.")
    return report.strict_json(result.stdout)


def check_power():
    # A desktop may have no system battery. Ignore batteries in peripherals.
    for path in SUPPLIES.iterdir():
        if (path / "type").read_text("ascii").strip() != "Battery":
            continue
        if (path / "scope").exists() and (path / "scope").read_text("ascii").strip() == "Device":
            continue
        if (path / "present").exists() and (path / "present").read_text("ascii").strip() == "0":
            continue
        if ((path / "status").read_text("ascii").strip() not in ("Charging", "Full")
                or int((path / "capacity").read_text("ascii")) < 30):
            raise Hold("Connect AC power and charge the PC to at least 30% before updating.")


def runtime(data, usb, version):
    device = check.fwupd_device(data, PID)
    flags = set(device["Flags"])
    device_id = device.get("DeviceId")
    status = device.get("Status", "idle")
    report.triplet(device.get("VersionBootloader"))
    if (not isinstance(device_id, str) or not re.fullmatch("[0-9a-f]{40}", device_id)
            or sum(item.get("DeviceId") == device_id for item in data["Devices"]) != 1
            or any(item.get("ParentDeviceId") == device_id or item.get("ParentId") == device_id
                   for item in data["Devices"])
            or (device.get("CompositeId") and sum(item.get("CompositeId") == device["CompositeId"]
                                                 for item in data["Devices"]) != 1)
            or device.get("Serial", usb.serial) != usb.serial or "supported" not in flags
            or flags & {"locked", "needs-reboot", "needs-shutdown", "only-offline", "updatable-hidden",
                        "emulation-tag", "unreachable", "update-in-progress", "will-disappear", "internal",
                        "wait-for-replug", "another-write-required", "needs-activation", "historical",
                        "wildcard-install", "affects-fde", "has-multiple-branches", "unknown"}
            or (status != "idle" and not (type(status) is int and status == 1)) or device.get("Branch")
            or device.get("Version") != version):
        raise Hold(f"Expected one idle, supported SABRE PRO CS at {version} with a stable identity.")
    return device


def offer(device):
    releases = device.get("Releases")
    if not isinstance(releases, list) or len(releases) != 1 or not isinstance(releases[0], dict):
        raise Hold("fwupd must offer exactly one upgrade.")
    release, = releases
    checksums = release.get("Checksum")
    flags = release.get("Flags")
    if (release.get("AppstreamId") != RELEASE.component or release.get("RemoteId") != "lvfs"
            or release.get("Version") != AFTER or release.get("Branch")
            or release.get("Protocol", "com.corsair.bp") != "com.corsair.bp"
            or not isinstance(checksums, list) or not all(isinstance(c, str) for c in checksums)
            or [c for c in checksums if len(c) == 64] != [DIGEST]
            or not isinstance(flags, list) or not all(isinstance(f, str) for f in flags)
            or not {"trusted-metadata", "is-upgrade"} <= set(flags)
            or set(flags) - {"trusted-metadata", "trusted-payload", "trusted-report", "is-upgrade"}):
        raise Hold("fwupd did not offer the reviewed stable LVFS release.")


@dataclass(frozen=True)
class Target:
    usb: Connection
    device_id: str
    bootloader: str


def inspect(version):
    if version == BEFORE:
        check_power()
    usb = connection()
    device = runtime(query("get-devices"), usb, version)
    target = Target(usb, device["DeviceId"], device["VersionBootloader"])
    if version == BEFORE:
        candidate = runtime(query("get-updates", target.device_id), usb, BEFORE)
        if candidate["DeviceId"] != target.device_id or candidate["VersionBootloader"] != target.bootloader:
            raise Hold("fwupd returned an upgrade for a different device.")
        offer(candidate)
    if connection() != usb:
        raise Hold("The USB connection changed during the check.")
    return target


def verify_cabinet(data, record=None):
    try:
        payload.check_archive(data, record or RECORD)
    except ValueError:
        raise Hold("Could not verify the LVFS cabinet and its firmware image. Do not use this file.") from None


def download():
    url = report.CDN + FILENAME
    with report.build_opener(report.NoRedirects).open(url, timeout=30) as response:
        data = response.read(SIZE + 1)
    verify_cabinet(data)
    return data


def confirm(target):
    phrase = f"UPDATE {PID} {AFTER} {target.device_id[-6:]}"
    print(f"Install {ROUTE} on USB port {target.usb.port}?")
    print("Keep the PC on AC power and awake. Close other device tools. Have a spare input device ready.")
    print("An interruption can disable the mouse. There is no automatic rollback. Stop if a check is unresolved.")
    if input(f"Type {phrase} to proceed, or press Enter to cancel. ") != phrase:
        raise Hold("Cancelled. No firmware was written.")


def install(target, prepared=None):
    # Validate a prepared file before prompting. Its bytes stay in memory and
    # cannot be switched by replacing the file while waiting for confirmation.
    data = read_package(prepared, target.usb.serial) if prepared else None
    confirm(target)
    with tempfile.TemporaryDirectory(prefix="nocue-fw-", dir="/tmp", ignore_cleanup_errors=True) as temp:
        cabinet = Path(temp) / FILENAME
        with cabinet.open("xb") as output:
            output.write(data if data is not None else download())
        if inspect(BEFORE) != target:
            raise Hold("The device changed. No firmware was written.")
        report.identify_cab(cabinet, [RELEASE])
        # Do not time out, kill or retry a flash. Keep the daemon's authorization,
        # signature and compatibility checks. The target is never a wildcard.
        previous = signal.signal(signal.SIGINT, signal.SIG_IGN)
        try:
            subprocess.run([MANAGER, "local-install", str(cabinet), target.device_id, "--no-reboot-check"],
                           cwd="/", env=MANAGER_ENV, check=True)
            # The Corsair plugin waits for re-enumeration after legacy attach.
            # Two readings of the old USB connection cannot confirm a return.
            first = inspect(AFTER)
            time.sleep(1)
            if (first.usb.number == target.usb.number or first.usb.port != target.usb.port
                    or first.usb.serial != target.usb.serial
                    or first.device_id != target.device_id or first.bootloader != target.bootloader
                    or inspect(AFTER) != first):
                raise Hold(RECOVERY)
        except (Hold, OSError, ValueError, TypeError, RecursionError, subprocess.SubprocessError, KeyboardInterrupt):
            raise Hold(RECOVERY) from None
        finally:
            signal.signal(signal.SIGINT, previous)
    print(f"fwupd finished. The original SABRE PRO CS reported {AFTER} twice. Check pointer movement.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_mutually_exclusive_group(required=True)
    actions.add_argument("--audit", type=str.upper, choices=sorted(payload.RECORDS), action=check.Once,
                         help="compare a historical mouse release with signed LVFS metadata")
    actions.add_argument("--nocue", type=Path, action=check.Once, help="review a saved noCUE report only")
    actions.add_argument("--check", action="store_true", help="check the live mouse and signed LVFS data")
    actions.add_argument("--prepare", type=Path, action=check.Once, metavar="FILE.nocupd",
                         help="download and verify a package for the connected mouse on Windows")
    actions.add_argument("--verify", type=Path, action=check.Once, metavar="FILE.nocupd",
                         help="verify the package, original mouse and returned firmware on Windows")
    actions.add_argument("--install", action="store_true", help="check, confirm and install on Linux")
    parser.add_argument("--prepared", type=Path, action=check.Once, metavar="FILE.nocupd",
                        help="use a matching prepared package with --install, subject to fresh live checks")
    parser.add_argument("--snapshot", type=Path, action=check.Once, help="local signed LVFS data for --nocue or --audit")
    parser.add_argument("--cab", type=Path, action=check.Once, help="verify a local cabinet and its image with --audit")
    parser.add_argument("--live", action="store_true", help="include the connected mouse in a Windows --audit")
    args = parser.parse_args(argv)
    if args.snapshot and not (args.nocue or args.audit):
        parser.error("--snapshot requires --nocue or --audit")
    if (args.cab or args.live) and not args.audit:
        parser.error("--cab and --live require --audit")
    if args.prepared and not args.install:
        parser.error("--prepared requires --install")
    try:
        if args.audit:
            audit(args.audit, args.snapshot, args.cab, args.live)
        elif args.nocue:
            saved(args.nocue, args.snapshot)
        elif args.prepare or args.verify:
            if sys.platform != "win32":
                raise Hold("Preparation and return verification require Windows with noCUE installed.")
            if args.prepare:
                prepare_windows(args.prepare)
            else:
                verify_windows(args.verify)
        elif sys.platform == "win32" and args.check:
            windows_check()
        else:
            if sys.platform != "linux" or not Path(MANAGER).is_file() or not USB.is_dir():
                raise Hold("Live updates require Linux with system fwupd. On Windows use Devices > Check with Corsair.")
            if args.install and not (sys.stdin.isatty() and sys.stdout.isatty() and sys.stderr.isatty()):
                raise Hold("Installation needs an interactive terminal.")
            target = inspect(BEFORE)
            catalogue()
            if args.install:
                install(target, args.prepared)
            else:
                print(f"fwupd offers the reviewed upgrade for {ROUTE}. No firmware was downloaded or installed.")
        return 0
    except Hold as error:
        print(error, file=sys.stderr)
    except (EOFError, KeyboardInterrupt):
        print("Cancelled before installation.", file=sys.stderr)
    except (OSError, ValueError, TypeError, KeyError, OverflowError, RecursionError, subprocess.SubprocessError,
            lzma.LZMAError, ET.ParseError, zlib.error, http.client.HTTPException):
        print("Could not verify the device, report or signed LVFS data. Stopped before installation.", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
