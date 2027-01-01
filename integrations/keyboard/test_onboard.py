# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic NXP firmware and Windows collections only. No native handles."""
from contextlib import contextmanager
from copy import deepcopy
import io
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock, patch

import onboard as app
import onboard_hid as hid


class Keyboard:
    serial = "synthetic-A"

    def __init__(self, pid="1B11", firmware=0x205, layout=0):
        self.pid, self.layout, self.firmware = pid, layout, firmware
        self.modes = {
            n: [bytearray((i + c * 30 + n) % 256 for i in range(144)) for c in range(3)]
            for n in range(1, 4 if pid == "1B11" else 2)
        }
        self.selected = None
        self.buffer = bytearray()
        self.sent = []
        self.names = ['User', 'Daily', 'Night', 'Gaming'][:len(self.modes) + 1]

    def query(self, packet):
        assert len(packet) == 64
        reply = bytearray(64)
        reply[:4] = packet[:4]
        if packet[:2] == b"\x0e\x01":
            reply[8:10] = self.firmware.to_bytes(2, "little")
            reply[12:16] = b"\x1c\x1b" + int(self.pid, 16).to_bytes(2, "little")
            reply[20], reply[23] = 192, self.layout
        elif packet[:3] == b"\x0e\x15\x01":
            assert packet[3] <= len(self.modes)
            reply[4:24] = bytes([packet[3] + 1]) * 20
        elif packet[:3] == b"\x0e\x16\x01":
            reply[4:36] = self.names[packet[3]].encode("utf-16-le").ljust(32, b"\0")
        elif packet[:5] == b"\x0e\x14\x03\x01\x01":
            assert packet[6] in (1, 2, 3)
            self.selected = self.modes[packet[5]][packet[6] - 1]
        elif packet[0] == 255:
            page, size = packet[1:3]
            start = (page - 1) * 60
            data = self.selected[start:start + 60]
            assert len(data) == size and packet[3] == 0
            reply[4:4 + size] = data
            if self.firmware >= 0x205 or self.firmware == 0x204 and self.pid == "1B33":
                reply[:4] = bytes([14, 255, page, size])
        else:
            raise AssertionError("Unexpected read")
        return bytes(reply)

    def send(self, packet):
        assert len(packet) == 64
        self.sent.append(packet)
        if packet[:3] == b"\x07\x16\x01":
            assert not any(packet[36:])
            self.names[packet[3]] = packet[4:36].decode("utf-16-le").rstrip("\0")
        elif packet[:5] == b"\x07\x14\x04\x01\x01":
            assert self.pid in ("1B20", "1B15", "1B44") and not any(packet[5:])
        elif packet[0] == 127:
            assert packet[1] == 1 + len(self.buffer) // 60
            size = packet[2]
            assert not packet[3] and not any(packet[4 + size:])
            self.buffer.extend(packet[4:4 + size])
        else:
            assert packet[:5] == b"\x07\x14\x03\x01\x01" and not any(packet[7:])
            assert len(self.buffer) == 144
            self.modes[packet[5]][packet[6] - 1] = self.buffer
            self.buffer = bytearray()


class Mouse(Keyboard):
    def __init__(self, pid="1B2E"):
        super().__init__(pid, 0x206, 1)
        self.registers = {
            2: bytes([2]), 3: bytes([4]), 4: bytes([0, 5]), 5: bytes([0x1f]),
            16: bytes([1, 2, 3]), 17: bytes([4, 5, 6])
        }
        if pid == "1B1E":
            self.registers.update({18: bytes([7, 8, 9]), 19: bytes([10, 11, 12])})
        if pid in ("1B14", "1B19", "1B2F", "1B32"):
            self.registers[18] = bytes([7, 8, 9])
        for i, dpi in enumerate((400, 800, 1200, 1600, 6400, 0)):
            self.registers[208 + i] = bytes([0]) + dpi.to_bytes(2, "little") * 2 + bytes([128, i, 192])

    def query(self, packet):
        if packet[:2] == b"\x0e\x13":
            assert packet[3] == 1 and not any(packet[4:])
            return (packet[:4] + self.registers[packet[2]]).ljust(64, b"\0")
        reply = bytearray(super().query(packet))
        if packet[:2] == b"\x0e\x01":
            reply[20] = 193
        return bytes(reply)

    def send(self, packet):
        if packet[:3] == b"\x07\x16\x01":
            return super().send(packet)
        assert packet[:2] == b"\x07\x13" and packet[3] == 1
        field = packet[2]
        assert field in self.registers and field != 5
        if field in (2, 3, 4):
            if field == 4:
                assert packet[5] == 5 and not any(packet[6:])
            else:
                assert not any(packet[5:])
            self.registers[field] = packet[4:5] + self.registers[field][1:]
        else:
            end = 7 if field < 208 else 12
            assert not any(packet[end:])
            self.registers[field] = packet[4:end]
        self.sent.append(packet)


class Tests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "recovery.json"
        for item in (patch("time.sleep"), patch("sys.stdout", new_callable=io.StringIO),
                     patch.object(hid.Windows, "__init__", side_effect=AssertionError("No hardware"))):
            item.start()
            self.addCleanup(item.stop)
        self.keyboard = Keyboard()
        self.source, _ = app.read_stable(self.keyboard, "1B11", 2)
        self.edit = dict(format=app.EDIT, source=self.source, changes={"G18": "#01A2B3", "Esc": "#FEDCBA"})
        _, self.colors = app.edited(self.edit)

    def save(self, approve=lambda _: True):
        app.apply(self.keyboard, self.source, self.colors, self.path, approve=approve)

    def test_browser_drafts_are_never_device_backups_or_edits(self):
        for pid in ("1B36", "1B3A", "1B17", "1B13", "1B11", "1B15"):
            with self.subTest(pid=pid):
                draft = dict(format="nocue/legacy-lighting/1", pid=pid, layout="ANSI")
                if pid in ("1B36", "1B3A"):
                    draft.update(firmware="0308", slot=1, names={"profile": "Home", "slot": "Desk"},
                                 brightness=[112] * 144)
                    with self.assertRaisesRegex(ValueError, "Unsupported device"):
                        app.check_target(pid, 1)
                else:
                    draft["packed"] = [0x77] * 216
                with self.assertRaises(ValueError):
                    app.validate(draft)
                with self.assertRaises(ValueError):
                    app.edited(draft)
                with self.assertRaises(ValueError):
                    app.edited(dict(format=app.EDIT, source=draft, changes={"A": "#FF0000"}))

    def test_all_models_revisions_and_layouts(self):
        for pid in ("1B17", "1B37", "1B39", "1B13", "1B33", "1B38", "1B11", "1B4F", "1B20"):
            for layout, firmware in enumerate([0x120, 0x203, 0x204, 0x205, 0x210]):
                with self.subTest(pid=pid, firmware=firmware):
                    keyboard = Keyboard(pid, firmware, layout)
                    slot = 3 if pid == "1B11" else 1
                    source, _ = app.read_stable(keyboard, pid, slot)
                    keys = app.keymap(source)
                    self.assertEqual(len(keys), len(set(keys.values())))
                    self.assertEqual(keys["W"], 26)
                    self.assertEqual("ISO1" in keys, layout in (1, 2))
                    self.assertEqual("Backslash" in keys, layout not in (1, 2))
                    self.assertEqual("G1" in keys, pid == "1B11")
                    self.assertEqual("N+" in keys, pid not in ("1B17", "1B37", "1B39"))
                    _, colors = app.edited(dict(format=app.EDIT, source=source, changes={"W": "#336699"}))
                    expected = deepcopy(keyboard.modes)
                    for channel, value in enumerate([51, 102, 153]):
                        expected[slot][channel][26] = value
                    app.apply(keyboard, source, colors, self.path.with_name(f"{pid}-{layout}.json"),
                              approve=lambda phrase: phrase == f"SAVE {pid} {slot}")
                    self.assertEqual(keyboard.modes, expected)
                    self.assertEqual(len(keyboard.sent), 13 if pid == "1B20" else 12)

    def test_red_keyboard_names_and_intensity_preserve_every_other_byte(self):
        for pid in ("1B15", "1B44", "1B3F", "1B40"):
            for layout, fw in enumerate([0x120, 0x205, 0x308]):
                with self.subTest(pid=pid, firmware=fw):
                    device = Keyboard(pid, firmware=fw, layout=layout)
                    before = deepcopy(device.modes)
                    source, _ = app.read_stable(device, pid, 1)
                    self.assertEqual("N+" in app.keymap(source), pid != "1B40")
                    edit = dict(format=app.EDIT, source=source, changes={"A": "#EF0000", "Esc": "#000000"},
                                names={"slot": "Study"})
                    _, target = app.edited(edit)
                    path = self.path.with_name(f"{pid}-{layout}.json")
                    app.apply(device, source, target, path, approve=lambda _: True)
                    expected = deepcopy(before)
                    expected[1][0][15] = 239
                    expected[1][0][0] = 0
                    self.assertEqual(device.modes, expected)
                    self.assertEqual(device.names, ["User", "Study"])
                    self.assertEqual(len(device.sent), 14 if pid in ("1B15", "1B44") else 13)
                    device.modes[1][1][15] ^= 1  # Unexpected change in a hidden plane
                    before[1][1][15] ^= 1
                    app.apply(device, app.read_json(path), None, path.with_suffix(".new.json"),
                              restoring=True, approve=lambda _: True)
                    self.assertEqual(device.modes, before)
                    self.assertEqual(device.names, ["User", "Daily"])
                    for bad in ("#000001", "#004000", "#77FFFF"):
                        with self.assertRaisesRegex(ValueError, "red brightness"):
                            app.edited(dict(edit, changes={"A": bad}))

    def test_supported_v3_revisions_are_individual_models(self):
        for pid in ("1B17", "1B37", "1B39", "1B13", "1B33", "1B38", "1B11", "1B4F", "1B20",
                    "1B15", "1B44", "1B3F", "1B40"):
            supported = 0x324 if pid == "1B4F" else 0x308
            with self.subTest(pid=pid):
                app.capture(Keyboard(pid, supported), pid, 1)
                for unknown in (0x300, supported + 1, 0x400):
                    with self.assertRaises(ValueError):
                        app.capture(Keyboard(pid, unknown), pid, 1)
                if pid in ("1B40", "1B3F", "1B44", "1B4F"):
                    app.capture(Keyboard(pid, 0x100), pid, 1)
                else:
                    with self.assertRaises(ValueError):
                        app.capture(Keyboard(pid, 0x119), pid, 1)

    def test_mouse_models_and_sensor_ceilings(self):
        profiles = [
            ("1B12", 2, 8200, 0x302), ("1B2E", 2, 12000, 0x306), ("1B1E", 4, 12000, 0x304),
            ("1B14", 3, 6400, 0x302), ("1B19", 3, 8200, 0x302),
            ("1B2F", 3, 10000, 0x304), ("1B32", 3, 6400, 0x304),
        ]
        for pid, zones, maximum, version in profiles:
            with self.subTest(pid=pid):
                mouse = Mouse(pid)
                original = deepcopy(mouse.registers)
                mouse.firmware = version + 1
                with self.assertRaises(ValueError):
                    app.capture(mouse, pid, 1)
                mouse.firmware = version
                source, _ = app.read_stable(mouse, pid, 1)
                self.assertEqual(len(source["rows"][0]), zones)
                edit = dict(format=app.MOUSE_EDIT, source=source, names={"slot": "Travel"},
                            changes={f"Zone{zones}": "#135799", "DPI2": "#2255AA"},
                            dpi={"DPI2": [100, maximum]}, settings={"lift": 3, "snap": 1, "default": 1})
                for invalid in [{"dpi": {"DPI2": [maximum + 1, 200]}}, {"dpi": {"DPI2": [200, maximum + 1]}},
                                {"changes": {f"Zone{zones+1}": "#010203"}}]:
                    with self.assertRaises(ValueError):
                        app.edited(dict(edit, **invalid))
                _, target = app.edited(edit)
                file = self.path.with_name(f"mouse-{pid}.json")
                app.apply(mouse, source, target, file, approve=lambda text: text == f"SAVE {pid} 1 SETTINGS")
                self.assertEqual(mouse.registers[15 + zones], bytes.fromhex("13 57 99"))
                self.assertEqual(mouse.registers[210], b"\0\x64\0" + maximum.to_bytes(2, "little") + b"\x22\x55\xaa")
                self.assertEqual(mouse.registers[5], original[5])
                self.assertEqual(mouse.registers[213], original[213])
                app.apply(mouse, app.read_json(file), None, file.with_suffix(".now.json"), restoring=True,
                          restore_settings=True, approve=lambda text: text == f"RESTORE {pid} 1 SETTINGS")
                self.assertEqual(mouse.registers, original)
                self.assertEqual(mouse.names, ["User", "Daily"])
                mouse.registers[210] = b"\0" + (maximum + 1).to_bytes(2, "little") + original[210][3:]
                with self.assertRaises(ValueError):
                    app.capture(mouse, pid, 1)

    def test_backup_before_first_write_and_restore(self):
        old = deepcopy(self.keyboard.modes)
        self.save(lambda phrase: phrase == "SAVE 1B11 2" and app.read_json(self.path) == self.source)
        self.assertEqual(len(self.keyboard.sent), 12)
        for plane, expected in enumerate((0x01, 0xA2, 0xB3)):
            self.assertEqual(self.keyboard.sent[plane * 4 + 2][27], expected)
            self.assertEqual(self.keyboard.sent[plane * 4 + 3][:7], bytes([7, 20, 3, 1, 1, 2, plane + 1]))
        self.keyboard.modes[2][1][137] ^= 255  # reserved indicator must survive restore
        old[2][1][137] ^= 255
        app.apply(self.keyboard, app.validate(app.read_json(self.path)), None, self.path.with_name("now.json"),
                  restoring=True, approve=lambda phrase: phrase == "RESTORE 1B11 2")
        self.assertEqual(self.keyboard.modes, old)

    def test_wrong_id_firmware_layout_or_reply(self):
        for keyboard in (Keyboard("1B38"), Keyboard(firmware=0x119), Keyboard(firmware=0x2af),
                         Keyboard(firmware=0x300), Keyboard(layout=5)):
            with self.assertRaises(ValueError):
                app.capture(keyboard, "1B11", 1)
        for bad in (bytes(64), bytes(63), b"\x0e\xff\x01\x3c" + bytes(60)):
            with self.assertRaises(ValueError):
                app.ask(Mock(query=Mock(return_value=bad)), [255, 1, 60, 0])

    def test_unsupported_slots_and_forged_files(self):
        for pid, slot in [("1B33", 2), ("1B11", 4), ("1B11", True), ("1B11", -1), ("1B7C", 1)]:
            with self.assertRaises(ValueError):
                app.check_target(pid, slot)
        for field, value in [("rows", [[["W", 137]]]), ("pid", "1B33"), ("device", ""), ("layout", True),
                             ("colors", ["#000000"] * 143)]:
            with self.assertRaises(ValueError):
                app.validate(dict(self.source, **{field: value}))
        for changes in ({"Brightness": "#123456"}, {"W": "#AABBCE00"}, {"X": "red"}, []):
            with self.assertRaises(ValueError):
                app.edited(dict(self.edit, changes=changes))
        for document in (b'{"slot":1,"slot":2}', b"x" * 32769):
            self.path.write_bytes(document)
            with self.assertRaises(ValueError):
                app.read_json(self.path)

    def test_stale_device_changed_slot_and_missing_confirmation(self):
        self.keyboard.serial = "another"
        with self.assertRaises(ValueError):
            self.save()
        self.keyboard.serial = Keyboard.serial
        self.keyboard.modes[2][0][12] ^= 1
        with self.assertRaises(ValueError):
            self.save()
        self.keyboard.modes[2][0][12] ^= 1
        with self.assertRaisesRegex(ValueError, "Cancelled"):
            self.save(lambda _: False)
        self.assertEqual(app.read_json(self.path), self.source)
        with self.assertRaises(FileExistsError):
            self.save()
        self.assertFalse(self.keyboard.sent)

    def test_device_or_file_change_during_confirmation(self):
        def stale(_):
            self.keyboard.modes[1][0][0] ^= 1
            return True

        with self.assertRaisesRegex(ValueError, "changed during"):
            self.save(stale)
        self.path = self.path.with_name("second.json")
        with self.assertRaisesRegex(ValueError, "Recovery file"):
            self.save(lambda _: self.path.write_text("{}"))
        self.assertFalse(self.keyboard.sent)

    def test_relabelled_backup_cannot_target_an_identical_neighbour(self):
        self.keyboard.modes[3] = deepcopy(self.keyboard.modes[2])
        renamed = dict(self.source, slot=3)
        with self.assertRaisesRegex(ValueError, "Different"):
            app.apply(self.keyboard, renamed, self.colors, self.path, approve=self.fail)
        with self.assertRaisesRegex(ValueError, "Different"):
            app.apply(self.keyboard, renamed, None, self.path, restoring=True, approve=self.fail)
        self.assertFalse(self.keyboard.sent)

    def test_reject_unstable_telemetry_or_uncommitted_backup(self):
        original = self.keyboard.query

        def switch_profile(packet):
            response = original(packet)
            if packet[:2] == bytes([14, 1]):
                self.keyboard.modes[1][1][88] ^= 1
            return response

        with patch.object(self.keyboard, "query", switch_profile), self.assertRaisesRegex(ValueError, "changed"):
            self.save()
        with patch("os.fsync", side_effect=OSError("full")), self.assertRaises(OSError):
            self.save()
        self.assertFalse(self.keyboard.sent)

    def test_interrupted_or_ignored_write_is_never_retried(self):
        count = 0

        def fail(packet):
            nonlocal count
            count += 1
            if count == 6:
                raise TimeoutError()

        self.keyboard.send = fail
        with self.assertRaisesRegex(ValueError, "partial change"):
            self.save()
        self.assertEqual(count, 6)
        self.assertEqual(app.read_json(self.path), self.source)
        self.path = self.path.with_name("ignored.json")
        self.keyboard.send = Mock()
        with self.assertRaisesRegex(ValueError, "Readback"):
            self.save()
        self.assertEqual(self.keyboard.send.call_count, 12)

    def test_noop_never_touches_storage(self):
        app.apply(self.keyboard, self.source, self.source, self.path, approve=self.fail)
        self.assertFalse(self.path.exists())
        self.assertFalse(self.keyboard.sent)

    def test_console_requires_tty_and_exact_text(self):
        with self.assertRaises(ValueError):
            app.confirm("SAVE 1B11 2")
        with patch("sys.stdin.isatty", return_value=True), patch("sys.stdout.isatty", return_value=True):
            with patch("builtins.input", return_value="SAVE 1B11 1"):
                self.assertFalse(app.confirm("SAVE 1B11 2"))
            with patch("builtins.input", return_value="SAVE 1B11 2"):
                self.assertTrue(app.confirm("SAVE 1B11 2"))

    def test_names_only_save_and_restore_without_lighting_or_id_writes(self):
        edit = dict(self.edit, changes={}, names={"profile": "Bureau", "slot": "Soirée 🖱"})
        source, target = app.edited(edit)
        app.apply(self.keyboard, source, target, self.path, approve=lambda text: text == "SAVE 1B11 2 PROFILE")
        self.assertEqual(self.keyboard.names, ["Bureau", "Daily", "Soirée 🖱", "Gaming"])
        self.assertEqual([p[:4] for p in self.keyboard.sent], [bytes([7, 22, 1, 0]), bytes([7, 22, 1, 2])])
        self.assertEqual(self.keyboard.sent[1][4:], "Soirée 🖱".encode("utf-16-le").ljust(60, b"\0"))
        app.apply(self.keyboard, app.read_json(self.path), None, self.path.with_name("after.json"),
                  restoring=True, approve=lambda text: text == "RESTORE 1B11 2 PROFILE")
        self.assertEqual(self.keyboard.names, ["User", "Daily", "Night", "Gaming"])

    def test_slot_only_rename_and_legacy_lighting_keep_shared_profile(self):
        source, target = app.edited(dict(self.edit, changes={}, names={"slot": "Library"}))
        app.apply(self.keyboard, source, target, self.path, approve=lambda text: text == "SAVE 1B11 2")
        self.assertEqual(len(self.keyboard.sent), 1)
        old = dict(self.source, format=app.V1_BACKUP)
        del old["names"]
        v1 = dict(format=app.V1_EDIT, source=old, changes={"G18": "#CC33CC"})
        source, target = app.edited(v1)
        app.apply(self.keyboard, source, target, self.path.with_name("v1.json"), approve=lambda _: True)
        self.assertEqual(self.keyboard.names[2], "Library")
        self.assertEqual(len(self.keyboard.sent), 13)
        app.apply(self.keyboard, old, None, self.path.with_name("reverted.json"),
                  restoring=True, approve=lambda _: True)
        self.assertEqual(self.keyboard.names[2], "Library")
        with self.assertRaises(ValueError):
            app.edited(dict(v1, names={"slot": "Replaced"}))

    def test_name_limits_invalid_unicode_and_changed_neighbor(self):
        text = "🖱" * 7 + "x"
        self.assertEqual(app.decode_name(app.encode_name(text)), text)
        for invalid in ("a" * 16, "🖱" * 8, "\n", "a\0b", "\udc00", "\u202eABC", 1):
            with self.assertRaises(ValueError):
                app.edited(dict(self.edit, names={"slot": invalid}))
        with self.assertRaises(ValueError):
            app.decode_name(("A\0B").encode("utf-16-le").ljust(32, b"\0"))
        with self.assertRaises(ValueError):
            app.edited(dict(self.edit, names={"3": "other"}))

        def rename(_):
            self.keyboard.names[3] = "Interruption"
            return True

        with self.assertRaisesRegex(ValueError, "changed during"):
            self.save(rename)
        self.assertFalse(self.keyboard.sent)

    def test_mouse_save_readback_and_restore(self):
        for pid, zone in [("1B2E", 2), ("1B1E", 4)]:
            mouse = Mouse(pid)
            original = deepcopy(mouse.registers)
            source, _ = app.read_stable(mouse, pid, 1)
            self.assertEqual(source["mouse"]["stages"][3], [1600, 1600])
            editable = dict(format=app.MOUSE_EDIT, source=source, names={"slot": "Mouse"},
                            changes={f"Zone{zone}": "#FF2277", "DPI3": "#0145AB"}, dpi={"DPI3": [100, 12000]})
            _, target = app.edited(editable)
            file = self.path.with_name(pid + ".json")
            app.apply(mouse, source, target, file, approve=lambda text: text == f"SAVE {pid} 1")
            self.assertEqual(len(mouse.sent), 3)
            self.assertEqual(mouse.registers[15 + zone], b"\xff\x22\x77")
            self.assertEqual(mouse.sent[-1], bytes.fromhex("07 13 d3 01 00 64 00 e0 2e 01 45 ab").ljust(64, b"\0"))
            for field in original.keys() - {15 + zone, 211}:
                self.assertEqual(mouse.registers[field], original[field])
            app.apply(mouse, app.read_json(file), None, self.path.with_name(pid + "-restore.json"),
                      restoring=True, approve=lambda _: True)
            self.assertEqual(mouse.registers, original)
            self.assertEqual(mouse.names, ["User", "Daily"])

    def test_mouse_policy_and_record_shape_fail_closed(self):
        mouse = Mouse()
        source, _ = app.read_stable(mouse, "1B2E", 1)
        edit = dict(format=app.MOUSE_EDIT, source=source, changes={})
        for update in [
                {"dpi": {"DPI5": [900, 900]}}, {"changes": {"DPI5": "#AB1234"}},
                {"dpi": {"DPI1": [99, 200]}}, {"dpi": {"DPI1": [100, 12001]}},
                {"dpi": {"DPI1": [True, 200]}}, {"dpi": {"Sniper": [10.0, 500]}},
                {"dpi": {"Zone1": [800, 800]}}, {"dpi": {"DPI1": [0, 0]}}, {"mask": 63}]:
            with self.assertRaises(ValueError):
                app.edited(dict(edit, **update))
        for field, unexpected in [(209, b"\x11" + mouse.registers[209][1:]), (16, bytes([0, 1, 2, 3])),
                                  (5, bytes([255])), (3, bytes([0])), (2, bytes([5]))]:
            with patch.dict(mouse.registers, {field: unexpected}), self.assertRaises(ValueError):
                app.capture(mouse, "1B2E", 1)
        mouse.registers[2] = b"\x01"
        with self.assertRaises(ValueError):
            app.apply(mouse, source, None, self.path, restoring=True, approve=self.fail)
        self.assertFalse(mouse.sent)

    def test_mouse_settings_exact_bytes_and_explicit_restore(self):
        for pid in ("1B2E", "1B1E"):
            for marker in (0, 5):
                with self.subTest(pid=pid, marker=marker):
                    mouse = Mouse(pid)
                    mouse.registers[4] = bytes([0, marker])
                    original = deepcopy(mouse.registers)
                    source, _ = app.read_stable(mouse, pid, 1)
                    self.assertEqual(source["format"], "nocue/onboard/3")
                    edit = dict(source=source, changes={}, format="nocue/paint/3",
                                settings={"default": 3, "lift": 1, "snap": 1})
                    _, target = app.edited(edit)
                    self.assertTrue(app.show(source, target))
                    path = self.path.with_name(f"{pid}-{marker}.json")
                    after = self.path.with_name(f"{pid}-{marker}-restored.json")
                    app.apply(mouse, source, target, path, approve=lambda text: text == f"SAVE {pid} 1 SETTINGS")
                    self.assertEqual(mouse.sent, [bytes.fromhex(p).ljust(64, b"\0") for p in (
                        "07 13 02 01 03", "07 13 03 01 01", "07 13 04 01 01 05")])
                    self.assertEqual(app.read_json(path), source)
                    for field in original.keys() - {2, 3, 4}:
                        self.assertEqual(mouse.registers[field], original[field])
                    with self.assertRaisesRegex(ValueError, "--mouse-settings"):
                        app.apply(mouse, source, None, after, restoring=True, approve=self.fail)
                    self.assertFalse(after.exists())
                    self.assertEqual(len(mouse.sent), 3)
                    app.apply(mouse, source, None, after, restoring=True, restore_settings=True,
                              approve=lambda text: text == f"RESTORE {pid} 1 SETTINGS")
                    self.assertEqual(mouse.registers, original)
                    self.assertEqual(mouse.sent[-1], bytes.fromhex("07 13 04 01 00 05").ljust(64, b"\0"))
                    self.assertEqual(app.read_json(after), target)

    def test_invalid_settings_and_sniper_default_rejected(self):
        mouse = Mouse()
        source, _ = app.read_stable(mouse, mouse.pid, 1)
        edit = dict(source=source, changes={}, format=app.MOUSE_EDIT)
        for settings in ({"default": 0}, {"default": 5}, {"default": -1}, {"default": True},
                         {"default": 6}, {"lift": 0}, {"lift": 6}, {"lift": 1.5}, {"snap": 5},
                         {"snap": True}, {"snap": "on"}, {"mask": 3}, {"snapByte": 0}, {}, []):
            with self.assertRaises(ValueError):
                app.edited(dict(edit, settings=settings))
        for level in range(1, 6):
            app.edited(dict(edit, settings={"lift": level}))
        mouse.registers[2] = b"\0"
        other, _ = app.read_stable(mouse, mouse.pid, 1)
        with self.assertRaisesRegex(ValueError, "ordinary"):
            app.edited(dict(edit, source=other, settings={"default": 1}))
        with self.assertRaisesRegex(ValueError, "ordinary"):
            app.apply(mouse, source, None, self.path, restoring=True, restore_settings=True, approve=self.fail)
        _, target = app.edited(dict(edit, source=other, settings={"lift": 5}))
        app.apply(mouse, other, target, self.path, approve=lambda _: True)
        self.assertEqual(mouse.sent, [bytes.fromhex("07 13 03 01 05").ljust(64, b"\0")])

    def test_mouse_settings_record_identity_and_padding(self):
        mouse = Mouse()
        source, _ = app.read_stable(mouse, mouse.pid, 1)
        for field, record in [(2, b"\x02\x01"), (3, b"\x03\x05"), (4, b"\x00\x04"),
                              (4, b"\x01\x05\x01"), (4, b"\x02\x05"), (5, b"\x1f\x01")]:
            with patch.dict(mouse.registers, {field: record}), self.assertRaises(ValueError):
                app.capture(mouse, mouse.pid, 1)
        for field in (2, 3, 4, 5):
            with patch.dict(mouse.registers, {field: mouse.registers[field].ljust(59, b"\0") + b"\x01"}):
                with self.assertRaises(ValueError):
                    app.capture(mouse, mouse.pid, 1)
        for field, changed in [(4, b"\x00"), (5, b"\x0f"), (2, b"\x03")]:
            with patch.dict(mouse.registers, {field: changed}), self.assertRaises(ValueError):
                app.apply(mouse, source, source, self.path, approve=self.fail)
        self.assertFalse(mouse.sent)

    def test_mouse_v2_restore_never_changes_settings(self):
        mouse = Mouse()
        source, _ = app.read_stable(mouse, mouse.pid, 1)
        old = deepcopy(source)
        old["format"] = "nocue/onboard/2"
        del old["mouse"]["snapByte"]
        edit = dict(source=old, changes={"Zone1": "#AA2233"}, format="nocue/paint/2")
        for document in [dict(edit, settings={"lift": 1}), dict(edit, format=app.MOUSE_EDIT)]:
            with self.assertRaises(ValueError):
                app.edited(document)
        _, target = app.edited(edit)
        app.apply(mouse, old, target, self.path, approve=lambda _: True)
        recovery = self.path.with_name("old-recovery.json")
        with self.assertRaises(ValueError):
            app.apply(mouse, old, None, recovery, restoring=True, restore_settings=True, approve=self.fail)
        with patch.dict(mouse.registers, {3: b"\x03"}), self.assertRaises(ValueError):
            app.apply(mouse, old, None, recovery, restoring=True, approve=self.fail)
        app.apply(mouse, old, None, recovery, restoring=True, approve=lambda _: True)
        self.assertEqual([p[2] for p in mouse.sent], [16, 16])
        self.assertEqual(app.capture(mouse, mouse.pid, 1)[0], source)

    def test_stages_written_before_default_and_settings_readback_detects_ignored_command(self):
        mouse = Mouse()
        source, _ = app.read_stable(mouse, mouse.pid, 1)
        edit = dict(format=app.MOUSE_EDIT, source=source, changes={}, settings={"default": 1}, dpi={"DPI1": [777, 888]})
        _, target = app.edited(edit)
        send = mouse.send

        def ignore_default(packet):
            if packet[2] == 2:
                mouse.sent.append(packet)
            else:
                send(packet)

        with patch.object(mouse, "send", ignore_default), self.assertRaisesRegex(ValueError, "Readback"):
            app.apply(mouse, source, target, self.path, approve=lambda _: True)
        self.assertEqual([packet[2] for packet in mouse.sent], [0xd1, 2])
        self.assertEqual(app.read_json(self.path), source)

    def test_confirmed_scope_must_include_both_profile_and_settings(self):
        mouse = Mouse()
        source, _ = app.read_stable(mouse, mouse.pid, 1)
        edit = dict(format=app.MOUSE_EDIT, source=source, changes={}, names={"profile": "Mouse"},
                    settings={"default": 3, "lift": 3, "snap": 1})
        _, target = app.edited(edit)
        seen = []
        with self.assertRaisesRegex(ValueError, "Cancelled"):
            app.apply(mouse, source, target, self.path, approve=seen.append)
        self.assertEqual(seen, ["SAVE 1B2E 1 PROFILE SETTINGS"])

        def change_after_review(phrase):
            mouse.registers[4] = b"\x00"
            return phrase == seen[0]

        with self.assertRaisesRegex(ValueError, "changed during"):
            app.apply(mouse, source, target, self.path.with_name("second.json"), approve=change_after_review)
        self.assertFalse(mouse.sent)

    def test_restore_rejects_mask_change_even_with_settings_permission(self):
        mouse = Mouse()
        source, _ = app.read_stable(mouse, mouse.pid, 1)
        mouse.registers[5] = b"\x0f"
        mouse.registers[2] = b"\x03"
        with self.assertRaisesRegex(ValueError, "read-only"):
            app.apply(mouse, source, None, self.path, restoring=True, restore_settings=True, approve=self.fail)
        self.assertFalse(self.path.exists())
        self.assertFalse(mouse.sent)

    def test_exclusive_vendor_collection_only(self):
        vendor = r"\\?\HID#VID_1B1C&PID_1B33&MI_01&Col02#unit"
        wrong = [vendor.replace("MI_01", "MI_00"), vendor.replace("1B33", "1B38"),
                 vendor.replace("1B1C", "1111"), vendor.replace("MI_01", "MI_011")]
        opens = []

        @contextmanager
        def handle(path, exclusive):
            opens.append((path, exclusive))
            yield path

        fake = Mock(handle=handle, inspect=Mock(return_value="synthetic-A"), paths=Mock(return_value=wrong + [vendor]))
        fake.transfer.side_effect = [None, bytes(65), None, b"\x01" + bytes(64)]
        with hid.open_keyboard("1B33", fake) as link:
            self.assertEqual(link.query(bytes(64)), bytes(64))
            with self.assertRaises(OSError):
                link.query(bytes(64))
        self.assertEqual(opens, [(vendor, False), (vendor, True)])
        for paths, ids in [([vendor, vendor], ["abc", "def"]), ([vendor], ["abc", "def"]), (wrong, [])]:
            fake.paths.return_value = paths
            fake.inspect.side_effect = ids
            with self.assertRaises(ValueError), hid.open_keyboard("1B33", fake):
                self.fail("Accepted missing, duplicate or swapped keyboard")

    def test_timeout_cancels_and_drains_before_releasing_buffer(self):
        op = Mock()
        win = Mock(ERROR_IO_PENDING=997, WAIT_OBJECT_0=0)
        win.ReadFile.return_value = op, 997
        win.WaitForSingleObject.return_value = 258
        with self.assertRaises(TimeoutError):
            hid.Windows.transfer(Mock(win=win), 123)
        op.cancel.assert_called_once()
        op.GetOverlappedResult.assert_called_once_with(True)

    def test_windows_descriptor_identity_shape_and_serial(self):
        windows = Mock()
        fields = dict(vid=0x1b1c, pid=0x1b33, page=0xffc2, size=65, serial="fake-1234")

        def attributes(_, target):
            target._obj.vid = fields["vid"]
            target._obj.pid = fields["pid"]
            return True

        def prepare(_, target):
            target._obj.value = 123
            return True

        def capabilities(_, target):
            target[0] = fields.get("usage", 1)
            target[1], target[2], target[3] = fields["page"], fields["size"], 65
            return 0x00110000

        def serial(_, target, __):
            target.value = fields["serial"]
            return True

        windows.attrs, windows.prepare = attributes, prepare
        windows.caps, windows.serial = capabilities, serial
        inspect = lambda: hid.Windows.inspect(windows, 1234, "1B33")
        self.assertEqual(inspect(), "fake-1234")
        self.assertIsNone(hid.Windows.inspect(windows, 1234, "1B33", usage_page=0xff42))
        with patch.dict(fields, page=0xff42):
            self.assertIsNone(inspect())
            self.assertEqual(hid.Windows.inspect(windows, 1234, "1B33", usage_page=0xff42, usage=1), "fake-1234")
            with patch.dict(fields, usage=2):
                self.assertIsNone(hid.Windows.inspect(windows, 1234, "1B33", usage_page=0xff42, usage=1))
        with patch.dict(fields, page=1):
            self.assertIsNone(inspect())
        for change in (dict(vid=0), dict(pid=0x1b11), dict(size=64), dict(serial="0000000"), dict(serial="")):
            with patch.dict(fields, change), self.assertRaises((ValueError, OSError)):
                inspect()


if __name__ == "__main__":
    unittest.main()
