# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline fixture tests. No user directories, hardware, service, or network."""

import binascii
import contextlib
import io
import json
import struct
import unittest
from pathlib import Path
from unittest.mock import patch

import migrate
from backup import Backup, MIB
from icue import MAX_EXPORT, inspect_export

SOURCE = Path(__file__).with_name("fixtures") / "desk.cueprofile"
XML = SOURCE.read_bytes()
LIGHT = "L1=board/keys"
KEY = "K1=board/g1"
SETTINGS = {
    "version": 1,
    "devices": {"board": {"name": "Board"}, "pump": {"control": False}},
    "lighting": {"enabled": True, "brightness": 67, "effect": {"kind": "rainbowWave"},
                 "zoneOverrides": {"pump": {"kind": "static", "colors": ["#FF0000"]}}},
    "screens": {}, "screen": {}, "groups": [], "general": {"fahrenheit": True},
    "cooling": {"activeProfileId": "balanced", "criticalCoolant": 52.0, "profiles": []},
    "scenes": [{"id": "old", "name": "Existing"}], "scene": {"id": "old", "at": 789},
}
KEYS = {"usual": {"board": {"g1": {"press": "mute"}}}, "scenes": {"old": {"board": {"g3": "nothing"}}}}
MAGIC = b"noCUE backup\n"
ABOUT = b'{"id":"0123456789abcdef0123456789abcdef","name":"Test"}'
PICT = struct.pack("<I", len(ABOUT)) + ABOUT + b"opaque test bytes"


def frame(tag, value):
    raw = value if isinstance(value, bytes) else json.dumps(value).encode()
    record = struct.pack("<4sQ", tag, len(raw)) + raw
    return record + struct.pack("<I", binascii.crc32(record))


def backup(settings=SETTINGS, keys=KEYS):
    content = MAGIC + frame(b"HEAD", {"version": 1, "program": "test"}) + frame(b"SETT", settings)
    if keys is not None:
        content += frame(b"KEYS", keys)
    return content + frame(b"PICT", PICT) + frame(b"DONE", b"")


def unpack_backup(raw):
    """Independent reader for the wire format in crates/user/src/backup/file.rs."""
    with io.BytesIO(raw) as stream:
        if stream.readline() != MAGIC:
            raise AssertionError("bad magic")
        values = {}
        while True:
            start = stream.read(12)
            tag, size = struct.unpack("<4sQ", start)
            data = stream.read(size)
            crc, = struct.unpack("<I", stream.read(4))
            if crc != binascii.crc32(start + data):
                raise AssertionError("bad CRC")
            if tag == b"DONE":
                if data or stream.read():
                    raise AssertionError("bad end")
                return values
            values[tag] = data if tag == b"PICT" else json.loads(data)


class ExportTests(unittest.TestCase):
    def test_real_cereal_layout_and_type_references(self):
        report, chunks = migrate.plan(XML)
        self.assertIsNone(chunks)
        self.assertEqual(report["profile"], "Blue desk")
        self.assertEqual(report["other_fields_skipped"], {"coolingModes": 1, "linkedProgramsPaths": 1})
        items = report["items"]
        self.assertEqual(items["L1"]["source"], ["Keyboard", "StandardRgb", "0"])
        self.assertEqual(items["L1"]["effect"], {"kind": "static", "colors": ["#0080FF"]})
        self.assertIn("mask", items["L1"]["notes"][0])
        self.assertEqual(items["L2"]["effect"]["kind"], "rainbowWave")
        self.assertEqual(items["K1"]["playback"], ["down F13", "wait 45 ms", "up F13"])
        self.assertEqual(items["K2"]["job"], {"combination": [{"key": 225}, {"key": 5}]})
        self.assertIn("skipped", items["K3"])
        self.assertNotIn("ignored.exe", str(report))

    def test_argb_alpha_and_opacity(self):
        raw = XML.replace(b"rgb(0 0.5 1)", b"#80ff0000").replace(b"<opacity>255", b"<opacity>128")
        self.assertEqual(inspect_export(raw)["items"]["L1"]["effect"]["colors"], ["#400000"])
        for color in (b"rgba(1 0 0 0.5)", b"#800000", b"#ff800000"):
            raw = XML.replace(b"rgb(0 0.5 1)", color)
            self.assertEqual(inspect_export(raw)["items"]["L1"]["effect"]["colors"], ["#800000"])

    def test_bad_or_conditional_light_is_reported(self):
        for bad in (XML.replace(b"rgb(0 0.5 1)", b"rgb(5 6 7)"),
                    XML.replace(b"StaticLighting", b"VideoLighting"),
                    XML.replace(b"enabled>true", b"enabled>false"),
                    XML.replace(b"startWithProfile>true", b"startWithProfile>false")):
            item = inspect_export(bad)["items"]["L1"]
            self.assertIn("skipped", item)
            self.assertNotIn("effect", item)

    def test_rejected_macro_is_never_partially_imported(self):
        for before, after in (
            (b"NoRepeat", b"RepeatConstantly"), (b"OnPress", b"Toggle"),
            (b"KeyRelease", b"KeyPress"), (b"KeyPress", b"KeyRelease"),
            (b"KeyRelease", b"Other"), (b"F13", b"LeftGui"), (b"F13", b"Enter"),
            (b"<delay>45", b"<delay>60001"), (b"useRandom>false", b"useRandom>true"),
            (b"DelayMacroActionEvent", b"MouseMacroActionEvent"),
            (b"<actionSoundPath/>", b"<actionSoundPath>x</actionSoundPath>"),
            (b'<attachedActions size="dynamic"/>', b"<attachedActions><value0/></attachedActions>"),
            (b"<events ", b"<programPath>x</programPath><events "),
            (b"<sub>KeyRelease", b"<sub>KeyRelease</sub><sub>KeyRelease"),
            (b"StandardLayer", b"FnLayer"), (b"polymorphic_id>7<", b"polymorphic_id>17<"),
        ):
            with self.subTest(before=before, after=after):
                raw = XML.replace(before, after)
                item = inspect_export(raw)["items"]["K1"]
                self.assertIn("skipped", item)
                self.assertNotIn("job", item)
                with self.assertRaises(ValueError):
                    migrate.plan(raw, backup(), keys=[KEY])

    def test_macro_stays_within_event_and_delay_limits(self):
        # Replace just the delay record, adjusting the cereal sequence indices.
        start = XML.index(b"<events ")
        a = XML.index(b"<value1>", start)
        b = XML.index(b"<value2>", a)
        c = XML.index(b"</events>", b)
        for n, ms, accepted in ((5, 60000, True), (6, 60000, False), (254, 1, True), (255, 1, False)):
            with self.subTest(n=n, ms=ms):
                events = []
                for index in range(1, n + 1):
                    event = XML[a:b].replace(b"value1", f"value{index}".encode())
                    events.append(event.replace(b"<delay>45", f"<delay>{ms}".encode()))
                close = XML[b:c].replace(b"value2", f"value{n+1}".encode())
                raw = XML[:a] + b"".join(events) + close + XML[c:]
                self.assertEqual("job" in inspect_export(raw)["items"]["K1"], accepted)

    def test_gradient_approximation_and_palette_limit(self):
        def transitions(count):
            values = "".join(f"<value{i}><color>#ff0000{i:02x}</color></value{i}>" for i in range(count))
            start = XML.index(b"<value0>", XML.index(b"<transitions "))
            end = XML.index(b"</transitions>", start)
            raw = XML[:start] + values.encode() + XML[end:]
            return inspect_export(raw.replace(b"StaticLighting", b"GradientLighting"))["items"]["L1"]
        self.assertEqual(transitions(8)["effect"]["kind"], "colorCycle")
        self.assertEqual(transitions(8)["effect"]["colors"][-1], "#000007")
        self.assertIn("skipped", transitions(9))

    def test_hardware_defaults_and_non_profile_inputs(self):
        raw = XML.replace(b"ActionsProperty::Proxy", b"HardwareActionsProperty::Proxy")
        report = inspect_export(raw)
        self.assertNotIn("K1", report["items"])
        self.assertIn("HardwareActionsProperty", report["other_fields_skipped"])
        for raw in (b"", b"PK\x03\x04", b"<cereal/>", XML[:-25], XML.decode().encode("utf-16"),
                    b'<!DOCTYPE x [<!ENTITY z "a">]><x>&z;</x>', b"<x>" * 97 + b"</x>" * 97,
                    XML.replace(b"<profile>", b"<profile><isHardware>true</isHardware>"),
                    XML.replace(b"2147483657", b"2147483656"), b"x" * (MAX_EXPORT + 1)):
            with self.assertRaises(ValueError):
                inspect_export(raw)


class BackupTests(unittest.TestCase):
    def test_inactive_scene_and_preservation(self):
        original = backup()
        report, parts = migrate.plan(XML, original, lights=[LIGHT, "L2=*"], keys=[KEY])
        converted = b"".join(parts)
        data = unpack_backup(converted)
        self.assertEqual(list(data), [b"HEAD", b"SETT", b"KEYS", b"PICT"])
        self.assertEqual(data[b"HEAD"]["version"], 1)
        self.assertEqual(data[b"PICT"], PICT)
        scene = data[b"SETT"]["scenes"].pop()
        self.assertEqual(data[b"SETT"], SETTINGS)
        self.assertEqual(set(scene), {"name", "id", "lighting"})
        self.assertEqual(scene["id"], report["new_scene"]["id"])
        self.assertEqual(scene["lighting"]["brightness"], 67)
        self.assertEqual(scene["lighting"]["effect"]["kind"], "rainbowWave")
        zones = scene["lighting"]["zoneOverrides"]
        self.assertEqual(zones["pump"], SETTINGS["lighting"]["zoneOverrides"]["pump"])
        self.assertEqual(zones["board/keys"]["kind"], "static")
        self.assertEqual(zones["board/keys"]["colors"], ["#0080FF"])
        self.assertEqual(zones["board/keys"]["sensorId"], "cooler.coolant")
        self.assertEqual(set(report["review_items"]), {"K1", "L1", "L2"})
        jobs = data[b"KEYS"]["scenes"].pop(scene["id"])
        self.assertEqual(data[b"KEYS"], KEYS)
        self.assertEqual(jobs, {"board": {"g1": {"macro": {"play": "once", "steps": [
            {"down": {"key": 104}}, {"pause": 45}, {"up": {"key": 104}}]}}}})
        self.assertEqual(original, backup())
        with self.assertRaisesRegex(ValueError, "name"):
            migrate.plan(XML, converted, keys=[KEY])

    def test_independent_keys_and_lighting(self):
        _, parts = migrate.plan(XML, backup(), keys=[KEY])
        self.assertNotIn("lighting", unpack_backup(b"".join(parts))[b"SETT"]["scenes"][-1])
        _, parts = migrate.plan(XML, backup(), lights=[LIGHT])
        self.assertIn(frame(b"KEYS", KEYS), b"".join(parts))
        _, parts = migrate.plan(XML, backup(keys=None), lights=[LIGHT])
        self.assertNotIn(b"KEYS", unpack_backup(b"".join(parts)))
        with self.assertRaisesRegex(ValueError, "lacks key"):
            migrate.plan(XML, backup(keys=None), keys=[KEY])

    def test_explicit_safe_mappings_required(self):
        for args in ({"lights": ["K1=board"]}, {"keys": ["L1=board/g1"]}, {"lights": [LIGHT, LIGHT]},
                     {"keys": [KEY, "K2=board/g1"]}, {"keys": ["K3=board/g1"]}, {"keys": ["K1=board/left"]},
                     {"keys": ["K1=board/a"]}, {"lights": ["L1=board/"]}, {"lights": ["L1=a/b/c"]},
                     {"lights": ["L1=/"]}, {"keys": ["K1=/g3"]}, {"name": " " * 10, "keys": [KEY]}):
            with self.subTest(args=args), self.assertRaises(ValueError):
                migrate.plan(XML, backup(), **args)
        with self.assertRaises(ValueError):
            migrate.plan(XML, keys=[KEY])

    def test_capacity_limits(self):
        scenes = [{"id": str(i), "name": str(i)} for i in range(50)]
        zones = {str(i): {} for i in range(500)}
        buttons = {str(i): "nothing" for i in range(512)}
        for data in (backup({**SETTINGS, "scenes": scenes}),
                     backup({**SETTINGS, "lighting": {**SETTINGS["lighting"], "zoneOverrides": zones}}),
                     backup(keys={"usual": {"board": buttons}, "scenes": {}}),
                     backup({**SETTINGS, "extra": "x" * (MIB - 500)})):
            with self.assertRaises(ValueError):
                migrate.plan(XML, data, lights=[LIGHT], keys=[KEY])

    def test_detects_corruption(self):
        base = backup()
        head = frame(b"HEAD", {"version": 1, "program": "test"})
        for bad in (base[:-1], base[1:], base + b"x", base.replace(b"opaque", b"Opaque"),
                    base.replace(head, head + head), base.replace(head, frame(b"HEAD", {"version": 2})),
                    base.replace(head, frame(b"HEAD", b'{"version":1,"version":1}')),
                    base.replace(frame(b"PICT", PICT), frame(b"PICT", PICT[:-17])),
                    base.replace(frame(b"PICT", PICT), frame(b"PICT", PICT.replace(b"01", b"Z."))),
                    MAGIC + struct.pack("<4sQ", b"HEAD", 2**64 - 1) + b"xxxx",
                    backup({**SETTINGS, "version": 2}), backup(keys={"usual": []})):
            with self.assertRaises(ValueError):
                Backup.read(bad)

    def test_approval_bound_to_files_and_mapping(self):
        def code(raw=XML, data=backup(), name=None, mapping=KEY):
            return migrate.plan(raw, data, name=name, keys=[mapping])[0]["review_code"]

        self.assertEqual(code(), code())
        self.assertEqual(len({code(), code(XML + b" "), code(data=backup({**SETTINGS, "general": {}})),
                              code(name="Different"), code(mapping="K1=board/g2")}), 5)

    def test_cli_preview_then_approve_and_never_overwrite(self):
        args = ["test.cueprofile", "--base", "base.nocue", "--key", KEY]
        stdout = io.StringIO()
        with patch.object(migrate, "_read", side_effect=lambda path, limit: XML if path.suffix == ".cueprofile" else backup()), \
             patch.object(migrate, "_write_new") as write, contextlib.redirect_stdout(stdout), \
             contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(migrate.main(args), 0)
            code = json.loads(stdout.getvalue())["review_code"]
            args += ["--output", "result.nocue"]
            self.assertEqual(migrate.main(args), 1)
            self.assertEqual(migrate.main(args + ["--approve", "wrong"]), 1)
            write.assert_not_called()
            self.assertEqual(migrate.main(args + ["--approve", code]), 0)
            write.assert_called_once()
            self.assertEqual(write.call_args.args[0], Path("result.nocue"))
        with patch.object(Path, "open", side_effect=FileExistsError) as opened, patch.object(Path, "unlink") as remove:
            with self.assertRaises(FileExistsError):
                migrate._write_new(Path("already.nocue"), [])
            opened.assert_called_once_with("xb")
            remove.assert_not_called()


if __name__ == "__main__":
    unittest.main()
