# SPDX-License-Identifier: GPL-3.0-or-later
"""Opt-in repair of one existing IRONCLAW RGB WIRELESS association.

Bragi v1 framing and roster follow noCUE's crates/bragi and crates/peripheral.
For the public interoperability references and restrictions see README.md.
"""
import argparse
from contextlib import contextmanager
import re
import secrets
import sys
import time

from ..keyboard.onboard_hid import Link, Windows

RECEIVER = "1B66"
MOUSE = "1B4C"
CONFIRM = "REPAIR MY BROKEN IRONCLAW LINK"
RECOVERY = ("Wireless operation is unconfirmed. Keep the mouse wired. "
            "Reconnect both devices and use Corsair's pairing wizard for recovery.")


class Refused(Exception):
    """Only locally written instructions belong here. Never include an HID reply."""


class Cancelled(Refused):
    """The confirmation was declined before either device changed mode."""


def require(ok, message):
    if not ok:
        raise Refused(message)


def identity(serial):
    require(re.fullmatch(r"[a-zA-Z0-9_-]{8,50}", serial) and len(set(serial.upper())) > 2
            and serial.upper() not in ("12345678", "123456789", "1234567890", "0123456789"),
            "A unique serial number is required.")
    return serial.encode("ascii")


def candidates(windows, pid):
    prefix = re.escape("\\\\?\\hid#vid_1b1c&pid_" + pid)
    pattern = re.compile(prefix + r"&mi_01(?:&col[0-9a-f]{2})?#", re.I | re.ASCII)
    found = []
    for path in windows.paths():
        if pattern.match(path):
            with windows.handle(path, False) as handle:
                serial = windows.inspect(handle, pid, usage_page=0xFF42, usage=1)
                if serial is not None:
                    found.append((path, identity(serial)))
    return found


@contextmanager
def connect(windows, pid):
    found = candidates(windows, pid)
    require(len(found) == 1, "Connect just one original 1B66 receiver and one cabled 1B4C mouse.")
    path, expected = found[0]
    with windows.handle(path, True) as handle:
        serial = windows.inspect(handle, pid, usage_page=0xFF42, usage=1)
        require(serial and identity(serial) == expected, "The device changed while opening it.")
        yield Link(windows, handle, expected)


def exchange(device, opcode, body):
    # Always target the device on the cable. No forwarding to wireless peers.
    packet = bytes((8, opcode)) + body
    require(len(packet) <= 64, "Unexpected packet length.")
    reply = device.query(packet.ljust(64, b"\0"))
    require(len(reply) == 64 and reply[:3] == bytes((0, opcode, 0)),
            "The device refused the operation or returned an unexpected reply.")
    return reply[3:]


def read_property(device, number, size):
    return exchange(device, 2, bytes((number, 0)))[:size]


def check_mode(device, expected):
    for _ in range(2):
        require(read_property(device, 3, 1) == bytes((expected,)),
                "Unexpected device mode. Check that no other controller is using either device.")


def model(device, pid):
    require(read_property(device, 0x11, 2) == b"\x1c\x1b"
            and read_property(device, 0x12, 2) == int(pid, 16).to_bytes(2, "little"),
            "The device did not confirm its model.")
    version = read_property(device, 0x13, 4)
    require(version not in (bytes(4), b"\xff" * 4), "Cannot verify the firmware version.")
    return version


@contextmanager
def software(device):
    check_mode(device, 1)
    try:
        exchange(device, 1, b"\x03\x00\x02")
        check_mode(device, 2)
        yield
    finally:
        # Even a lost acknowledgement can mean the mode changed.
        exchange(device, 1, b"\x03\x00\x01")
        check_mode(device, 1)


@contextmanager
def resource(device, slot, number):
    # Do not take over an occupied handle or replay a failed operation.
    try:
        exchange(device, 0x0D, bytes((slot, number)))
    except (Exception, KeyboardInterrupt):
        # A missing reply cannot distinguish our open from someone else's handle.
        raise Refused("Cannot confirm the device handle. Reconnect both devices before continuing.") from None
    try:
        yield
    finally:
        exchange(device, 5, bytes((1, slot)))


def association(device):
    with resource(device, 1, 5):
        size = exchange(device, 9, b"\x01")[2:6]
        require(size == (8).to_bytes(4, "little"), "Unsupported association format.")
        value = exchange(device, 8, b"\x01")[:8]
        require(len(set(value)) > 1, "No existing association was found.")
        return value


def peer(receiver, serial, *, online):
    with resource(receiver, 0, 0x24):
        info = exchange(receiver, 9, b"\x00\x24")
        length = int.from_bytes(info[2:6], "little")
        end = 11 + len(serial)
        require(length in (end, 60, 61) and length >= end, "Unexpected receiver list length.")
        row = exchange(receiver, 8, b"\x00\x24")
    # The first-generation list starts with two format bytes and the peer count.
    # Refuse every other record layout, empty receivers and multipoint.
    require(row[:2] in (b"\x01\0", b"\x23\0", b"\x24\0")
            and row[2:9] == b"\x01\x1c\x1b\0\0\x4c\x1b"
            and row[9] in (0, 1) and row[10] == len(serial)
            and row[11:end] == serial and not any(row[end:]),
            "The receiver must list this exact mouse as its only peer.")
    bits = read_property(receiver, 0x36, 1)[0] & 0xFE
    require(bits == (2 if online else 0), "Unexpected radio status. Check the mouse connection.")
    return length, row[:end]


def existing(receiver, mouse, mode):
    require(receiver.serial.upper() != mouse.serial.upper(), "Device identities are ambiguous.")
    versions = []
    for device, pid in ((receiver, RECEIVER), (mouse, MOUSE)):
        check_mode(device, mode)
        versions.append(model(device, pid))
    return versions, peer(receiver, mouse.serial, online=False)


def renew(device, new_id, new_key):
    # These two records are one ordered operation. Do not read the secret record.
    for number, payload in ((5, new_id), (6, new_key)):
        with resource(device, 1, number):
            exchange(device, 6, b"\x01" + len(payload).to_bytes(4, "little") + payload)


def run(windows, repair, prompt):
    with connect(windows, RECEIVER) as receiver:
        with connect(windows, MOUSE) as mouse:
            before = existing(receiver, mouse, 1)
            if not repair:
                require(before == existing(receiver, mouse, 1), "The association changed during the check.")
                return "Mouse and receiver list matched twice. Association IDs and radio operation remain unchecked."
            answer = prompt("Only for a broken link on your own mouse and receiver. "
                            "Stop if any firmware update or pause is unresolved. "
                            "This replaces both radio credentials. There is no rollback. "
                            "Keep a spare input device and Corsair recovery available.\n"
                            f"Type {CONFIRM} to continue: ")
            if answer != CONFIRM:
                raise Cancelled("Repair cancelled before any setting changed.")
            with software(receiver), software(mouse):
                # File 05 may require software mode. Only inspect it after consent.
                previous = association(receiver)
                require(previous == association(mouse), "The devices do not share an existing association.")
                require(before == existing(receiver, mouse, 2), "Device state changed. Repair cancelled.")
                require(previous == association(receiver) == association(mouse), "The association changed.")
                new_id = secrets.token_bytes(8)
                new_key = secrets.token_bytes(16)
                require(new_id != previous and len(set(new_id)) > 1, "Could not generate a fresh association.")
                renew(receiver, new_id, new_key)
                renew(mouse, new_id, new_key)
                del new_key
                for device in (receiver, mouse):
                    require(association(device) == new_id, "The association did not read back.")
            serial = mouse.serial
        # Release only the mouse, retaining the original, exclusively held receiver.
        prompt("Unplug the mouse cable, switch to 2.4 GHz, wake the mouse and press Enter. ")
        require(not candidates(windows, MOUSE), "The cabled mouse is still present.")
        with software(receiver):
            require(association(receiver) == new_id, "The receiver did not retain the new association.")
        for _ in range(2):
            time.sleep(0.5)
            require(not candidates(windows, MOUSE), "The cabled mouse is still present.")
            check_mode(receiver, 1)
            versions, original_peer = before
            require(model(receiver, RECEIVER) == versions[0] and peer(receiver, serial, online=True) == original_peer,
                    "The original receiver and mouse could not be confirmed.")
    return "The same mouse was reported online twice without its cable. Test movement and buttons."


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true", help="Inspect an existing pair without changing settings.")
    action.add_argument("--repair", action="store_true", help="Replace credentials on this broken pair only.")
    args = parser.parse_args(argv)
    if sys.platform != "win32" or not sys.stdin.isatty() or not sys.stdout.isatty():
        print("Use a local interactive Windows terminal.", file=sys.stderr)
        return 2
    try:
        print(run(Windows(), args.repair, input))
    except Cancelled as error:
        print(error, file=sys.stderr)
        return 1
    except (Exception, KeyboardInterrupt) as error:
        # Transport errors can include paths, serials or buffers. Never echo them.
        print(str(error) if isinstance(error, Refused) else "The device operation stopped.", file=sys.stderr)
        if args.repair:
            print("If repair started, follow these recovery steps.", RECOVERY, file=sys.stderr)
        else:
            print("Reconnect both devices before another check.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
