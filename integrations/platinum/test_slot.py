# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic slot records. No devices, external programs or local settings are read."""
from pathlib import Path
import json
import unittest
from unittest.mock import mock_open, patch
import zlib

from inspect_slot import directory, inspect, save, serialize
from profile_xml import inspect_xml, unpack
from slot_files import CELLS, events, inspect_files


def packed(xml):
    return len(xml).to_bytes(4, "big") + zlib.compress(xml)


def fixture():
    # The remap is the G1 -> K example from formats/cape/profile-map.md.
    info = bytearray(268)
    info[:2] = b"I\0"
    info[18] = 8
    info[22:46] = "HW Profile 3".encode("utf-16-le")
    info[253:265] = bytes.fromhex("ff0000 ffffff 00ffff ff0000")
    return {
        "PROFILE.I": bytes(info),
        "PROFILE.MAP": bytes.fromhex("41 00 01 00 78 2c 80"),
        "PROFILE.DAT": bytes.fromhex("50 0b 01 00 79 4d303030 100000 11 01 0100 00000000"),
        "M000": bytes.fromhex("4d 00 000003 000000 2025 c0002710 0025"),
        "LGHTCNT.CNT": bytes.fromhex("02000000"),
        "LGHT_00.D": b"\x07" + bytes(17) + b"\x01" + bytes(18),
        "LGHT_00.K": bytes.fromhex("02000000 62 0b"),
        "LGHT_00.R": bytes.fromhex("ffaa22ee ffaa22ee") + bytes(1016),
        "LGHT_01.D": b"\x0b" + bytes(17) + b"\x01\x00\x00\x0a" + bytes(15)
                     + b"\x80\x00\x00\x00" + bytes.fromhex("00ccffff 2244aaff") * 64,
        "LGHT_01.K": bytes.fromhex("01000000 90"),
    }


def pointer(name, data, index, *, unique=False):
    info = f"<polymorphic_id>{2147483648 + index}</polymorphic_id><polymorphic_name>{name}</polymorphic_name>"
    prefix = "<valid>1</valid>" if unique else f"<id>{2147483648 + index}</id>"
    return f"{info}<ptr_wrapper>{prefix}<data>{data}</data></ptr_wrapper>"


def example(local=False):
    color = pointer("StaticLighting", """
        <base><base/><transitions size="dynamic"><value0>
          <time>0</time><color>rgb(0 0.501961 1)</color>
        </value0></transitions></base><opacity>127</opacity>""", 3)
    light = pointer("AdvancedLightingLayer", f"""
        <base><name>Frost</name><keys size="dynamic"><value0>G3</value0></keys>
          <enabled>false</enabled><option>ConcreteLeds</option></base>
        <lighting>{color}</lighting>""", 2)
    lights = pointer("AdvancedLightingsProperty",
                     f'<base><layers size="dynamic"><value0>{light}</value0></layers></base>',
                     1, unique=True)
    tap = pointer("KeyboardMacroActionEvent",
                  "<keys><value0>F13</value0></keys><sub>KeyStroke</sub>", 6)
    wait = pointer("DelayMacroActionEvent", "<useRandom>false</useRandom><delay>180</delay>", 7)
    repeat = """<polymorphic_id>6</polymorphic_id><ptr_wrapper><id>2147483656</id>
        <data><keys><value0>A</value0></keys><sub>KeyStroke</sub></data></ptr_wrapper>"""
    macro = pointer("MacroAction", f"""
        <base><name>Editor &amp; tools</name><executionHints><execHint>OnPress</execHint></executionHints></base>
        <events size="dynamic"><value0>{tap}</value0><value1>{wait}</value1><value2>{repeat}</value2></events>""", 5)
    actions = pointer("ActionsProperty", f"""
        <base><actions size="dynamic"><value0><first>{macro}</first>
          <second><key>G3</key><layer>StandardLayer</layer><event>Click</event><distance>0</distance></second>
        </value0></actions></base><hwActionsSupportedTypes>0</hwActionsSupportedTypes>""", 4, unique=True)
    if local:
        meta = pointer("HardwareMetaProperty", "<slotIndex>1</slotIndex><deviceId>private</deviceId>", 9)
        group = pointer("AggregatedLightingsProperty::Proxy", f"""
          <properties><value0><key><modelId><usbVid>6940</usbVid><usbPid>6957</usbPid></modelId>
          <hidCaps>StandardRgb</hidCaps><deviceLightingType>Default</deviceLightingType></key>
          <value><ptr_wrapper><data><base/><channelProperties><value0><key>0</key>
            <value><value0>{lights}</value0></value>
          </value0></channelProperties></data></ptr_wrapper></value></value0></properties>""", 10)
        keys = pointer("HardwareActionsProperty::Proxy", f"""
          <properties><value0><key><identifier/><types>0</types></key>
          <value>{actions}</value></value0></properties>""", 11)
        body = f"""<cereal_class_version>506</cereal_class_version><name>My desk</name>
          <properties>
          <value0><key>Profile</key><value><properties><value0>{meta}</value0></properties></value></value0>
          <value1><key>Keyboard</key><value><properties><value0>{group}</value0><value1>{keys}</value1>
          </properties></value></value1></properties>"""
    else:
        body = f"""<cereal_class_version>203</cereal_class_version><isAdvancedMode>true</isAdvancedMode>
          <LightingsProperty>{lights}</LightingsProperty>
          <WinlockProperty><ptr_wrapper><data><disableWinKey>true</disableWinKey>
            <disableAltTab>false</disableAltTab><disableAltF4>true</disableAltF4>
            <disableShiftTab>false</disableShiftTab><disableEncryption>false</disableEncryption>
          </data></ptr_wrapper></WinlockProperty>
          <ProfileIndicatorProperty><ptr_wrapper><data><profileIndicatorColor><nullopt>true</nullopt>
          </profileIndicatorColor></data></ptr_wrapper></ProfileIndicatorProperty>
          <ActionsProperty>{actions}</ActionsProperty>"""
    return f'<?xml version="1.0" encoding="UTF-8"?><cereal><profile>{body}</profile></cereal>'.encode()


class Files(unittest.TestCase):
    def test_slot_name_indicators_remaps_and_order(self):
        doc = inspect_files(fixture(), 3)
        self.assertEqual(len(CELLS), 135)
        self.assertEqual(doc["name"], "HW Profile 3")
        self.assertEqual(doc["indicators"]["Locked"], "#00FFFF")
        self.assertEqual(doc["winLock"], 11)
        remap, macro = doc["bindings"]
        self.assertEqual((remap["key"], remap["steps"]), ("G1", "K"))
        self.assertEqual((macro["key"], macro["steps"]), ("G2", "Down A\n10000ms\nUp A"))
        self.assertIn("release", macro["mode"])
        gradient, static = doc["layers"]
        self.assertEqual((gradient["effect"], gradient["selection"]), ("Gradient", "Bar1"))
        self.assertEqual(len(gradient["colors"]), 128)
        self.assertEqual(static["selection"], "G1 A")
        self.assertEqual(static["colors"], ["#FFAA22EE"])
        self.assertEqual(doc, json.loads(serialize(doc)))

    def test_macro_mixed_event_lengths_and_byte_orders(self):
        raw = bytes.fromhex("4d 00 000004 000000 2025 9fff e0 064384 0025")
        self.assertEqual(events(raw)[1], ["Down A", "8191ms", "100–900ms", "Up A"])
        for bad in (raw[:-1], raw + b"2", raw.replace(b"\x9f", b"\xbf"),
                    raw.replace(b"\x20\x25", b"\x20\x6f"), raw.replace(b"\xe0\x06", b"\xe0\xff")):
            with self.assertRaises(ValueError):
                events(bad)

    def test_text_events_and_invalid_surrogate_in_maximum_name(self):
        files = fixture()
        info = bytearray(files["PROFILE.I"])
        info[22:252] = ("A" * 114).encode("utf-16-le") + b"\x00\xd8"
        files["PROFILE.I"] = bytes(info)
        files["M000"] = b"M\3" + files["M000"][2:]
        doc = inspect_files(files, None)
        self.assertEqual(doc["name"], "A" * 114)
        self.assertEqual(doc["bindings"][1]["steps"], "Text omitted for privacy")

    def test_reject_conflicting_playback_flags_and_macro_path(self):
        files = fixture()
        for offset, value in ((5, ord("/")), (13, 3), (19, 255)):
            damaged = bytearray(files["PROFILE.DAT"])
            damaged[offset] = value
            with self.assertRaises(ValueError):
                inspect_files({**files, "PROFILE.DAT": bytes(damaged)}, 1)

    def test_presets_and_three_independent_slots(self):
        files = {k: v for k, v in fixture().items() if not k.startswith("LGHT_")}
        files.update({"LGHTCNT.CNT": b"\1\0\0\0", "LGHT_00.D": bytes.fromhex("06 02 03 00 00 ff0000ff 0000ffff")})
        for index in (1, 2, 3):
            doc = inspect_files(files, index)
            self.assertEqual(doc["slot"], index)
            self.assertEqual(doc["layers"][0]["colors"], ["#FF0000FF", "#0000FFFF"])
        with self.assertRaises(ValueError):
            inspect_files(files, 4)

    def test_bad_record_references_counts_and_lengths(self):
        for name, data in fixture().items():
            for bad in (b"", data[:-1], data + b"\0"):
                with self.subTest(name=name, size=len(bad)), self.assertRaises(ValueError):
                    inspect_files({**fixture(), name: bad}, 1)
        for override in ({"LGHT_00.K": bytes.fromhex("02000000 0b0b")},
                         {"PROFILE.MAP": bytes.fromhex("41000100 792580")},
                         {"LGHTCNT.CNT": bytes.fromhex("03000000")},
                         {"M001": b""}):
            with self.assertRaises(ValueError):
                inspect_files({**fixture(), **override}, 2)

    def test_numbered_dump_targets_one_slot_or_its_model(self):
        entries = {Path(f"slot2_{k}_read_000.bin"): data for k, data in fixture().items()}
        entries[Path("slot2_PROFILE.ZIP_read_000.bin")] = packed(example())
        entries[Path("slot0_PROFILE.I_read_000.bin")] = b"other slot"
        with patch("inspect_slot.ordinary"), patch("inspect_slot.read", side_effect=lambda p, *args: entries[p]), \
                patch.object(Path, "iterdir", return_value=entries):
            self.assertEqual(directory(Path("dump"), 3, False)["name"], "HW Profile 3")
            self.assertEqual(directory(Path("dump"), 3, True)["source"], "Slot model")
            with self.assertRaises(ValueError):
                directory(Path("dump"), None, False)
            entries[Path("slot2_PROFILE.I_read_001.bin")] = b"ambiguous"
            with self.assertRaises(ValueError):
                directory(Path("dump"), 3, False)

    def test_new_file_only(self):
        with patch.object(Path, "open", side_effect=FileExistsError) as opened:
            with self.assertRaises(FileExistsError):
                save(Path("keep.json"), b"{}")
            opened.assert_called_once_with("xb")
            with self.assertRaises(ValueError):
                save(Path("PROFILE.I"), b"{}")

    def test_cli_routes_explicit_file_inputs_and_saves_exact_draft_bytes(self):
        for path, data in (("copy.cueprofiledata", example(local=True)), ("PROFILE.ZIP", packed(example())),
                           ("slot.xml", example())):
            with patch("inspect_slot.ordinary"), patch.object(Path, "is_dir", return_value=False), \
                    patch.object(Path, "open", mock_open(read_data=data)):
                doc = inspect(Path(path))
            output = serialize(doc)
            with patch.object(Path, "open", mock_open()) as file, patch("inspect_slot.os.fsync"):
                save(Path("draft.json"), output)
                file.assert_called_once_with("xb")
                file().write.assert_called_once_with(output)


class Profiles(unittest.TestCase):
    def test_model_zlib_and_local_cache_have_matching_lighting_and_events(self):
        xml = example()
        zipped = inspect_xml(packed(xml), 2, compressed=True)
        self.assertEqual(zipped, inspect_xml(xml, 2))
        self.assertEqual(zipped["winLock"], 5)
        self.assertEqual(zipped["indicators"], {"Profile": "#FF0000"})
        cache = inspect_xml(example(local=True))
        self.assertEqual(cache["slot"], 2)
        self.assertEqual(cache["name"], "My desk")
        self.assertNotIn(b"private", serialize(cache))
        for doc in (zipped, cache):
            self.assertEqual(doc["layers"][0]["selection"], "G1")
            self.assertEqual(doc["layers"][0]["colors"], ["#0080FF7F"])
            self.assertFalse(doc["layers"][0]["enabled"])
            self.assertEqual(doc["bindings"][0]["key"], "G3")
            self.assertEqual(doc["bindings"][0]["steps"], "Tap F13\n180ms\nTap A")
            self.assertEqual(doc, json.loads(serialize(doc)))

    def test_compression_checks_length_checksum_eof_and_trailing_data(self):
        xml = example()
        raw = packed(xml)
        self.assertEqual(unpack(raw), xml)
        for bad in (raw[:2], raw[:-1], raw + b"!", raw + raw, raw[:-3] + b"bad", b"PK\x03\x04fake",
                    bytes.fromhex("00000010") + raw[4:], bytes.fromhex("7fffffff") + raw[4:]):
            with self.assertRaises(ValueError):
                unpack(bad)

    def test_type_ripple_preset_random_switch_and_argb_colours(self):
        raw = example()
        begin = raw.index(b"<base><base/>")
        end = raw.index(b"</data>", begin)
        raw = raw[:begin] + (
            b"<typeLightingBehavior>1</typeLightingBehavior><random>false</random>"
            b"<colors><first>4294901760</first><second>4278190335</second></colors>"
        ) + raw[end:]
        raw = raw.replace(b"StaticLighting", b"TypeLighting")
        effect = inspect_xml(raw)["layers"][0]
        self.assertEqual(effect["effect"], "Type ripple")
        self.assertEqual(effect["colors"], ["#FF0000FF", "#0000FFFF"])
        random = inspect_xml(raw.replace(b"<random>false", b"<random>true"))
        self.assertEqual(random["layers"][0]["colors"], [])
        self.assertTrue(any("random" in note for note in random["notes"]))

    def test_text_redaction_and_nonstandard_bindings(self):
        xml = example().replace(b">MacroAction<", b">TextAction<").replace(
            b"<events ", b"<text>private words</text><events ")
        self.assertNotIn(b"private words", serialize(inspect_xml(xml)))
        for change in (b"OtherLayer", b""):
            with self.assertRaises(ValueError):
                inspect_xml(xml.replace(b"StandardLayer", change))

    def test_reject_xml_ambiguity_and_bad_input(self):
        xml = example()
        for bad in (xml[:-8], xml.replace(b"203", b"505"), xml.replace(b"0.501961", b"2"),
                    xml.replace(b"<name>Frost", b"<name>Duplicate</name><name>Frost"),
                    xml.replace(b"0.501961", b"nan"), xml.replace(b"KeyStroke", b"Command"),
                    xml.replace(b"180", b"-1"), xml.replace(b"2147483651", b"2147483650"),
                    xml.replace(b"<cereal>", b"<!DOCTYPE cereal><cereal>"), xml.decode().encode("utf-16"),
                    b"<a>" * 100 + b"</a>" * 100):
            with self.assertRaises(ValueError):
                inspect_xml(bad)

    def test_reject_other_models_wrong_slot_and_software_exports(self):
        cache = example(local=True)
        for bad in (cache.replace(b"6957", b"6929"), cache.replace(b"6940", b"9999"),
                    cache.replace(b"HardwareActionsProperty", b"ActionsProperty"),
                    cache.replace(b"<slotIndex>1", b"<slotIndex>3"),
                    b"<cereal><value0><profile/></value0></cereal>"):
            with self.assertRaises(ValueError):
                inspect_xml(bad)
        with self.assertRaises(ValueError):
            inspect_xml(cache, 1)


if __name__ == "__main__":
    unittest.main()
