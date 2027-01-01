# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests. HTTP uses in-memory sockets and UDP is mocked throughout."""

from contextlib import redirect_stderr, redirect_stdout
import hashlib
import http.client
import io
import json
from pathlib import Path
import socket
from struct import pack, unpack
import unittest
from unittest.mock import Mock, mock_open, patch

import bridge
import lan
import pc_rgb
import settings as s

EXAMPLE = Path(__file__).with_name("example.json")
PC_EXAMPLE = EXAMPLE.with_name("pc-example.json")
ASUS, MSI, GIGABYTE = s.devices(s.read_file(PC_EXAMPLE, 65536))
HUE, NANO, GOVEE = s.devices(s.read_file(EXAMPLE, 65536))
ROOM = "33333333-3333-4333-8333-333333333333"
SCENE = HUE.scenes["night"].scene
CERT = b"test certificate"
TOKEN = "local-test-key"
KEY = s.access("hue", TOKEN, hashlib.sha256(CERT).hexdigest())
NANO_KEY = s.access("nanoleaf", TOKEN)
OFF = s.Target()


def state(*ids, level=63, on=True):
    return {"controls": {"lights": on, "brightness": level},
            "scenes": [{"id": key, "active": True} for key in ids]}


def ok(*items):
    return {"errors": [], "data": items}


class Validation(unittest.TestCase):
    def test_bad_ip_or_config(self):
        for ip in ("127.0.0.1", "::1", "8.8.8.8", "192.168.1.255", "10.0.0.0", "192.168.1.5:80",
                   "host.local", "169.254.1.1", "172.32.0.1", "239.255.255.250", 123, None):
            with self.subTest(ip=ip), self.assertRaises(s.Error):
                s.address(ip)
        self.assertEqual(s.address("172.31.255.1"), "172.31.255.1")
        item = s.read_file(EXAMPLE, 65536)["devices"][2]
        for data in (None, [], {}, {"devices": []}, {"devices": [item, item]},
                     {"devices": [dict(item, token=TOKEN)]}, {"devices": [dict(item, default="#ff0")]},
                     {"devices": [dict(item, scenes={"s": {"scene": "rain"}})]},
                     {"devices": [dict(item, type="hue", group="../../bad")]},
                     {"devices": [dict(item, type="nanoleaf", default={"scene": "a\nb"})]}):
            with self.subTest(data=data), self.assertRaises(s.Error):
                s.devices(data)
        with self.assertRaises(s.Error):
            s.decode(b'{"active":true,"active":false}')
        with self.assertRaises(s.Error):
            s.decode(b'{"brightness":NaN}')

    def test_invalid_snapshot_cannot_trigger_defaults(self):
        for data in (None, {}, {"scenes": [], "controls": None}, state(level=True), state(level=-1),
                     state(level=101), state(level=30.0), state(on=1), state("same", "same"),
                     state([]), dict(state(), scenes=[{"id": "s", "active": 1}])):
            with self.subTest(data=data), self.assertRaises(s.Error):
                s.snapshot(data)

    def test_first_mapped_active_scene_wins_and_off_always_wins(self):
        self.assertEqual(s.target(HUE, s.snapshot(state("gaming", "night"))).look.scene, SCENE)
        data = state("night", "unmapped")
        data["scenes"][0]["active"] = False
        self.assertEqual(s.target(HUE, s.snapshot(data)), s.Target(63, HUE.default))
        for data in (state("gaming", on=False), state("gaming", level=0), state("night")):
            self.assertEqual(s.target(GOVEE, s.snapshot(data)), OFF)

    def test_pairing_file_is_exclusive_private_and_readable(self):
        path = Mock()
        with patch("builtins.open", mock_open()) as writer:
            s.save_access(path, KEY)
        self.assertEqual(writer.call_args.args, (path, "x"))
        with patch("os.open") as create:
            writer.call_args.kwargs["opener"]("fake", 123)
            create.assert_called_once_with("fake", 123, 0o600)
        data = "".join(c.args[0] for c in writer().write.call_args_list)
        path.open.return_value = io.BytesIO(data.encode())
        with patch("settings.key_path", return_value=path):
            self.assertEqual(s.load_access("hue", HUE.ip), KEY)
        path.open.return_value = io.BytesIO(b'{"token":"bad/token"}')
        with patch("settings.key_path", return_value=path), self.assertRaises(s.Error):
            s.load_access("nanoleaf", NANO.ip)

    def test_token_validation_and_redaction(self):
        self.assertNotIn(TOKEN, repr(KEY))
        for token in ("", [], "x/y", "q\r\nHeader: unsafe", ".."):
            with self.assertRaises(s.Error):
                s.access("nanoleaf", token)
        with self.assertRaises(s.Error):
            s.access("hue", TOKEN)


class Wire:
    def __init__(self, conn, response, cert):
        self.destination = (conn.host, conn.port, conn.timeout)
        self.response = response
        self.cert = cert
        self.raw = b""

    def getpeercert(self, binary_form):
        assert binary_form
        return self.cert

    def sendall(self, payload):
        self.raw += payload

    def makefile(self, mode):
        return io.BytesIO(self.response)

    def close(self):
        pass

    @property
    def body(self):
        return json.loads(self.raw.split(b"\r\n\r\n", 1)[1])


class Network(unittest.TestCase):
    def setUp(self):
        self.replies = []
        self.wires = []
        self.udp = self.enterContext(patch.object(socket, "socket"))
        self.dns = self.enterContext(patch.object(socket, "getaddrinfo", side_effect=AssertionError))
        self.enterContext(patch.object(http.client.HTTPConnection, "connect", lambda conn: self.connect(conn)))
        self.enterContext(patch.object(http.client.HTTPSConnection, "connect", lambda conn: self.connect(conn)))
        self.enterContext(patch("time.sleep"))
        self.out = self.enterContext(redirect_stdout(io.StringIO()))
        self.err = self.enterContext(redirect_stderr(io.StringIO()))

    def connect(self, conn):
        raw, cert = self.replies.pop(0)
        conn.sock = Wire(conn, raw, cert)
        self.wires.append(conn.sock)

    def reply(self, body=None, status=200, cert=CERT):
        raw = b"" if body is None else json.dumps(body).encode()
        head = f"HTTP/1.1 {status} Test\r\nContent-Length: {len(raw)}\r\n\r\n"
        self.replies.append((head.encode() + raw, cert))

    def test_check_and_preview_have_no_device_traffic(self):
        self.assertEqual(bridge.main(["check", str(EXAMPLE)]), 0)
        self.assertEqual(self.wires, [])
        self.reply(state("gaming"))
        self.assertEqual(bridge.main(["preview", str(EXAMPLE)]), 0)
        wire, = self.wires
        self.assertEqual(wire.destination, ("127.0.0.1", 6744, 2))
        self.assertTrue(wire.raw.startswith(b"GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:6744\r\n"))
        self.assertIn("Northern Lights", self.out.getvalue())
        self.assertIn("#2277FF", self.out.getvalue())
        self.udp.assert_not_called()

    def test_error_redirect_invalid_or_incomplete_json(self):
        self.reply({}, 503)
        self.reply(state(), 302)
        self.replies.append((b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n{", CERT))
        self.replies.append((b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n{", CERT))
        for _ in range(4):
            with self.assertRaises(s.Error):
                lan.read_nocue()
        self.reply(state())
        with patch.object(lan, "MAX_REPLY", 8), self.assertRaises(s.Error):
            lan.read_nocue()
        self.assertEqual(len(self.wires), 5)

    def test_hue_trust_required_before_registration_or_sending_key(self):
        self.reply()
        with patch("builtins.input", return_value="no"), self.assertRaises(s.Error):
            lan.pair("hue", HUE.ip)
        self.reply()
        self.reply(cert=b"other")
        with patch("builtins.input", return_value="pair"), self.assertRaises(s.Error):
            lan.pair("hue", HUE.ip)
        self.reply(cert=b"other")
        with self.assertRaises(s.Error):
            lan.apply(HUE, KEY, OFF)
        self.assertTrue(all(not wire.raw for wire in self.wires))

    def test_hue_pair_and_group_listing(self):
        self.reply()
        self.reply([{"success": {"username": TOKEN}}])
        with patch("builtins.input", return_value="pair"):
            self.assertEqual(lan.pair("hue", HUE.ip), KEY)
        self.assertNotIn(TOKEN, self.out.getvalue())
        self.assertTrue(self.wires[1].raw.startswith(b"POST /api HTTP/1.1"))
        self.assertIn("devicetype", self.wires[1].body)
        self.reply(ok({"id": ROOM, "metadata": {"name": "Desk"},
                       "services": [{"rid": HUE.group, "rtype": "grouped_light"}]}))
        self.reply(ok())
        self.reply(ok({"id": SCENE, "group": {"rid": ROOM}, "metadata": {"name": "Moon"}}))
        self.assertEqual(lan.catalogue("hue", HUE.ip, KEY),
                         [{"name": "Desk", "group": HUE.group, "scenes": {SCENE: "Moon"}}])

    def test_hue_colour_power_and_api_error_even_at_http_200(self):
        self.reply(ok({"rid": HUE.group}))
        self.reply(ok({"rid": HUE.group}))
        self.reply({"data": [], "errors": [{"description": TOKEN}]})
        lan.apply(HUE, KEY, s.Target(67, s.Look(rgb=(255, 0, 0))))
        lan.apply(HUE, KEY, OFF)
        with self.assertRaises(s.Error) as raised:
            lan.apply(HUE, KEY, OFF)
        self.assertNotIn(TOKEN, str(raised.exception))
        wire, off, _ = self.wires
        self.assertEqual(wire.destination, (HUE.ip, 443, 2))
        self.assertTrue(wire.raw.startswith(f"PUT /clip/v2/resource/grouped_light/{HUE.group} ".encode()))
        self.assertIn(f"hue-application-key: {TOKEN}\r\n".encode(), wire.raw)
        self.assertEqual(wire.body, {"on": {"on": True}, "dimming": {"brightness": 67},
                                     "color": {"xy": {"x": 0.64, "y": 0.33}}})
        self.assertEqual(off.body, {"on": {"on": False}})

    def test_hue_only_recalls_scene_in_configured_room(self):
        target = s.target(HUE, s.snapshot(state("night")))
        self.reply(ok({"owner": {"rid": ROOM}}))
        self.reply(ok({"group": {"rid": HUE.group}}))
        with self.assertRaises(s.Error):
            lan.apply(HUE, KEY, target)
        self.assertTrue(all(w.raw.startswith(b"GET ") for w in self.wires))
        self.reply(ok({"owner": {"rid": ROOM}}))
        self.reply(ok({"group": {"rid": ROOM}}))
        self.reply(ok({"rid": SCENE}))
        lan.apply(HUE, KEY, target)
        self.assertTrue(self.wires[-1].raw.startswith(f"PUT /clip/v2/resource/scene/{SCENE} ".encode()))
        self.assertEqual(self.wires[-1].body, {"recall": {"action": "active", "dimming": {"brightness": 63}}})

    def test_nanoleaf_pair_list_colour_effect_and_off(self):
        self.reply({"auth_token": TOKEN})
        path = Mock()
        path.exists.return_value = False
        with patch("bridge.key_path", return_value=path), patch("bridge.save_access") as save:
            self.assertEqual(bridge.main(["pair", "nanoleaf", NANO.ip]), 0)
            save.assert_called_once_with(path, NANO_KEY)
        self.assertNotIn(TOKEN, self.out.getvalue())
        self.assertTrue(self.wires[0].raw.startswith(b"POST /api/v1/new "))
        self.reply(["Northern Lights"])
        self.assertEqual(lan.catalogue("nanoleaf", NANO.ip, NANO_KEY), ["Northern Lights"])
        for _ in range(4):
            self.reply(status=204)
        lan.apply(NANO, NANO_KEY, s.Target(72, s.Look(rgb=(0, 255, 0))))
        lan.apply(NANO, NANO_KEY, s.target(NANO, s.snapshot(state("gaming"))))
        lan.apply(NANO, NANO_KEY, OFF)
        _, listing, colour, power, effect, off = self.wires
        self.assertEqual(colour.destination, (NANO.ip, 16021, 2))
        self.assertIn(f"GET /api/v1/{TOKEN}/effects/effectsList ".encode(), listing.raw)
        self.assertIn(f"PUT /api/v1/{TOKEN}/state ".encode(), colour.raw)
        self.assertEqual(colour.body, {"on": {"value": True}, "brightness": {"value": 72},
                                       "hue": {"value": 120}, "sat": {"value": 100}})
        self.assertEqual(power.body, {"on": {"value": True}, "brightness": {"value": 63}})
        self.assertIn(f"PUT /api/v1/{TOKEN}/effects ".encode(), effect.raw)
        self.assertEqual(effect.body, {"select": "Northern Lights"})
        self.assertEqual(off.body, {"on": {"value": False}})

    def test_govee_unicast_only(self):
        sock = self.udp.return_value.__enter__.return_value
        sock.sendto.side_effect = lambda data, destination: len(data)
        lan.apply(GOVEE, None, s.target(GOVEE, s.snapshot(state("gaming"))))
        lan.apply(GOVEE, None, OFF)
        calls = sock.sendto.call_args_list
        self.assertTrue(all(call.args[1] == (GOVEE.ip, 4003) for call in calls))
        self.assertEqual([json.loads(c.args[0])["msg"] for c in calls], [
            {"cmd": "turn", "data": {"value": 1}},
            {"cmd": "colorwc", "data": {"color": {"r": 34, "g": 119, "b": 255}, "colorTemInKelvin": 0}},
            {"cmd": "brightness", "data": {"value": 63}},
            {"cmd": "turn", "data": {"value": 0}},
        ])
        sock.recvfrom.assert_not_called()

    def test_dedup_retry_isolation_and_no_writes_on_missing_state(self):
        values = [state()] * 5 + [state(level=22)] * 2 + [None] * 3
        for value in values:
            self.reply(value)
        with (patch("bridge.load_access", return_value=NANO_KEY),
              patch("lan.apply", side_effect=[TimeoutError(TOKEN), None, OSError(TOKEN),
                                              OSError(TOKEN), None, None]) as send):
            self.assertEqual(bridge.run([NANO, GOVEE], False), 1)
        self.assertEqual([c.args[0] for c in send.call_args_list], [NANO, GOVEE, NANO, NANO, NANO, GOVEE])
        self.assertEqual([c.args[2].brightness for c in send.call_args_list], [63, 63, 63, 63, 22, 22])
        self.assertNotIn(TOKEN, self.err.getvalue())
        self.assertEqual(len(self.wires), len(values))

    def test_failed_partial_effect_reapplies_previous_target(self):
        mirror = bridge.Mirror(NANO, NANO_KEY)
        with patch("lan.apply", side_effect=[None, TimeoutError(), None]) as send:
            for ids in ([], ["gaming"], []):
                mirror.update(s.snapshot(state(*ids)), {}, None)
        self.assertEqual(send.call_count, 3)

    def test_once_across_all_three_devices(self):
        self.reply(state("gaming", level=48))
        self.reply(ok({"rid": HUE.group}))
        self.reply(status=204)
        self.reply(status=204)
        sock = self.udp.return_value.__enter__.return_value
        sock.sendto.side_effect = lambda data, destination: len(data)
        with patch("bridge.load_access", side_effect=[KEY, NANO_KEY, None]):
            self.assertEqual(bridge.main(["run", str(EXAMPLE), "--once"]), 0)
        source, hue, nano, effect = self.wires
        self.assertEqual(source.destination, ("127.0.0.1", 6744, 2))
        self.assertEqual(hue.body["dimming"]["brightness"], 48)
        self.assertEqual(nano.body["brightness"]["value"], 48)
        self.assertEqual(effect.body["select"], "Northern Lights")
        self.assertEqual(json.loads(sock.sendto.call_args.args[0])["msg"]["data"]["value"], 48)
        self.assertEqual(self.err.getvalue(), "")

    def test_missing_pairing_stops_before_any_device_writes(self):
        with patch("bridge.load_access", side_effect=[KEY, s.Error("Missing pairing.")]):
            self.assertEqual(bridge.main(["run", str(EXAMPLE), "--once"]), 1)
        self.assertEqual(self.wires, [])
        self.udp.assert_not_called()

    def test_once_has_no_retries_and_returns_failure(self):
        self.reply(state())
        with patch("lan.apply", side_effect=TimeoutError()) as send:
            self.assertEqual(bridge.run([GOVEE], True), 1)
            send.assert_called_once()


def sdk_string(value):
    raw = value.encode() + b"\0"
    return pack("<H", len(raw)) + raw


def sdk_device(controller, *, active=1, flags=32, mode="Direct", colour_mode=1, location="USB", colours=None):
    """Independent v4 fixture with a second mode, palette, matrix and segment."""
    n = controller.leds
    colours = n if colours is None else colours
    fields = (controller.name, controller.vendor, "controller", "v1", "private serial", location)
    data = pack("<I", 0) + b"".join(map(sdk_string, fields)) + pack("<HI", 2, active)
    data += sdk_string("Breathing") + pack("<12IHI", 9, 64, *([0] * 9), 2, 1, 0xff0022)
    data += sdk_string(mode) + pack("<12IH", 13, flags, *([0] * 9), colour_mode, 0)
    matrix = pack("<II", 1, n) + b"".join(pack("<I", i) for i in range(n))
    data += pack("<H", 1) + sdk_string("Panel") + pack("<IIIIH", 2, n, n, n, len(matrix)) + matrix
    data += pack("<H", 1) + sdk_string("Top") + pack("<III", 1, 0, n)
    data += pack("<H", n) + b"".join(sdk_string("LED") + pack("<I", i) for i in range(n))
    data += pack("<H", colours) + bytes(colours * 4)
    return pack("<I", len(data) + 4) + data


def sdk_reply(index, command, data):
    return pack("<4sIII", b"ORGB", index, command, len(data)) + data


class SdkSocket:
    def __init__(self, *controllers):
        self.address = None
        self.closed = False
        self.sent = []
        self.reply = sdk_reply(0, 40, pack("<I", 5)) + sdk_reply(0, 0, pack("<I", len(controllers)))
        self.reply += b"".join(sdk_reply(i, 1, data) for i, data in enumerate(controllers))

    def settimeout(self, timeout):
        assert 0 < timeout <= 3

    def connect(self, address):
        self.address = address

    def sendall(self, raw):
        magic, index, command, size = unpack("<4sIII", raw[:16])
        assert magic == b"ORGB" and size == len(raw) - 16
        self.sent.append((index, command, raw[16:]))

    def recv(self, size):
        size = min(size, 7)
        data, self.reply = self.reply[:size], self.reply[size:]
        return data

    def close(self):
        self.closed = True

    @property
    def frames(self):
        return [(i, body) for i, command, body in self.sent if command == 1050]


class PcLighting(unittest.TestCase):
    def setUp(self):
        self.out = self.enterContext(redirect_stdout(io.StringIO()))
        self.err = self.enterContext(redirect_stderr(io.StringIO()))
        self.enterContext(patch.object(socket, "getaddrinfo", side_effect=AssertionError))
        self.open = self.enterContext(patch.object(socket, "socket"))
        self.state = self.enterContext(patch("lan.read_nocue", return_value=s.snapshot(state("gaming", level=50))))

    def test_pc_config_rejects_remote_servers_scene_commands_and_duplicate_targets(self):
        item = s.read_file(PC_EXAMPLE, 65536)["devices"][0]
        for change in ({"ip": "10.1.2.3"}, {"port": 6743}, {"vendor": []}, {"name": "bad\ntext"},
                       {"name": " "}, {"leds": True}, {"leds": 0}, {"leds": 4097},
                       {"default": {"scene": "red"}}, {"scenes": {"game": {"scene": "Direct"}}}):
            with self.subTest(change=change), self.assertRaises(s.Error):
                s.devices({"devices": [dict(item, **change)]})
        with self.assertRaises(s.Error):
            s.devices({"devices": [item, dict(item, leds=14)]})
        self.assertEqual(bridge.main(["list", "openrgb", "192.168.1.100"]), 1)
        self.assertEqual(bridge.main(["check", str(PC_EXAMPLE)]), 0)
        self.state.assert_not_called()
        self.open.assert_not_called()

    def test_preview_local_only_and_off(self):
        self.assertEqual(bridge.main(["preview", str(PC_EXAMPLE)]), 0)
        preview = json.loads(self.out.getvalue())["targets"][0]
        self.assertEqual(preview["colour"], "#2277FF")
        self.assertEqual(preview["output"], "#113C80")
        self.assertNotIn("ip", preview)
        self.assertEqual(bridge.preview(ASUS, s.snapshot(state(on=False)))["output"], "#000000")
        self.open.assert_not_called()

    def test_list_has_no_writes_or_serial_and_reports_ineligible_controllers(self):
        pc = SdkSocket(sdk_device(ASUS.controller), sdk_device(MSI.controller, active=0),
                       sdk_device(GIGABYTE.controller), sdk_device(GIGABYTE.controller))
        self.open.return_value = pc
        self.assertEqual(bridge.main(["list", "openrgb"]), 0)
        self.assertEqual(pc.address, ("127.0.0.1", 6742))
        self.assertTrue(pc.closed)
        self.assertEqual(pc.sent[:3], [(0, 40, pack("<I", 4)), (0, 50, b"noCUE smart lights\0"), (0, 0, b"")])
        self.assertEqual(pc.sent[3:], [(i, 1, pack("<I", 4)) for i in range(4)])
        self.assertEqual([item["ready"] for item in json.loads(self.out.getvalue())], [True, False, False, False])
        self.assertNotIn("private serial", self.out.getvalue())
        self.state.assert_not_called()

    def test_run_resolves_by_name_in_current_order_and_sends_only_selected_controllers(self):
        a, m, g = (sdk_device(d.controller) for d in (ASUS, MSI, GIGABYTE))
        pc = SdkSocket(g, sdk_device(s.Controller("Other", "Do not touch", 4)), m, a)
        pc.reply += sdk_reply(3, 1, a) + sdk_reply(2, 1, m) + sdk_reply(0, 1, g)
        self.open.return_value = pc
        with patch("settings.key_path", side_effect=AssertionError):
            self.assertEqual(bridge.main(["run", str(PC_EXAMPLE), "--once"]), 0)
        self.open.assert_called_once_with(socket.AF_INET, socket.SOCK_STREAM)
        self.assertEqual(pc.frames, [(3, pack("<IH", 54, 12) + bytes([17, 60, 128, 0]) * 12),
                                     (2, pack("<IH", 14, 2) + bytes([119, 43, 34, 0]) * 2),
                                     (0, pack("<IH", 38, 8) + bytes([111, 60, 128, 0]) * 8)])
        self.assertTrue(pc.closed)
        self.assertFalse(pc.reply)

    def test_bad_target_isolated_and_unchanged_target_not_resent(self):
        data = sdk_device(MSI.controller)
        pc = SdkSocket(data)
        pc.reply += sdk_reply(0, 1, data)
        self.open.return_value = pc
        self.state.return_value = s.snapshot(state(on=False))
        with patch("lan.apply") as send:
            self.assertEqual(bridge.run([ASUS, MSI, GOVEE], True), 1)
            send.assert_called_once_with(GOVEE, None, OFF)
        self.assertEqual(pc.frames, [(0, pack("<IH", 14, 2) + bytes(8))])
        self.open.reset_mock()
        pc = SdkSocket(data)
        pc.reply += sdk_reply(0, 1, data)
        self.open.return_value = pc
        self.state.side_effect = [self.state.return_value] * 3 + [TimeoutError()] * 3
        with patch("bridge.time.sleep"):
            self.assertEqual(bridge.run([MSI], False), 1)
        self.open.assert_called_once()
        self.assertEqual(len(pc.frames), 1)

    def test_refuses_ambiguous_changed_or_unsupported_target(self):
        target = MSI.controller
        data = sdk_device(target)
        cases = [SdkSocket(), SdkSocket(data, data), SdkSocket(sdk_device(s.Controller(target.vendor, target.name, 3)))]
        for change in ({"active": 0}, {"mode": "Static"}, {"flags": 0}, {"flags": 32 | 512},
                       {"colour_mode": 2}, {"location": "noCUE"}, {"colours": 1}):
            cases.append(SdkSocket(sdk_device(target, **change)))
        for reply in (sdk_reply(0, 1, sdk_device(ASUS.controller)), sdk_reply(0, 100, b""),
                      sdk_reply(0, 1, sdk_device(target, location="USB 2")),
                      sdk_reply(0, 1, sdk_device(target, active=0))):
            pc = SdkSocket(data)
            pc.reply += reply
            cases.append(pc)
        for pc in cases:
            with self.subTest(reply=pc.reply[:30]):
                self.open.return_value = pc
                self.assertEqual(bridge.run([MSI], True), 1)
                self.assertFalse(pc.frames)
                self.assertTrue(pc.closed)
        self.assertFalse(pc_rgb.describe(sdk_device(s.Controller("CORSAIR", "RAM", 2))).ready)

    def test_malformed_peer_or_controller_cannot_trigger_frames(self):
        version = sdk_reply(0, 40, pack("<I", 4))
        for raw in (b"ORGB", b"XXXX" + version[4:], sdk_reply(1, 40, bytes(4)), sdk_reply(0, 40, bytes(4)),
                    sdk_reply(0, 40, bytes(5)), version + sdk_reply(0, 0, pack("<I", 129)),
                    version + sdk_reply(0, 0, pack("<I", 1)) + pack("<4sIII", b"ORGB", 0, 1, 524289)):
            pc = SdkSocket()
            pc.reply = raw
            self.open.return_value = pc
            self.assertEqual(bridge.run([MSI], True), 1)
            self.assertFalse(pc.frames)
            self.assertTrue(pc.closed)
        data = sdk_device(MSI.controller)
        for length in range(4, len(data)):
            with self.subTest(length=length), self.assertRaises(s.Error):
                pc_rgb.describe(pack("<I", length) + data[4:length])
        with self.assertRaises(s.Error):
            pc_rgb.describe(data[:8] + b"\xff\xff" + data[10:])

    def test_timeout_skips_rest_of_failed_sdk_poll_and_does_not_call_lan_for_pc(self):
        with (patch("pc_rgb.time.monotonic", side_effect=[0, 4]), patch("lan.apply") as send):
            self.assertEqual(bridge.run([MSI, ASUS, GOVEE], True), 1)
            send.assert_called_once_with(GOVEE, None, s.target(GOVEE, self.state.return_value))
            self.open.assert_called_once()
            self.open.return_value.sendall.assert_not_called()


if __name__ == "__main__":
    unittest.main()
