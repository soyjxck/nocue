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
CURVES = (Path(__file__).resolve().parents[2] / "crates/engine/fixtures/icue/cooling/configurations").read_bytes()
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

    def test_reimport_skips_deleted_scene_keys_without_reusing_or_replacing_them(self):
        base = backup()
        for _ in range(2):
            report, parts = migrate.plan(XML, base, keys=[KEY])
            saved = unpack_backup(b"".join(parts))
            sid = report["new_scene"]["id"]
            saved[b"SETT"]["scenes"][-1]["name"] = "Renamed"
            with self.assertRaisesRegex(ValueError, "ID is already in use"):
                migrate.plan(XML, backup(saved[b"SETT"], saved[b"KEYS"]), lights=[LIGHT])
            base = backup(keys=saved[b"KEYS"])  # Scene deleted, assignments retained.
            light, parts = migrate.plan(XML, base, lights=[LIGHT])
            fresh = light["new_scene"]["id"]
            self.assertNotEqual(fresh, sid)
            self.assertNotIn(fresh, saved[b"KEYS"]["scenes"])
            stale = backup({**SETTINGS, "scene": {"id": sid}}, saved[b"KEYS"])
            self.assertEqual(migrate.plan(XML, stale, lights=[LIGHT])[0]["new_scene"]["id"], fresh)
            self.assertEqual(unpack_backup(b"".join(parts))[b"KEYS"], saved[b"KEYS"])
            keys, parts = migrate.plan(XML, base, keys=["K1=board/g2"])
            self.assertEqual(keys["new_scene"]["id"], fresh)
            restored = unpack_backup(b"".join(parts))[b"KEYS"]
            self.assertIn("g2", restored["scenes"].pop(fresh)["board"])
            self.assertEqual(restored, saved[b"KEYS"])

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


def with_mouse():
    # DPI settings live beside the software profile. Its DPIProperty may only contain a link.
    stages = b"""<dpiModes><value0><key>Example mouse</key><value><ptr_wrapper><data>
        <name>Game</name><settings>
        <value0><key>Dpi1</key><value><ptr_wrapper><data>
            <enabled>true</enabled><independent>false</independent><dpiX>800</dpiX><dpiY>800</dpiY>
            <color>#ff008080</color></data></ptr_wrapper></value></value0>
        <value1><key>Dpi2</key><value><ptr_wrapper><data>
            <enabled>true</enabled><independent>true</independent><dpiX>1600</dpiX><dpiY>1800</dpiY>
            </data></ptr_wrapper></value></value1>
        <value2><key>SniperDpi</key><value><ptr_wrapper><data>
            <enabled>true</enabled><independent>false</independent><dpiX>400</dpiX><dpiY>400</dpiY>
            </data></ptr_wrapper></value></value2>
        </settings><defaultIndex>Dpi1</defaultIndex></data></ptr_wrapper></value></value0></dpiModes>"""
    snap = b"""<value1><key>Mouse</key><value><properties>
        <value0><polymorphic_id>2147483660</polymorphic_id>
        <polymorphic_name>AngleSnappingProperty</polymorphic_name>
        <ptr_wrapper><valid>1</valid><data><base/><enabled>false</enabled><value>5</value></data></ptr_wrapper>
        </value0></properties></value></value1>"""
    return XML.replace(b"\r\n", b"\n").replace(b"</profile>", b"</profile>" + stages).replace(
        b"</properties>\n    </profile>", snap + b"</properties>\n    </profile>")


def portable(scene, jobs=None):
    return json.dumps({"format": "noCUE scene", "version": 1, "scene": scene, "assignments": jobs or {}}).encode()


class MouseAndEffectTests(unittest.TestCase):
    def test_complete_stage_count_and_older_inline_modes(self):
        disabled = b"".join(
            (f"<value{i}><key>Dpi{i}</key><value><ptr_wrapper><data><enabled>false</enabled>"
             f"</data></ptr_wrapper></value></value{i}>").encode() for i in range(3, 6))
        raw = with_mouse().replace(b"</settings>", disabled + b"</settings>")
        items = inspect_export(raw)["items"]
        self.assertEqual(items["O10"]["values"], {"dpi.count": {"number": 2}})
        _, parts = migrate.plan(raw, backup(), options=["O10=mouse/dpi.count"])
        scene = unpack_backup(b"".join(parts))[b"SETT"]["scenes"][-1]
        self.assertEqual(scene["options"], {"mouse": {"dpi.count": {"number": 2}}})
        for tag in (b"dpiMode", b"dpiModeAdditional"):
            start = raw.index(b"<dpiModes>")
            end = raw.index(b"</dpiModes>") + len(b"</dpiModes>")
            data = raw[raw.index(b"<name>Game", start):raw.index(b"</defaultIndex>", start) + len(b"</defaultIndex>")]
            inline = raw[:start] + b"<" + tag + b">" + data + b"</" + tag + b">" + raw[end:]
            stages = inspect_export(inline)["items"]
            self.assertEqual(stages["O10"]["values"], items["O10"]["values"])
            self.assertEqual(stages["O1"]["source"], ["Mouse", tag.decode(), "Game"])
        gap = raw.replace(b"<enabled>true</enabled><independent>false", b"<enabled>false</enabled><independent>false", 1)
        self.assertIn("skipped", inspect_export(gap)["items"]["O10"])
        for bad in (with_mouse(), raw.replace(b"<dpiX>800", b"<dpiX>0"), raw.replace(b"Dpi5", b"Dpi4")):
            self.assertFalse(any("dpi.count" in v.get("values", {}) for v in inspect_export(bad)["items"].values()))

    def test_dimmed_rainbow_and_untriggered_ripple(self):
        for source, target in ((b"RainbowWave", "colorWave"), (b"Rainbow", "colorCycle"),
                               (b"SpiralRainbow", "spiral"), (b"RainbowChannel", "relay")):
            raw = XML.replace(b"RainbowWave", source).replace(
                b"<speed>3</speed>", b"<speed>3</speed><brightness>5</brightness><opacity>128</opacity>")
            item = inspect_export(raw)["items"]["L2"]
            self.assertEqual(item["effect"]["kind"], target)
            self.assertEqual(item["effect"]["colors"], ["#400000", "#404000", "#004000", "#004040", "#000040", "#400040"])
            self.assertIn("against black", item["notes"][0])
        ripple = XML.replace(b"StaticLighting", b"RippleLighting")
        self.assertEqual(inspect_export(ripple)["items"]["L1"]["effect"]["kind"], "ripple")
        triggered = ripple.replace(b"<executionHints>", b"<executionHints><startOnKeyPress>true</startOnKeyPress>")
        self.assertIn("skipped", inspect_export(triggered)["items"]["L1"])

    def test_sharing_only_resolves_validated_software_lights_of_the_same_type(self):
        layer = (b"<value2><polymorphic_id>2</polymorphic_id><ptr_wrapper><id>1</id></ptr_wrapper></value2>")
        raw = XML.replace(b"</layers>", layer + b"</layers>")
        items = inspect_export(raw)["items"]
        self.assertEqual(items["L3"]["name"], "Sky")
        self.assertEqual(items["L3"]["effect"], items["L1"]["effect"])
        self.assertIn("Reused", items["L3"]["notes"][-1])
        self.assertEqual(items["L3"]["first_leds"], ["A", "B"])
        for bad in (layer.replace(b">1<", b">2<"), layer.replace(b">1<", b">5<"), layer.replace(b">1<", b">0<"),
                    layer.replace(b">2<", b">3<"), layer.replace(b"</ptr_wrapper>", b"<data/></ptr_wrapper>")):
            self.assertIn("skipped", inspect_export(XML.replace(b"</layers>", bad + b"</layers>"))["items"]["L3"])
        for bad in (raw.replace(b"<enabled>true", b"<enabled>false"), raw.replace(b"2147483653</id>", b"2147483649</id>")):
            self.assertIn("skipped", inspect_export(bad)["items"]["L3"])
        # An effect shared across two different layers must keep each layer's own LED mask and triggers.
        start = XML.rindex(b"<lighting>")
        end = XML.rindex(b"</lighting>")
        effect = b"<lighting><polymorphic_id>3</polymorphic_id><ptr_wrapper><id>2</id></ptr_wrapper>"
        raw = XML[:start] + effect + XML[end:]
        items = inspect_export(raw)["items"]
        self.assertEqual(items["L2"]["name"], "Wave")
        self.assertEqual(items["L2"]["effect"], items["L1"]["effect"])
        self.assertNotIn("first_leds", items["L2"])
        bad = raw.replace(b"<name>Wave</name><enabled>true", b"<name>Wave</name><enabled>false")
        self.assertIn("skipped", inspect_export(bad)["items"]["L2"])

    def test_explicit_dpi_stage_axis_and_choice_types(self):
        mapping = ["O1=mouse/dpi.1", "O2=mouse/dpi.2", "O3=mouse/dpi.y.2", "O4=mouse/dpi.sniper",
                   "O5=mouse/dpi.separate", "O6=mouse/dpi.step", "O7=mouse/snap"]
        report, chunks = migrate.plan(with_mouse(), backup(), options=mapping)
        self.assertEqual(report["counts"]["available_options"], 7)
        self.assertEqual(report["items"]["O1"]["source"], ["Mouse", "Example mouse", "Game"])
        self.assertIn("Indicator", report["items"]["O1"]["notes"][0])
        data = unpack_backup(b"".join(chunks))
        scene = data[b"SETT"]["scenes"].pop()
        self.assertEqual(data[b"SETT"], SETTINGS)
        self.assertEqual(data[b"KEYS"], KEYS)
        self.assertEqual(set(scene), {"name", "id", "options"})
        self.assertEqual(scene["options"], {"mouse": {
            "dpi.1": {"number": 800}, "dpi.2": {"number": 1600}, "dpi.y.2": {"number": 1800},
            "dpi.sniper": {"number": 400}, "dpi.separate": {"switch": True}, "dpi.step": {"choice": "1"},
            "snap": {"switch": False},
        }})
        _, chunks = migrate.plan(with_mouse(), backup(), options=["O1=a/dpi1", "O4=a/dpi0", "O6=a/stage"])
        scene = unpack_backup(b"".join(chunks))[b"SETT"]["scenes"][-1]
        self.assertEqual(scene["options"], {"a": {"dpi1": {"number": 800}, "dpi0": {"number": 400},
                                                   "stage": {"number": 1}}})

    def test_dpi_rejects_bad_numbers_duplicates_wrong_option_and_command_targets(self):
        for before, after in ((b"<dpiX>800", b"<dpiX>33001"), (b"<dpiY>800", b"<dpiY>600"),
                              (b"<dpiX>800", b"<dpiX>-200"), (b"<dpiY>800", b"<dpiY>800</dpiY><dpiY>800"),
                              (b"enabled>true", b"enabled>false"), (b"<key>Dpi2", b"<key>Dpi1")):
            raw = with_mouse().replace(before, after)
            report, _ = migrate.plan(raw)
            self.assertIn("skipped", report["items"]["O1"])
            with self.assertRaises(ValueError):
                migrate.plan(raw, backup(), options=["O1=mouse/dpi1"])
        for wrong in ("mouse/dpi.step", "mouse/dpi2", "mouse/command", "mouse/polling", "*/dpi1", "/dpi1"):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                migrate.plan(with_mouse(), backup(), options=["O1=" + wrong])
        with self.assertRaises(ValueError):
            migrate.plan(with_mouse(), backup(), options=["O1=mouse/dpi1"] * 2)

    def test_real_effect_parameter_shapes_and_rainbow_palette(self):
        def layer(kind, params):
            raw = XML.replace(b"RainbowWaveLighting", kind).replace(b"<speed>3</speed>", params)
            return inspect_export(raw)["items"]["L2"]
        colors = ["#FF0000", "#0000FF"]
        self.assertEqual(layer(b"RainbowLighting", b"")["effect"]["colors"],
                         ["#FF0000", "#FFFF00", "#00FF00", "#00FFFF", "#0000FF", "#FF00FF"])
        blink = layer(b"BlinkLighting", b"<color1>#ffff0000</color1><color2>rgb(0 0 1)</color2>")
        self.assertEqual(blink["effect"]["kind"], "breathing")
        self.assertEqual(blink["effect"]["colors"], colors)
        packed = b"<isRandom>false</isRandom><colors><first>16711680</first><second>255</second></colors>"
        self.assertEqual(layer(b"WaterColorLighting", packed)["effect"]["colors"], colors)
        self.assertIn("skipped", layer(b"WaterColorLighting", packed.replace(b"16711680", b"16777216")))
        for source, kind in ((b"SingleColorVisorLighting", "visor"), (b"SingleColorPulseLighting", "breathing")):
            self.assertEqual(layer(source, b"")["effect"]["kind"], kind)
        self.assertIn("skipped", layer(b"ColorPulseLighting", b"<color>#bad</color>"))
        self.assertIn("skipped", layer(b"BlinkLighting", b"<color1>#ffffff</color1>"))

    def test_media_keys_and_unknown_action_nodes(self):
        raw = XML.replace(b"F13", b"VolumeUp")
        _, chunks = migrate.plan(raw, backup(), keys=[KEY])
        data = unpack_backup(b"".join(chunks))
        sid = data[b"SETT"]["scenes"][-1]["id"]
        self.assertEqual(data[b"KEYS"]["scenes"][sid]["board"]["g1"]["macro"]["steps"],
                         [{"down": "volumeUp"}, {"pause": 45}, {"up": "volumeUp"}])
        for before, after in ((b"<base/><keys", b"<base><programPath>bad</programPath></base><keys"),
                              (b"Interrupt", b"Finish"), (b"F13", b"KeypadEnter"),
                              (b"<actionSoundPath/>", b"<actionSoundPath><value0>bad</value0></actionSoundPath>")):
            self.assertIn("skipped", inspect_export(XML.replace(before, after))["items"]["K1"])

    def test_button_hints_and_legacy_controls_never_auto_assign(self):
        for trigger, expected in (("G18", "g18"), ("MouseG12", "side12"), ("G19", None), ("A", None)):
            raw = XML.replace(b"<key>G1</key>", f"<key>{trigger}</key>".encode())
            report, chunks = migrate.plan(raw, backup())
            self.assertEqual(report["items"]["K1"].get("suggested_button"), expected)
            self.assertIsNone(chunks)
        for target in ("g18", "m3", "mr", "side12", "beside.dial", "s6", "eq.press"):
            migrate.plan(XML, backup(), keys=[f"K1=dev/{target}"])
        for target in ("g19", "g0", "m4", "s7", "left", "right"):
            with self.assertRaises(ValueError):
                migrate.plan(XML, backup(), keys=[f"K1=dev/{target}"])

    def test_ambiguous_xml_is_not_silently_accepted(self):
        for raw in (XML.replace(b"<profile>", b"<profile><name>Extra</name>"),
                    XML.replace(b"<profile>", b"<profile><isHardware>false</isHardware><isHardware>true</isHardware>"),
                    XML.replace(b"<polymorphic_id>2<", b"<polymorphic_id>2</polymorphic_id><polymorphic_id>2<")):
            with self.assertRaises(ValueError):
                inspect_export(raw)
        raw = XML.replace(b"<enabled>true", b"<enabled>true</enabled><enabled>false")
        self.assertIn("skipped", inspect_export(raw)["items"]["L1"])


class PortableTests(unittest.TestCase):
    def test_direct_xml_export_and_reimport_matches_actual_scene(self):
        selected = {"lights": ["L2=*", LIGHT], "keys": [KEY, "K2=board/g2"], "options": ["O1=mouse/dpi1"]}
        exported, chunks = migrate.plan(with_mouse(), **selected, portable=True)
        raw = b"".join(chunks)
        self.assertNotIn(b"ignored.exe", raw)
        self.assertNotIn(b"LaunchAction", raw)
        self.assertNotIn("id", json.loads(raw)["scene"])
        self.assertEqual(exported["new_scene"]["selected"], False)
        just_lights, chunks = migrate.plan(raw, backup(), use_targets=True)
        self.assertEqual(unpack_backup(b"".join(chunks))[b"KEYS"], KEYS)
        self.assertEqual(just_lights["unmapped"], ["K1", "K2"])
        all_items, chunks = migrate.plan(raw, backup(), use_targets=True, include_keys=True)
        restored = unpack_backup(b"".join(chunks))
        scene = restored[b"SETT"]["scenes"].pop()
        sid = scene.pop("id")
        self.assertEqual(restored[b"SETT"], SETTINGS)
        self.assertEqual(scene, json.loads(raw)["scene"])
        self.assertEqual(restored[b"KEYS"]["scenes"].pop(sid), json.loads(raw)["assignments"])
        self.assertEqual(restored[b"KEYS"], KEYS)
        self.assertNotEqual(all_items["review_code"], just_lights["review_code"])
        self.assertEqual(all_items["unmapped"], [])
        _, chunks = migrate.plan(raw, backup(), lights=["L2=other"], keys=["K1=new/g2"])
        manual = unpack_backup(b"".join(chunks))[b"SETT"]["scenes"][-1]
        self.assertEqual(manual["lighting"]["brightness"], 67)
        self.assertEqual(manual["lighting"]["zoneOverrides"]["other"]["colors"], ["#0080FF"])
        self.assertIn("pump", manual["lighting"]["zoneOverrides"])
        self.assertNotIn("options", manual)
        with self.assertRaisesRegex(ValueError, "default effect"):
            migrate.plan(XML, lights=[LIGHT], portable=True)

    def test_list_export_and_preserve_private_base(self):
        scene = {"name": "Portable", "id": "game", "lighting": SETTINGS["lighting"], "cues": [{"front": "private.exe"}],
                 "profileId": "cool", "screen": {"mediaId": "private"}, "options": {
                     "mouse": {"dpi.2": {"number": 900}, "polling": {"choice": "1000"}}}}
        assignments = {"board": {"g1": {"press": "mute"}, "g2": {"open": "https://private.example"},
                                 "g3": {"text": "sensitive"}, "g4": {"macro": {"play": "once", "steps": [
                                     {"press": {"key": 4}}, {"text": "never export a partial macro"}]}}}}
        base = backup({**SETTINGS, "scenes": [*SETTINGS["scenes"], scene]},
                      {**KEYS, "scenes": {**KEYS["scenes"], "game": assignments}})
        report, chunks = migrate.export_scene(base)
        self.assertIsNone(chunks)
        self.assertEqual(report["scenes"][-1], {"id": "game", "name": "Portable"})
        self.assertNotIn("sensitive", str(report))
        excluded, chunks = migrate.export_scene(base, "game")
        self.assertEqual(json.loads(b"".join(chunks))["assignments"], {})
        report, chunks = migrate.export_scene(base, "game", include_keys=True)
        raw = b"".join(chunks)
        self.assertNotEqual(report["review_code"], excluded["review_code"])
        self.assertGreaterEqual(report["counts"]["other_omissions"], 7)
        for secret in (b"private", b"sensitive", b"partial macro", b"opaque test"):
            self.assertNotIn(secret, raw + json.dumps(report).encode())
        self.assertNotIn(b"polling", raw)
        self.assertEqual({row["target"] for row in report["omitted_targets"]},
                         {"mouse/polling", "board/g2", "board/g3", "board/g4"})
        result = json.loads(raw)
        self.assertEqual(result["assignments"], {"board": {"g1": {"press": "mute"}}})
        self.assertEqual(result["scene"]["options"], {"mouse": {"dpi.2": {"number": 900}}})
        self.assertEqual(set(result["scene"]), {"name", "lighting", "options"})
        self.assertEqual(result["scene"]["lighting"]["brightness"], 67)
        with self.assertRaises(ValueError):
            migrate.export_scene(base, "missing")
        imported, chunks = migrate.plan(raw, base, name="Copy", use_targets=True, include_keys=True)
        self.assertEqual(imported["base_targets"]["existing_open_jobs"], 1)
        self.assertIn("programs", imported["base_warning"])
        restored = unpack_backup(b"".join(chunks))
        self.assertEqual(restored[b"KEYS"]["scenes"]["game"], assignments)
        self.assertEqual(restored[b"SETT"]["scenes"][1], scene)

    def test_untrusted_portable_jobs_are_validated_even_when_unmapped(self):
        scene = {"name": "One", "lighting": SETTINGS["lighting"]}
        down = {"down": {"key": 4}}
        up = {"up": {"key": 4}}
        bad = [{"open": "app.exe"}, {"text": "private"}, {"profile": "id"}, {"press": {"key": True}},
               {"press": {"key": 227}}, {"press": {"key": 40}}, {"combination": ["mute", "mute"]},
               {"macro": {"play": "whileHeld", "steps": [{"press": "mute"}]}},
               {"macro": {"play": "once", "steps": [down, up], "command": "bad"}}]
        for steps in ([down], [up], [down, down, up], [down, {"text": "bad"}, up],
                      [down, {"pause": True}, up], [down, {"pause": 60001}, up], [down, {"press": {"key": 4}}, up],
                      [down, *[{"pause": 60000}] * 6, up], [{"press": "mute"}] * 257):
            bad.append({"macro": {"play": "once", "steps": steps}})
        for job in bad:
            with self.subTest(job=str(job)[:90]), self.assertRaises(ValueError):
                migrate.plan(portable(scene, {"board": {"g1": job}}), backup(), lights=["L1=*"])
        for target in ("left", "a", "side13", "../g1"):
            with self.assertRaises(ValueError):
                migrate.plan(portable(scene, {"board": {target: {"press": "mute"}}}))

    def test_closed_portable_schema(self):
        scene = {"name": "One", "lighting": SETTINGS["lighting"]}
        raw = portable(scene)
        for bad in (raw.replace(b'"version": 1', b'"version": true'), raw.replace(b'"version": 1', b'"version": 2'),
                    raw.replace(b'"version": 1', b'"version": 1, "version": 1'), raw.replace(b'"One"', b'"\\ud800"'),
                    raw.replace(b'"rainbowWave"', b'[]'), raw.replace(b'"rainbowWave"', b'"unknown"'),
                    raw.replace(b'"brightness": 67', b'"brightness": false'), raw.replace(b'#FF0000', b'#GG0000'),
                    raw.replace(b'"kind": "rainbowWave"', b'"kind": "off", "low": NaN'),
                    raw.replace(b'"kind": "rainbowWave"', b'"kind": "off", "command": "bad"'),
                    raw.replace(b'"pump":', b'"a/b/c":'), raw + b" " * (2 * MIB)):
            with self.subTest(raw=bad[:90]), self.assertRaises(ValueError):
                migrate.plan(bad)
        for extra in ({"cues": []}, {"profileId": "foo"}, {"id": "old"}, {"screens": {}}, {"name": "bad\nname"},
                      {"options": {"mouse": {"command": {"number": 900}}}},
                      {"options": {"mouse": {"dpi.step": {"number": 1}}}},
                      {"options": {"mouse": {"snap": {"switch": 1}}}},
                      {"options": {"mouse": {"dpi.1": {"number": -2}}}}):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                migrate.plan(portable({**scene, **extra}))

    def test_round_trip_all_engine_effects_and_safe_job_variants(self):
        from backup import EFFECTS
        zones = {kind: {"kind": kind, "colors": ["#FF00AA", "#00FF00"], "reverse": True,
                        "speed": 77, "sensorId": "sensor.one", "low": 25.5, "high": 60.0} for kind in EFFECTS}
        scene = {"name": "Copy", "lighting": {**SETTINGS["lighting"], "zoneOverrides": zones, "enabled": False}}
        jobs = {"board": {"g1": "nothing", "g2": "usual", "g3": {"macro": {"play": "once", "steps": [
            {"press": "playPause"}, {"combination": [{"key": 225}, {"key": 5}]}]}}}}
        report, chunks = migrate.plan(portable(scene, jobs), backup(), use_targets=True, include_keys=True)
        saved = b"".join(chunks)
        _, parts = migrate.export_scene(saved, report["new_scene"]["id"], include_keys=True)
        doc = json.loads(b"".join(parts))
        self.assertEqual(doc["scene"]["lighting"]["zoneOverrides"], zones)
        self.assertFalse(doc["scene"]["lighting"]["enabled"])
        self.assertEqual(doc["assignments"], jobs)


def cooling_backup(*profiles):
    return backup({**SETTINGS, "cooling": {**SETTINGS["cooling"], "profiles": profiles}})


RPM = {"id": "mine", "name": "Renamed", "fans": {"kind": "rpm", "targetRpm": 900, "fixedPercent": 100,
       "sensorId": "cooler.coolant", "points": []}, "pump": {"kind": "fixed", "fixedPercent": 100}}


class CoolingTests(unittest.TestCase):
    def test_joiners_in_profile_and_scene_names_round_trip_but_ids_stay_strict(self):
        for name in ("Work 👨\u200d💻", "خانه\u200cام"):
            base = cooling_backup({**RPM, "name": name})
            report, parts = migrate.plan(XML, base, name=name, lights=[LIGHT])
            self.assertEqual(report["base_targets"]["cooling_profiles"]["mine"]["name"], name)
            saved = b"".join(parts)
            self.assertEqual(migrate.export_scene(saved)[0]["scenes"][-1]["name"], name)
            _, portable_parts = migrate.export_scene(saved, report["new_scene"]["id"])
            imported, _ = migrate.plan(b"".join(portable_parts), base, use_targets=True)
            self.assertEqual(imported["new_scene"]["name"], name)
            with self.assertRaises(ValueError):
                migrate.plan(XML, cooling_backup({**RPM, "id": name}))
        for invalid in ("bad\nline", "bad\u2028line", "bad\u2029line", "bad\ud800name", "x" * 61):
            with self.assertRaises(ValueError):
                migrate.plan(XML, backup(), name=invalid, lights=[LIGHT])
            with self.assertRaises(ValueError):
                migrate.plan(XML, cooling_backup({**RPM, "name": invalid}))

    def test_reusing_a_migration_preserves_all_cooling_matches(self):
        base = cooling_backup(RPM)
        expected = []
        for name, match in (("Desk", True), ("Game", True), ("Lights", False)):
            options = {"curves": CURVES, "cooling_link": "C4=mine"} if match else {"lights": [LIGHT]}
            report, parts = migrate.plan(XML, base, name=name, **options)
            base = b"".join(parts)
            if match:
                expected.append(report["new_scene"]["id"])
            self.assertEqual(unpack_backup(base)[b"HEAD"]["matchedCooling"], expected)

    def test_invalid_previous_cooling_matches_are_rejected(self):
        head = frame(b"HEAD", {"version": 1, "program": "test"})
        for invalid in (None, "old", {}, ["missing"], ["old", "old"], [[]]):
            bad = frame(b"HEAD", {"version": 1, "matchedCooling": invalid})
            with self.assertRaisesRegex(ValueError, "matched cooling"):
                Backup.read(backup().replace(head, bad))

    def test_rust_importer_fixture_software_only(self):
        report, parts = migrate.plan(XML, cooling_backup(RPM), curves=CURVES)
        self.assertIsNone(parts)
        result = report["cooling_sources"]
        self.assertNotIn("MADEUP000001", str(result))
        self.assertEqual(result["presets_skipped"], 1)
        items = result["items"]
        self.assertEqual([i["name"] for i in items.values()],
                         ["Evening", "Rendering & export", "Steady", "Old fans", "Games", "Drives", "Case"])
        self.assertEqual(items["C1"]["fans"]["sensorId"], "cooler.coolant")
        self.assertEqual(items["C2"]["fans"]["sensorId"], "cpu.temperature")
        self.assertEqual(items["C3"]["fans"], {"kind": "fixed", "fixedPercent": 55})
        self.assertEqual(items["C4"]["fans"], {"kind": "rpm", "targetRpm": 900})
        self.assertEqual(items["C4"]["matching_profile_ids"], ["mine"])
        self.assertEqual(items["C5"]["fans"], {"kind": "curve", "sensorId": "gpu.temperature", "points": [
            {"temperature": 40, "percent": 30}, {"temperature": 80, "percent": 95}]})
        self.assertEqual(items["C5"]["pump"]["points"],
                         [{"temperature": 30, "percent": 50}, {"temperature": 45, "percent": 100}])
        self.assertIn("sensor", items["C6"]["skipped"])
        self.assertIn("substitutes coolant", items["C7"]["notes"][0])
        probe = CURVES.replace(b"pid&lt;3122", b"pid&lt;3100").replace(b"sensindex&lt;0", b"sensindex&lt;1")
        report, _ = migrate.plan(XML, backup(), curves=probe)
        self.assertEqual(report["cooling_sources"]["items"]["C1"]["fans"]["sensorId"], "cooler.probe")

    def test_matching_only_changes_inactive_scene(self):
        base = cooling_backup(RPM)
        report, chunks = migrate.plan(XML, base, curves=CURVES, cooling_link="C4=mine")
        self.assertIn("RPM", str(report["warnings"]))
        self.assertEqual(report["new_scene"]["cooling"]["matched_curve"], "C4")
        restored = unpack_backup(b"".join(chunks))
        self.assertEqual(restored[b"HEAD"]["matchedCooling"], [report["new_scene"]["id"]])
        scene = restored[b"SETT"]["scenes"].pop()
        self.assertEqual(scene, {"id": report["new_scene"]["id"], "name": "Blue desk", "profileId": "mine"})
        self.assertEqual(restored[b"SETT"], unpack_backup(base)[b"SETT"])
        self.assertEqual(restored[b"KEYS"], KEYS)
        self.assertEqual(restored[b"PICT"], PICT)
        self.assertIsNone(migrate.export_scene(b"".join(chunks), scene["id"])[1])
        for name in ("quiet", "balanced", "performance", "max", "mine"):
            _, chunks = migrate.plan(XML, base, cooling_link=name, lights=[LIGHT])
            self.assertNotIn("matchedCooling", unpack_backup(b"".join(chunks))[b"HEAD"])
            self.assertEqual(unpack_backup(b"".join(chunks))[b"SETT"]["scenes"][-1]["profileId"], name)

    def test_rpm_bounds_and_corrupt_curve_do_not_fall_back_to_a_different_mode(self):
        for value in ("299", "300", "6000", "6001", "300.0", "1e4", "0", "NaN", "-1", "9" * 10000):
            curves = CURVES.replace(b"<fixedRpm>900", b"<fixedRpm>" + value.encode())
            report, _ = migrate.plan(XML, backup(), curves=curves)
            item = report["cooling_sources"]["items"]["C4"]
            if value in ("300", "6000"):
                self.assertEqual(item["fans"]["targetRpm"], int(value))
            else:
                self.assertIn("300 and 6000", item["skipped"])
                self.assertNotIn("fans", item)
        for before, after, key in ((b"FixedRpm", b"Other", "C4"), (b"55</fixedPercents>", b"101</fixedPercents>", "C3"),
                                   (b"47</rpmPercents>", b"NaN</rpmPercents>", "C1"),
                                   (b"</sensorValue>", b"</sensorValue><sensorValue>0</sensorValue>", "C1")):
            report, _ = migrate.plan(XML, backup(), curves=CURVES.replace(before, after))
            self.assertIn("skipped", report["cooling_sources"]["items"][key])
        for bad in (XML, CURVES[:-20], b'<!DOCTYPE cereal><cereal/>', b" " * 16_000_001,
                    CURVES.replace(b"<isHardware>false", b"<isHardware>true")):
            with self.assertRaises(ValueError):
                migrate.plan(XML, backup(), curves=bad)

    def test_duplicate_matches_are_explicit_and_unfamiliar_version_warns(self):
        curves = CURVES.replace(b">503<", b">504<")
        base = cooling_backup(RPM, {**RPM, "id": "copy"})
        report, parts = migrate.plan(XML, base, curves=curves)
        self.assertIsNone(parts)
        self.assertEqual(report["cooling_sources"]["items"]["C4"]["matching_profile_ids"], ["mine", "copy"])
        selected, parts = migrate.plan(XML, base, curves=curves, cooling_link="C4=copy")
        self.assertIn("Unfamiliar", str(selected["warnings"]))
        self.assertEqual(unpack_backup(b"".join(parts))[b"SETT"]["scenes"][-1]["profileId"], "copy")
        changed, _ = migrate.plan(XML, base, curves=curves, cooling_link="C4=mine")
        self.assertNotEqual(changed["review_code"], selected["review_code"])

    def test_normalized_fan_and_pump_curves_must_both_match(self):
        def curve(points):
            return {"kind": "curve", "sensorId": "gpu.temperature",
                    "points": [{"temperature": t, "percent": p} for t, p in points]}

        game = {"name": "My copy", "id": "gpu", "fans": curve([(40, 30), (80, 95)]),
                "pump": curve([(30, 50), (45, 100)])}
        base = cooling_backup(game, {**game, "id": "off", "pump": {"fixedPercent": 100}})
        report, _ = migrate.plan(XML, base, curves=CURVES, cooling_link="C5=gpu")
        self.assertEqual(report["cooling_sources"]["items"]["C5"]["matching_profile_ids"], ["gpu"])
        self.assertIn("Pump points adjusted", str(report["warnings"]))
        with self.assertRaises(ValueError):
            migrate.plan(XML, base, curves=CURVES, cooling_link="C5=off")

    def test_curves_shortened_by_fastest_speed_at_the_lowest_temperature(self):
        points = "".join(f"<p><sensorValue>{i}</sensorValue><rpmPercents>{i}.5</rpmPercents></p>"
                         for i in reversed(range(32)))
        start = CURVES.index(b"<customModePoints")
        end = CURVES.index(b"</customModePoints>", start)
        raw = CURVES[:start] + b"<customModePoints>" + points.encode() + CURVES[end:]
        report, _ = migrate.plan(XML, backup(), curves=raw)
        item = report["cooling_sources"]["items"]["C1"]
        self.assertEqual(item["fans"]["points"], [{"temperature": t, "percent": t + 2} for t in range(0, 32, 2)])
        self.assertIn("Fan points adjusted", str(item["notes"]))

    def test_names_cannot_hide_different_rules_or_overrides(self):
        for changes in ({"pump": {"fixedPercent": 95}}, {"pump": RPM["fans"]}, {"fans": {"kind": "rpm"}},
                        {"fans": {"kind": "rpm", "targetRpm": 901}}, {"fans": {"kind": "rpm", "targetRpm": True}},
                        {"groups": {"radiator": {}}}, {"overrides": {"case/1": {}}}, {"fanOverrides": {"1": {}}}):
            base = cooling_backup({**RPM, **changes, "name": "Old fans"})
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                migrate.plan(XML, base, curves=CURVES, cooling_link="C4=mine")
        for link in ("C4=missing", "mine", "C4=balanced", "C6=mine", "C1=mine", "C4=Mine"):
            with self.subTest(link=link), self.assertRaises(ValueError):
                migrate.plan(XML, cooling_backup(RPM), curves=CURVES, cooling_link=link)
        for base in (cooling_backup(RPM, {**RPM, "id": "Mine"}), cooling_backup({**RPM, "id": "QUIET"})):
            with self.assertRaises(ValueError):
                migrate.plan(XML, base, cooling_link="quiet")

    def test_portable_scene_never_carries_or_implicitly_selects_cooling(self):
        with self.assertRaises(ValueError):
            migrate.plan(XML, lights=["L1=*"], portable=True, cooling_link="quiet")
        _, chunks = migrate.plan(XML, backup(), cooling_link="max", lights=["L1=*"])
        backup_raw = b"".join(chunks)
        sid = unpack_backup(backup_raw)[b"SETT"]["scenes"][-1]["id"]
        report, chunks = migrate.export_scene(backup_raw, sid)
        self.assertIn("profileId", report["other_fields_skipped"])
        raw = b"".join(chunks)
        self.assertNotIn(b"profileId", raw)
        _, chunks = migrate.plan(raw, backup(), use_targets=True)
        self.assertNotIn("profileId", unpack_backup(b"".join(chunks))[b"SETT"]["scenes"][-1])


class BatchAndCliTests(unittest.TestCase):
    def setUp(self):
        self.files = {"first.cueprofile": XML, "second.cueprofile": with_mouse(), "base.nocue": backup()}

    def invoke(self, args, success=True):
        stdout, stderr = io.StringIO(), io.StringIO()

        def write(path, chunks):
            self.assertNotIn(path.name, self.files)
            self.files[path.name] = b"".join(chunks)

        with patch.object(migrate, "_read", side_effect=lambda path, limit: self.files[path.name]), \
             patch.object(migrate, "_write_new", side_effect=write) as output, \
             contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            status = migrate.main(args)
        self.assertEqual(status, 0 if success else 1, stderr.getvalue())
        if not success:
            output.assert_not_called()
            self.assertIn("Migration failed", stderr.getvalue())
            return None
        self.assertEqual(output.call_count, int("--output" in args))
        return json.loads(stdout.getvalue())

    def approve(self, args, filename):
        before = self.invoke(args)
        code = before["review_code"]
        after = self.invoke([*args, "--output", filename, "--approve", code])
        self.assertEqual(after.pop("saved"), filename)
        self.assertEqual(before, after)
        return before

    def test_batch_preserves_order_and_approval_covers_every_source(self):
        args = ["first.cueprofile", "second.cueprofile", "--base", "base.nocue"]
        preview = self.invoke(args)
        self.assertEqual(len(preview["profiles"]), 2)
        self.assertNotIn("review_code", preview)
        mappings = ["--light", "1:L1=*", "--key", "2:K1=board/g1", "--option", "2:O1=mouse/dpi1",
                    "--name", "2:Second"]
        before = self.approve(args + mappings, "batch.nocue")
        data = unpack_backup(self.files["batch.nocue"])
        self.assertEqual(data[b"HEAD"]["program"], "noCUE iCUE migration")
        self.assertEqual(data[b"PICT"], PICT)
        first, second = data[b"SETT"]["scenes"][-2:]
        self.assertEqual([first["name"], second["name"]], ["Blue desk", "Second"])
        self.assertNotIn("lighting", second)
        self.assertNotIn("options", first)
        self.assertEqual(second["options"], {"mouse": {"dpi1": {"number": 800}}})
        self.assertIn(second["id"], data[b"KEYS"]["scenes"])
        self.assertNotIn(first["id"], data[b"KEYS"]["scenes"])
        self.assertEqual(data[b"SETT"]["scene"], SETTINGS["scene"])
        self.assertEqual(self.files["base.nocue"], backup())
        self.files["second.cueprofile"] += b"\n"
        self.invoke([*args, *mappings, "--output", "changed.nocue", "--approve", before["review_code"]], False)

    def test_batch_rejected_as_a_whole(self):
        args = ["first.cueprofile", "second.cueprofile", "--base", "base.nocue", "--light", "1:L1=*"]
        for rest in ([], ["--key", "K1=board/g1"], ["--key", "2:K1=board/g1"], ["--name", "2:Second", "--key",
                      "2:K3=board/g1"], ["--light", "3:L1=*"], ["--light", "0:L1=*"], ["--portable"]):
            with self.subTest(rest=rest):
                self.invoke([*args, *rest], False)
        self.assertNotIn("bad.nocue", self.files)

    def test_curves_checked_once_for_batch_and_bound_to_approval(self):
        self.files.update({"configurations": CURVES, "base.nocue": cooling_backup(RPM)})
        args = ["first.cueprofile", "second.cueprofile", "--base", "base.nocue", "--name", "2:Game",
                "--curves", "configurations", "--cooling", "2:C4=mine", "--light", "1:L1=*"]
        report = self.approve(args, "checked.nocue")
        first, second = unpack_backup(self.files["checked.nocue"])[b"SETT"]["scenes"][-2:]
        self.assertNotIn("profileId", first)
        self.assertEqual(second["profileId"], "mine")
        self.invoke([*args, "--cooling", "2:C4=mine"], False)
        self.invoke([*args, "--cooling", "1:C1=mine"], False)
        self.invoke(["base.nocue", "--cooling", "mine"], False)
        self.invoke(["first.cueprofile", "--cooling", "mine"], False)
        self.invoke(["first.cueprofile", "--base", "base.nocue", "--cooling", "missing"], False)
        approved = ["--output", "changed.nocue", "--approve", report["review_code"]]
        self.files["configurations"] += b"\n"
        self.invoke([*args, *approved], False)
        self.files["configurations"] = CURVES
        self.invoke([*args, "--cooling", "1:C4=mine", *approved], False)

    def test_end_to_end_cli_without_a_live_backup(self):
        first = ["first.cueprofile", "--portable", "--light", "L1=*", "--key", KEY]
        report = self.approve(first, "desk.json")
        self.invoke([*first, "--output", "bad.nocue", "--approve", report["review_code"]], False)
        self.invoke(["desk.json", "--base", "base.nocue", "--include-keys"], False)
        second = ["desk.json", "--base", "base.nocue", "--use-targets", "--include-keys"]
        report = self.approve(second, "out.nocue")
        sid = report["new_scene"]["id"]
        self.assertEqual(self.invoke(["out.nocue"])["scenes"][-1]["id"], sid)
        third = ["out.nocue", "--export-scene", sid, "--include-keys"]
        report = self.approve(third, "again.json")
        self.assertEqual(json.loads(self.files["desk.json"]), json.loads(self.files["again.json"]))
        self.invoke([*third[:-1], "--output", "stale.json", "--approve", report["review_code"]], False)
        self.invoke(["desk.json", "--use-targets", "--base", "base.nocue", "--key", KEY], False)
        self.invoke(["first.cueprofile", "--base", "base.nocue", "--use-targets"], False)
        self.invoke(["first.cueprofile", "--portable", "--base", "base.nocue"], False)
        self.invoke(["first.cueprofile", "--portable", "--key", KEY, "--name", "One", "--name", "Two"], False)

    def test_existing_backup_validation_and_exclusive_output(self):
        raw = backup()
        extra_picture = frame(b"PICT", PICT)
        for invalid in (raw.replace(extra_picture, extra_picture * 2),
                        backup({**SETTINGS, "scenes": SETTINGS["scenes"] * 2}),
                        backup({**SETTINGS, "devices": {"board": {"options": []}}}),
                        backup({**SETTINGS, "unknown": json.loads("[" * 70 + "0" + "]" * 70)})):
            with self.assertRaises(ValueError):
                Backup.read(invalid)
        for target in ("result.txt", "result.nocue:stream.json"):
            with self.assertRaises(ValueError):
                migrate._write_new(Path(target), [])
        with patch.object(Path, "open", side_effect=FileExistsError) as opened, patch.object(Path, "unlink") as remove:
            with self.assertRaises(FileExistsError):
                migrate._write_new(Path("used.json"), [])
            opened.assert_called_once_with("xb")
            remove.assert_not_called()


if __name__ == "__main__":
    unittest.main()
