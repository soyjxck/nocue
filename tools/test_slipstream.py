# SPDX-License-Identifier: GPL-3.0-or-later
"""A synthetic, two-device USB bus. Neither discovery nor failure tests open Windows HID."""
from contextlib import contextmanager, redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from integrations.slipstream import ironclaw as tool

D, M = "1B66", "1B4C"


def path(pid):
    return "\\\\?\\HID#VID_1B1C&PID_" + pid + "&MI_01&Col02#sample"


class Bus:
    def __init__(self):
        self.ports = [path(D), path(M)]
        self.serial = {D: "RECV001ABC", M: "MOUSE01234"}
        self.props = {p: {3: b"\1", 17: b"\x1c\x1b", 18: bytes.fromhex(p)[::-1],
                          19: b"\x01\x03\x02\x01"} for p in (D, M)}
        self.props[D][0x36] = b"\1"
        self.row = bytearray.fromhex("01 00 01 1c 1b 00 00 4c 1b 01 0a") + self.serial[M].encode()
        self.associations = {D: b"original", M: b"original"}
        self.held = set()
        self.slots = {}
        self.writes = []
        self.traffic = []
        self.prompts = 0
        self.break_at = None
        self.reject_at = None
        self.corrupt = None
        self.size = 8
        self.decline = False
        self.swap = False
        self.roster_size = len(self.row)
        self.wrong_usage = None
        self.after_confirm = lambda: None
        self.after_unplug = lambda: None

    def paths(self):
        return self.ports

    @contextmanager
    def handle(self, name, exclusive):
        assert name in (path(D), path(M))
        pid = D if name == path(D) else M
        assert pid not in self.held
        if exclusive:
            self.held.add(pid)
        try:
            yield pid
        finally:
            if exclusive:
                self.held.remove(pid)

    def inspect(self, handle, pid, *, usage_page, usage):
        assert handle == pid and usage_page == 0xFF42 and usage == 1
        if (pid, pid in self.held) == self.wrong_usage:
            return None
        if self.swap and pid == M and M in self.held:
            return "REPLACED000"
        return self.serial[pid]

    def flush(self, handle):
        assert handle in self.held
        return True

    def transfer(self, pid, data=None):
        assert pid in self.held
        if data is None:
            if len(self.traffic) == self.break_at:
                raise TimeoutError("test transport error after accepting a packet")
            if len(self.traffic) == self.reject_at:
                return self.answer[:3] + b"\x03" + self.answer[4:]
            return self.answer
        assert len(data) == 65 and data[:2] == b"\0\x08"
        op, args = data[2], data[3:]
        self.traffic.append((pid, op, args[0]))
        result = b""
        if op == 2:
            assert not any(args[1:])
            result = self.props[pid][args[0]]
        elif op == 1:
            assert args[:2] == b"\3\0" and args[2] in (1, 2) and not any(args[3:])
            self.props[pid][3] = args[2:3]
            self.slots.pop(pid, None)
        elif op == 13:
            assert pid not in self.slots and not any(args[2:])
            assert tuple(args[:2]) in ((0, 36), (1, 5), (1, 6))
            assert args[1] == 36 or self.props[pid][3] == b"\2"
            self.slots[pid] = tuple(args[:2])
        elif op == 5:
            assert args[:2] == bytes((1, self.slots.pop(pid)[0])) and not any(args[2:])
        elif op in (8, 9):
            slot, res = self.slots[pid]
            assert res != 6 and args[:2] == bytes((slot, 36 if res == 36 else 0))
            assert not any(args[2:])
            if op == 8:
                result = self.row if res == 36 else self.associations[pid]
            else:
                length = self.roster_size if res == 36 else self.size
                result = bytes(2) + length.to_bytes(4, "little")
        else:
            assert op == 6 and args[0] == 1 and self.held == {M, D} and self.prompts == 1
            assert self.props[M][3] == self.props[D][3] == b"\2"
            slot, res = self.slots[pid]
            length = int.from_bytes(args[1:5], "little")
            assert slot == 1 and length == {5: 8, 6: 16}[res] and not any(args[5 + length:])
            value = args[5:5 + length]
            self.writes.append((pid, res, value))
            if res == 5:
                self.associations[pid] = b"rejected" if self.corrupt == pid else value
        self.answer = (bytes((0, 0, op, 0)) + result).ljust(65, b"\0")

    def prompt(self, message):
        self.prompts += 1
        if self.prompts == 1:
            assert self.held == {M, D} and not self.writes and tool.CONFIRM in message
            self.after_confirm()
            return "yes" if self.decline else tool.CONFIRM
        assert self.held == {D} and self.prompts == 2
        assert self.props[M][3] == self.props[D][3] == b"\1"
        self.ports.remove(path(M))
        self.props[D][0x36] = b"\3"
        self.after_unplug()
        return ""


class TestIronclaw(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(tool.time, "sleep"))
        self.enterContext(patch.object(tool, "Windows", side_effect=AssertionError("no real HID")))

    def exercise(self, b, repair=True):
        try:
            return tool.run(b, repair, b.prompt)
        finally:
            self.assertFalse(b.held)

    def test_inspection_never_sets_a_property_or_credential(self):
        b = Bus()
        self.assertIn("matched twice", self.exercise(b, False))
        self.assertEqual(b.prompts, 0)
        self.assertTrue(all(op in (2, 5, 8, 9, 13) for _, op, _ in b.traffic))
        self.assertFalse(b.slots)

    def test_strict_sequence_fresh_material_and_cable_free_verification(self):
        one, two = Bus(), Bus()
        for b in (one, two):
            output = self.exercise(b)
            self.assertIn("online twice", output)
            self.assertNotIn("MOUSE01234", output)
            self.assertEqual([(p, r) for p, r, _ in b.writes], [(D, 5), (D, 6), (M, 5), (M, 6)])
            self.assertEqual([v for _, _, v in b.writes[:2]], [v for _, _, v in b.writes[2:]])
            self.assertNotEqual(b.writes[0][2], b"original")
            for pid in (D, M):
                i = b.traffic.index((pid, 6, 1))
                self.assertEqual(b.traffic[i:i+4], [(pid, op, 1) for op in (6, 5, 13, 6)])
            self.assertEqual(b.traffic.count((D, 2, 54)), 4)
            self.assertFalse(b.slots)
        self.assertNotEqual(one.writes[0][2], two.writes[0][2])
        self.assertNotEqual(one.writes[1][2], two.writes[1][2])

    def test_ambiguous_or_wrong_hardware_has_no_writes(self):
        for change in (
            lambda b: b.ports.append(path(D)), lambda b: b.ports.remove(path(M)),
            lambda b: b.ports.__setitem__(1, path("2B32")),
            lambda b: b.ports.__setitem__(0, path(D).replace("MI_01", "MI_00")),
            lambda b: b.ports.__setitem__(0, path(D).replace("1B1C", "BEEF")),
            lambda b: setattr(b, "swap", True),
            lambda b: setattr(b, "wrong_usage", (D, False)), lambda b: setattr(b, "wrong_usage", (M, True)),
            lambda b: b.serial.update({M: "00000000"}), lambda b: b.serial.update({M: b.serial[D]}),
            lambda b: b.props[D].update({17: b"\x1d\x1b"}), lambda b: b.props[M].update({18: b"\x32\x2b"}),
            lambda b: b.props[D].update({3: b"\2"}), lambda b: b.props[M].update({19: bytes(3)}),
            lambda b: b.props[D].update({54: b"\x81"}),
            lambda b: b.props[D].update({54: b"\3"}),
        ):
            b = Bus()
            change(b)
            with self.assertRaises(tool.Refused):
                self.exercise(b)
            self.assertFalse(b.writes or b.prompts)
            self.assertNotIn(1, [op for _, op, _ in b.traffic])

    def test_blank_multipoint_bad_slot_or_unidentified_roster(self):
        for index, value in ((0, 255), (1, 9), (2, 0), (2, 2), (2, 255), (3, 0), (5, 2),
                             (7, 0), (9, 7), (10, 0), (10, 255), (11, 0)):
            b = Bus()
            b.row[index] = value
            with self.assertRaises(tool.Refused):
                self.exercise(b)
            self.assertFalse(b.writes or b.prompts)

    def test_roster_size_and_padding_must_agree_with_the_only_record(self):
        for length in (0, 8, 20, 22, 62, 0xFFFFFFFF):
            b = Bus()
            b.roster_size = length
            with self.assertRaises(tool.Refused):
                self.exercise(b)
            self.assertFalse(b.writes or b.prompts)
        for length in (60, 61):
            b = Bus()
            b.roster_size = length
            self.assertIn("matched twice", self.exercise(b, False))
            b.row.append(1)
            with self.assertRaises(tool.Refused):
                self.exercise(b)
            self.assertFalse(b.writes or b.prompts)

    def test_cancel_and_changes_during_confirmation(self):
        for change in (lambda b: setattr(b, "decline", True),
                       lambda b: b.props[D].update({19: b"\x01\x03\x02\x02"}),
                       lambda b: b.associations.update({D: b"changed!"}),
                       lambda b: setattr(b, "size", 16),
                       lambda b: b.row.__setitem__(2, 2)):
            b = Bus()
            b.after_confirm = lambda: change(b)
            with self.assertRaises(tool.Refused):
                self.exercise(b)
            self.assertFalse(b.writes)
            self.assertEqual(b.props[M][3], b"\1")
            self.assertEqual(b.props[D][3], b"\1")

    def test_no_success_on_stale_or_incomplete_wireless_evidence(self):
        for change in (lambda b: b.ports.append(path(M)),
                       lambda b: b.props[D].update({54: b"\1"}),
                       lambda b: b.props[D].update({54: b"\7"}),
                       lambda b: b.associations.update({D: b"original"}),
                       lambda b: b.row.__setitem__(11, 0)):
            b = Bus()
            b.after_unplug = lambda: change(b)
            with self.assertRaises(tool.Refused):
                self.exercise(b)

    def test_lost_reply_after_every_packet_aborts_without_replaying_a_write(self):
        baseline = Bus()
        self.exercise(baseline)
        for number in range(1, len(baseline.traffic) + 1):
            b = Bus()
            b.break_at = number
            lost_open = baseline.traffic[number - 1][1] == 13
            with self.subTest(packet=number):
                if lost_open:
                    with self.assertRaisesRegex(tool.Refused, "Reconnect"):
                        self.exercise(b)
                else:
                    with self.assertRaises(TimeoutError):
                        self.exercise(b)
            if b.slots:
                self.assertTrue(lost_open)
            self.assertEqual([item[:2] for item in b.writes],
                             [item[:2] for item in baseline.writes[:len(b.writes)]])
            self.assertTrue(all(op in (1, 2, 5) for pid, op, _ in b.traffic[number:]))
            self.assertEqual(b.props[M][3], b"\1")
            self.assertEqual(b.props[D][3], b"\1")

    def test_wrong_target_opcode_status_or_truncation(self):
        for reply in (bytes(63), b"\1\2\0" + bytes(61), b"\0\1\0" + bytes(61), b"\0\2\3" + bytes(61)):
            with patch.object(tool.Link, "query", return_value=reply), self.assertRaises(tool.Refused):
                self.exercise(Bus())

    def test_refused_writes_never_continue_and_do_not_claim_success(self):
        baseline = Bus()
        self.exercise(baseline)
        for number, (_, command, _) in enumerate(baseline.traffic, 1):
            if command != 6:
                continue
            b = Bus()
            b.reject_at = number
            with self.assertRaises(tool.Refused):
                self.exercise(b)
            self.assertEqual(b.prompts, 1)
            self.assertTrue(all(op in (1, 2, 5) for _, op, _ in b.traffic[number:]))
            self.assertEqual(b.props[D][3], b"\1")
            self.assertEqual(b.props[M][3], b"\1")

    def test_bad_association_readback_on_either_side_never_advances_to_unplug(self):
        for pid in (D, M):
            b = Bus()
            b.corrupt = pid
            with self.assertRaisesRegex(tool.Refused, "read back"):
                self.exercise(b)
            self.assertEqual(b.prompts, 1)
            self.assertEqual(len(b.writes), 4)
            self.assertFalse(b.slots)

    def test_random_source_failure_precedes_any_credential_write(self):
        for values in ([b"original", bytes(16)], [b"fresh-id", OSError("unavailable")]):
            b = Bus()
            with patch.object(tool.secrets, "token_bytes", side_effect=values), self.assertRaises((OSError, tool.Refused)):
                self.exercise(b)
            self.assertFalse(b.writes)
            self.assertEqual(b.props[D][3], b"\1")
            self.assertEqual(b.props[M][3], b"\1")

    def test_check_open_timeout_recommends_reconnect_and_does_not_close_unowned_slot(self):
        baseline = Bus()
        self.exercise(baseline, False)
        b = Bus()
        b.break_at = baseline.traffic.index((D, 13, 0)) + 1
        with self.assertRaisesRegex(tool.Refused, "Reconnect"):
            self.exercise(b, False)
        self.assertEqual(b.slots, {D: (0, 36)})
        self.assertFalse(b.writes or b.prompts)

    def test_noninteractive_and_error_redaction(self):
        for flag in ("--check", "--repair"):
            with redirect_stderr(StringIO()), patch.object(sys.stdin, "isatty", return_value=False):
                self.assertEqual(tool.main([flag]), 2)
        console = StringIO()
        with redirect_stdout(console), redirect_stderr(console), patch.object(sys, "platform", "win32"), \
                patch.object(sys.stdin, "isatty", return_value=True), patch.object(console, "isatty", return_value=True), \
                patch.object(tool, "Windows", side_effect=OSError("private USB serial and packet bytes")):
            self.assertEqual(tool.main(["--repair"]), 1)
        self.assertNotIn("private", console.getvalue())
        self.assertIn("recovery", console.getvalue())


if __name__ == "__main__":
    unittest.main()
