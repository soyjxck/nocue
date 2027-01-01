# SPDX-License-Identifier: GPL-3.0-or-later
"""OpenRGB SDK v4 client for selected Direct controllers on the same PC.

Wire format: https://github.com/CalcProgrammer1/OpenRGB/blob/master/Documentation/OpenRGBSDK.md
"""

from contextlib import closing, contextmanager
from dataclasses import asdict, dataclass, field
import socket
import struct
import time

from settings import Controller, label, require

SERVER = ("127.0.0.1", 6742)  # The external SDK server, separate from noCUE on 6743.
HEADER = struct.Struct("<4sIII")
VERSION = struct.pack("<I", 4)
PER_LED = 1 << 5
AUTO_SAVE = 1 << 9
BAD_REPLY = "Invalid OpenRGB SDK reply. Check the server and device list."


class Reader:
    def __init__(self, body):
        self.data = memoryview(body)

    def take(self, size):
        require(size <= len(self.data), BAD_REPLY)
        field, self.data = self.data[:size], self.data[size:]
        return field

    def number(self, size=4):
        return int.from_bytes(self.take(size), "little")

    def string(self):
        value = bytes(self.take(self.number(2)))
        require(value.endswith(b"\0") and b"\0" not in value[:-1], BAD_REPLY)
        return value[:-1]


@dataclass(frozen=True)
class Description:
    controller: Controller
    ready: bool
    # Compare only within a poll. Don't print identifiers or store them in settings.
    identity: tuple[int, bytes, bytes] = field(repr=False)


def describe(body):
    r = Reader(body)
    require(r.number() == len(body), BAD_REPLY)
    device_type = r.number()
    name, vendor = r.string().decode(), r.string().decode()
    description, _, serial, location = (r.string() for _ in range(4))
    modes, active = r.number(2), r.number()
    direct = False
    for i in range(modes):
        mode = r.string()
        r.take(4)  # hardware-specific mode value
        flags = r.number()
        r.take(9 * 4)  # speed, brightness, palette limits and direction
        colour_mode = r.number()
        r.take(4 * r.number(2))  # mode palette
        if i == active:
            direct = (mode == b"Direct" and flags & PER_LED != 0
                      and flags & AUTO_SAVE == 0 and colour_mode == 1)

    for _ in range(r.number(2)):
        r.string()
        r.take(16)  # zone type and LED counts
        r.take(r.number(2))  # optional matrix
        for _ in range(r.number(2)):
            r.string()
            r.take(12)  # segment type, offset and count

    leds = r.number(2)
    for _ in range(leds):
        r.string()
        r.take(4)  # LED value
    colours = r.number(2)
    require(len(r.data) == colours * 4, BAD_REPLY)
    # Never stream back into noCUE or to a known Corsair controller that
    # might also be in use by noCUE. Only the selected device gets a frame.
    external = (location != b"noCUE" and description != b"noCUE lighting zone"
                and "corsair" not in (vendor + " " + name).casefold())
    ready = (external and direct and 1 <= leds <= 4096 and colours == leds
             and bool(label(name)) and (not vendor or bool(label(vendor))))
    return Description(Controller(vendor, name, leds), ready, (device_type, serial, location))


def scaled(target):
    if not target.look:
        return bytes(3)
    return bytes((value * target.brightness + 50) // 100 for value in target.look.rgb)


class Client:
    """Connect lazily and share one discovery among changes on a single poll."""

    def __init__(self):
        self.sock = None
        self.controllers = None
        self.failed = False
        self.remaining = 8 * 1024 * 1024

    def close(self):
        if self.sock:
            self.sock.close()
            self.sock = None

    @contextmanager
    def exchange(self):
        # After a transport or parsing error, the stream might no longer
        # be aligned. Do not issue more commands until the next poll.
        require(not self.failed, "OpenRGB connection failed. Check the SDK server.")
        self.failed = True
        self.deadline = time.monotonic() + 3
        yield
        self.failed = False

    def timeout(self):
        remaining = self.deadline - time.monotonic()
        require(remaining > 0, "OpenRGB SDK timed out. Check the server.")
        self.sock.settimeout(remaining)

    def receive(self, size):
        data = bytearray()
        while len(data) < size:
            self.timeout()
            chunk = self.sock.recv(size - len(data))
            require(chunk, "OpenRGB closed the connection. Check the SDK server.")
            data.extend(chunk)
        return data

    def send(self, index, command, body=b""):
        self.timeout()
        self.sock.sendall(HEADER.pack(b"ORGB", index, command, len(body)) + body)

    def request(self, index, command, body=b""):
        self.send(index, command, body)
        magic, device, reply, size = HEADER.unpack(self.receive(HEADER.size))
        # Reject unsolicited events, including a changed device list. v4
        # controller indices are valid only for this discovery.
        require((magic, device, reply) == (b"ORGB", index, command), BAD_REPLY)
        require(4 <= size <= (512 * 1024 if command == 1 else 4), BAD_REPLY)
        self.remaining -= size
        require(self.remaining >= 0, "OpenRGB device list is too large.")
        return self.receive(size)

    def discover(self):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.timeout()
        self.sock.connect(SERVER)
        version = int.from_bytes(self.request(0, 40, VERSION), "little")
        require(version >= 4, "OpenRGB SDK protocol 4 or newer is required.")
        self.send(0, 50, b"noCUE smart lights\0")
        count = int.from_bytes(self.request(0, 0), "little")
        require(count <= 128, "Too many OpenRGB devices. Limit the server to 128.")
        return [describe(self.request(i, 1, VERSION)) for i in range(count)]

    def get(self):
        if self.controllers is None:
            with self.exchange():
                self.controllers = self.discover()
        return self.controllers

    def matches(self, selected):
        return [i for i, d in enumerate(self.get())
                if (d.controller.vendor, d.controller.name) == (selected.vendor, selected.name)]

    def apply(self, selected, target):
        matches = self.matches(selected)
        require(len(matches) == 1, "Choose a unique OpenRGB vendor and name. List controllers again.")
        index = matches[0]
        discovered = self.controllers[index]
        require(discovered.controller == selected, "OpenRGB LED count changed. List controllers again.")
        require(discovered.ready, "Choose a third-party controller in per-LED Direct mode.")
        with self.exchange():
            # Check the target again immediately before using a mutable index.
            require(describe(self.request(index, 1, VERSION)) == discovered,
                    "OpenRGB configuration changed. List controllers again.")
            pixels = (scaled(target) + b"\0") * selected.leds
            self.send(index, 1050, struct.pack("<IH", 6 + len(pixels), selected.leds) + pixels)


def catalogue():
    with closing(Client()) as client:
        return [dict(asdict(d.controller), ready=d.ready and len(client.matches(d.controller)) == 1)
                for d in client.get()]
