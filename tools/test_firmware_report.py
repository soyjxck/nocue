# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for LVFS metadata, compatibility and handoff recovery."""
import argparse
from contextlib import redirect_stderr, redirect_stdout
import csv
from dataclasses import replace
from datetime import date
import gzip
import hashlib
from io import BytesIO, StringIO
import json
import lzma
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, Mock, patch
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from integrations.firmware import check, payload, update, windows_usb
from tools import firmware_report as report


EXAMPLE = """<components origin="lvfs"><component type="firmware">
<id>com.corsair.bora.firmware</id><name>KATAR PRO XT</name>
<provides><firmware type="flashed">b7b0728e-94e9-5ad5-999f-c6a359a9ddd4</firmware></provides>
<requires><firmware compare="eq" version="USB:0x1B1C">vendor-id</firmware></requires>
<custom><value key="LVFS::UpdateProtocol">com.corsair.bp</value>
<value key="LVFS::VersionFormat">triplet</value></custom>
<releases><release timestamp="1653523200" version="1.6.26"/></releases>
</component></components>"""


def compressed(text):
    return lzma.compress(text.encode(), preset=1)


class Catalogue(unittest.TestCase):
    def test_known_guids_from_stable_catalogue(self):
        self.assertEqual(report.guid("1B7A"), "9896f0c3-6682-5392-80f6-0ba462918645")
        self.assertEqual(report.guid("1B79"), "7eb05392-a5e0-529a-991b-1910a4bce8cf")
        self.assertEqual(report.matches(compressed(EXAMPLE), report.inventory()), [("1BAC", date(2022, 5, 26), "1.6.26")])

    def test_name_alone_never_matches(self):
        self.assertEqual(report.matches(compressed(EXAMPLE), {"0C32": "KATAR PRO XT"}), [])
        for field in ["b7b0728e", "flashed", "USB:0x1B1C", "vendor-id", "com.corsair.bp", "triplet"]:
            with self.subTest(field=field):
                self.assertEqual(report.matches(compressed(EXAMPLE.replace(field, "wrong")), report.inventory()), [])

    def test_bad_index_is_not_an_empty_report(self):
        for data in [compressed(EXAMPLE)[:-1], compressed(EXAMPLE) + b"extra",
                     compressed(EXAMPLE.replace("lvfs", "elsewhere")), compressed(EXAMPLE.replace("1.6.26", "1.6"))]:
            with self.assertRaises(ValueError):
                report.matches(data, report.inventory())

    def test_unexpected_root_is_rejected_before_verification(self):
        with self.assertRaisesRegex(ValueError, "trust root"):
            report.verify({report.CA: b"unknown"})

    def test_jcat_must_identify_exactly_one_matching_catalogue_and_digest(self):
        item = {"Id": "stable", "AliasIds": [report.INDEX], "Blobs": [
            {"Kind": 1, "Data": "digest"}, {"Kind": 3, "Data": "sample"}]}

        def packet(items):
            return gzip.compress(json.dumps({"Items": items}).encode())

        for suffix in [b"", b"IHATECDN"]:
            self.assertEqual(report.signatures(packet([item]) + suffix, "digest"), [b"sample"])
        for data in [packet([]), packet([item, item]), packet([dict(item, AliasIds=[])]),
                     packet([item]) + b"extra", packet([item])[:-1]]:
            with self.assertRaises(ValueError):
                report.signatures(data, "digest")
        with self.assertRaisesRegex(ValueError, "digest"):
            report.signatures(packet([item]), "wrong")

        for bad in (dict(item, AliasIds="fake-" + report.INDEX), dict(item, AliasIds=[report.INDEX, 10]),
                    dict(item, Blobs=[{"Kind": True, "Data": "digest"}])):
            with self.assertRaises(ValueError):
                report.signatures(packet([bad]), "digest")
        duplicate = json.dumps({"Items": [item]}).replace('"Kind": 1', '"Kind": 3, "Kind": 1')
        with self.assertRaisesRegex(ValueError, "duplicate"):
            report.signatures(gzip.compress(duplicate.encode()), "digest")

    def test_inventory_never_overwrites_a_duplicate_usb_device(self):
        row = "Mouse,1B1C,1BAC,USB\n"
        with patch.object(Path, "open", return_value=StringIO("name,vid,pid,connection\n" + row * 2)):
            with self.assertRaisesRegex(ValueError, "ambiguous"):
                report.inventory()


CAB = b"mock cabinet bytes"
SHA = hashlib.sha256(CAB).hexdigest()
BINARY = f"""<artifact type="binary"><location>https://invalid.example/ignored.cab</location>
<checksum type="sha256">{SHA}</checksum><size type="download">{len(CAB)}</size></artifact>"""
ARCHIVE = EXAMPLE.replace('version="1.6.26"/>', f'''version="1.6.26">
<checksum target="content" type="sha256">{SHA}</checksum>
<artifacts>{BINARY}</artifacts></release>''')
MOUSE = {
    "Guid": [report.guid("1BAC")], "Plugin": "corsair", "VendorIds": ["USB:0x1B1C"],
    "Protocols": ["com.corsair.bp"], "VersionFormat": "triplet", "Version": "1.9.65535",
    "Flags": ["updatable", "unsigned-payload"], "Serial": "SENSITIVE", "DeviceId": "PRIVATE",
}


def memory_file(data):
    path = Mock(spec=Path)
    path.is_file.return_value = True
    path.suffix = ".cab"
    path.open.side_effect = lambda mode: BytesIO(data)
    return path


def fwupd(*devices):
    return memory_file(json.dumps({"Devices": devices}).encode())


class Cabinets(unittest.TestCase):
    def test_archive_requires_reviewed_component_and_unique_exact_metadata(self):
        for xml in [
            ARCHIVE.replace("bora", "other"), ARCHIVE.replace("b7b0728e", "deadbeef"),
            ARCHIVE.replace("</requires>", "<id>org.freedesktop.fwupd</id></requires>"),
            ARCHIVE.replace("</provides>", '<firmware type="flashed">other</firmware></provides>'),
            ARCHIVE.replace(BINARY, BINARY * 2), ARCHIVE.replace(BINARY, ""),
            ARCHIVE.replace("download", "installed"), ARCHIVE.replace(f">{len(CAB)}<", ">1<"),
            ARCHIVE.replace(BINARY, BINARY.replace("sha256", "sha1")),
            ARCHIVE.replace(BINARY, BINARY.replace("<checksum ", '<checksum target="content" ')),
            ARCHIVE.replace(BINARY, BINARY.replace(SHA, "0" * 64)),
            ARCHIVE.replace("</artifact>", f'<checksum type="sha256">{SHA}</checksum></artifact>'),
            ARCHIVE.replace("</custom>", '<value key="LVFS::UpdateProtocol">other</value></custom>'),
        ]:
            rows = report.releases(compressed(xml), report.inventory())
            with self.subTest(xml=xml), self.assertRaises(ValueError):
                report.identify_cab(memory_file(CAB), rows)

    def test_only_exact_bytes_match(self):
        rows = report.releases(compressed(ARCHIVE), report.inventory())
        self.assertEqual(report.identify_cab(memory_file(CAB), rows).component, report.COMPONENTS["1BAC"])
        for data in (b"", CAB[:-1], CAB + b"x", b"x" + CAB[1:]):
            with self.assertRaises(ValueError):
                report.identify_cab(memory_file(data), rows)
        with self.assertRaises(ValueError):
            report.identify_cab(memory_file(CAB), rows * 2)
        with self.assertRaises(ValueError):
            report.identify_cab(memory_file(CAB), rows + report.releases(compressed(EXAMPLE), report.inventory()))

    def test_each_wired_mouse_has_a_distinct_binding(self):
        for pid, component in report.COMPONENTS.items():
            sample = ARCHIVE.replace(report.guid("1BAC"), report.guid(pid)).replace(report.COMPONENTS["1BAC"], component)
            rows = report.releases(compressed(sample), report.inventory())
            self.assertEqual(report.identify_cab(memory_file(CAB), rows).pid, pid)

    def test_signed_catalogue_is_checked_before_reading_the_cabinet(self):
        args = ["--pid", "1bac", "--snapshot", "example", "--cab", "example.cab"]
        with (patch.object(report, "read_files", return_value={report.CA: b"unknown"}),
              patch.object(report, "identify_cab") as identify, redirect_stderr(StringIO()) as error):
            self.assertEqual(check.main(args), 1)
            self.assertIn("trust root", error.getvalue())
            identify.assert_not_called()

    def test_mock_verified_snapshot_reports_exact_archive_and_comparison(self):
        data = compressed(ARCHIVE)
        with (patch.object(report, "read_files", return_value={}),
              patch.object(report, "verify", return_value=data) as verify,
              patch.object(check, "Path", side_effect=[Path("example"), memory_file(CAB)])):
            output = run_json("--pid", "1BAC", "--installed", "1.10.0",
                              "--snapshot", "example", "--cab", "sample.cab")
            verify.assert_called_once_with({})
        self.assertEqual(output["action"], "cabinet-report")
        self.assertNotIn("Pause and open Corsair", str(output))
        self.assertEqual(output["cabinet_sha256"], SHA)
        self.assertEqual(output["history"][0]["installed_is"], "newer")
        self.assertNotIn("sample.cab", str(output))
        self.assertNotIn("invalid.example", str(output))

    def test_bad_versions_are_never_compared(self):
        self.assertGreater(report.triplet("1.10.0"), report.triplet("1.9.65535"))
        for version in ("", "0.0.0", "01.2.3", "1.02.3", "1.2.003", "256.1.1", "1.256.1", "1.2.65536",
                        "+1.2.3", "1.2.3\n", "1.2", "1.2.3.4", None, False):
            with self.subTest(version=version), self.assertRaises(ValueError):
                report.triplet(version)


def run_json(*args, status=0):
    with (patch.object(report, "build_opener", side_effect=AssertionError("unexpected network")),
          patch.object(report.subprocess, "run", side_effect=AssertionError("unexpected program")),
          redirect_stdout(StringIO()) as output):
        result = check.main([*args, "--json"])
    if result != status:
        raise AssertionError(f"unexpected result {result}")
    parsed = json.loads(output.getvalue())
    if parsed.get("native_write") is not False:
        raise AssertionError("report must never enable writes")
    return parsed


class LocalCheck(unittest.TestCase):
    def test_handoff_matches_rust_allowlist(self):
        rust = (report.ROOT / "crates/core/src/firmware.rs").read_text(encoding="utf-8")
        table = rust.split("fn supported(", 1)[1].split("pub fn model(", 1)[0]
        ids = set(re.findall(r"0x([0-9A-F]{4})", re.sub(r"//.*", "", table)))
        self.assertEqual(ids, check.HANDOFF)
        self.assertFalse(check.HANDOFF & check.VENDOR_ONLY)
        self.assertTrue((ids | check.VENDOR_ONLY) <= report.inventory().keys())
        for pid in ids:
            self.assertEqual(check.route(pid)[0], "nocue-handoff")
        for pid in check.VENDOR_ONLY:
            self.assertEqual(check.route(pid)[0], "vendor-list")
        for pid in ("1B94", "1B93", "0C32", "0C33", "0C39", "0C0C", "0C3F", "1B73"):
            self.assertEqual(check.route(pid)[0], "read-only")

    def test_windows_hardware_id_requires_exact_vendor_and_no_serial(self):
        output = run_json("--hardware-id", r"usb\vid_1b1c&pid_1bac&rev_0100&mi_01")
        self.assertEqual(output["usb_id"], "1B1C:1BAC")
        for bad in (r"USB\VID_1234&PID_1BAC", r"USB\VID_1B1C&PID_1BAC\PRIVATE",
                    r"HID\VID_1B1C&PID_1BAC", r"USB\VID_1B1C&PID_1BAC&DEV_MOUSE", r"USB\VıD_1B1C&PID_1BAC", "1BAC"):
            with self.assertRaises(argparse.ArgumentTypeError):
                check.product_id(bad)

    def test_web_hub_separates_mouse_receiver_and_pairing_support(self):
        for pid, detail in (("2B28", "Ultralight"), ("2B42", "original receiver"), ("2B43", "wired mouse")):
            with self.subTest(pid=pid):
                result = run_json("--pid", pid)
                self.assertEqual(result["action"], "web-hub-guide")
                self.assertIn(detail, str(result))
                self.assertIn(check.HUB_FIRMWARE[pid], result["steps"])
                self.assertNotIn("Pause and open Corsair", str(result))
                self.assertNotIn(pid, check.HANDOFF | check.VENDOR_ONLY)
                interrupted = run_json("--pid", pid, "--recover", "interrupted", status=3)
                self.assertIn("Receiver and peripheral versions are separate", str(interrupted))
                self.assertNotIn(check.HUB, interrupted["steps"])
        self.assertIn("separate checks", str(run_json("--pid", "2B42")))
        self.assertNotIn("wired mouse", str(run_json("--pid", "2B42")))
        self.assertNotIn("just the original receiver", str(run_json("--pid", "2B43")))

    def test_controller_pump_cap_and_link_targets_stay_read_only(self):
        for pid in check.COMMANDER | check.ELITE_LCD:
            result = run_json("--pid", pid)
            self.assertEqual(result["action"], "read-only")
            self.assertIn("pump cap" if pid in check.ELITE_LCD else "Commander CORE controller", result["steps"][0])
            interrupted = run_json("--pid", pid, "--recover", "interrupted", status=3)
            self.assertIn(check.LCD_HELP, interrupted["steps"])
            self.assertNotIn("Verify and resume", str(interrupted))
        for pid in ("0C3F", "0C4E"):
            result = run_json("--pid", pid)
            self.assertIn("separate USB devices", str(result))
            self.assertEqual(result["action"], "read-only")

    def test_no_accidental_online_or_mixed_modes(self):
        for args in (["--online"], ["--cab", "file.cab"], ["--recover", "running", "--snapshot", "example"],
                     ["--readback", "1.2.3"], ["--recover", "missing", "--installed", "1.2.3", "--readback", "2.0.0"],
                     ["--pair", "--recover", "skipped"], ["--pair", "--installed", "1.2.3"],
                     ["--pair", "--nocue", "example"], ["--pair", "--fwupd", "file"], ["--pair", "--snapshot", "file"],
                     ["--pair", "1B6E", "1B98", "0A69"], ["--recover", "retired"],
                     ["--pid", "1B98"], ["--recover", "interrupted", "--recover", "finished"],
                     ["--pair", "--pair"], ["--nocue", "old", "--nocue", "new"],
                     ["--nocue", "example", "--installed", "1.2.3"], ["--nocue", "example", "--snapshot", "folder"],
                     ["--after", "result"], ["--nocue", "pause", "--after", "result", "--recover", "finished"],
                     ["--nocue", "pause", "--after", "result", "--after", "other"]):
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit) as error:
                check.main(["--pid", "1BAC", *args])
            self.assertEqual(error.exception.code, 2)

    def test_unresolved_recovery_always_holds(self):
        for state in ("running", "interrupted", "missing", "bootloader", "changed"):
            output = run_json("--pid", "1BAC", "--recover", state, status=3)
            self.assertEqual(output["action"], "hold")
            self.assertNotIn("Verify and resume", str(output))
        for pid in ("0C32", "1BC6", "1B94"):
            self.assertEqual(run_json("--pid", pid, "--recover", "finished", status=3)["action"], "hold")

    def test_completion_cannot_override_an_older_or_unexpected_version(self):
        args = ["--pid", "1BAC", "--installed", "1.10.0"]
        for state, version in (("finished", "1.9.65535"), ("skipped", "1.11.0")):
            output = run_json(*args, "--recover", state, "--readback", version, status=3)
            self.assertEqual(output["action"], "hold")
        for state, version in (("finished", "1.11.0"), ("skipped", "1.10.0")):
            output = run_json(*args, "--recover", state, "--readback", version)
            self.assertEqual(output["action"], "verify-in-nocue")
        self.assertEqual(run_json(*args, "--recover", "finished")["action"], "verify-in-nocue")


class Pairing(unittest.TestCase):
    def test_reviewed_ids_are_cable_peripherals_and_never_handoff_targets(self):
        expected = {**check.MULTI_KIND, **dict.fromkeys(check.RF_KEYS, "keyboard"), **dict.fromkeys(check.HUB_MICE, "mouse")}
        self.assertFalse(expected.keys() & check.HANDOFF)
        with (report.ROOT / "crates/known/devices.csv").open(encoding="utf-8-sig", newline="") as source:
            cable = {r["pid"]: r["kind"] for r in csv.DictReader(source)
                     if r["vid"] == "1B1C" and r["connection"] == "USB cable"}
        for pid, kind in expected.items():
            with self.subTest(pid=pid):
                self.assertEqual(cable.get(pid), kind)
                self.assertNotEqual(check.route(pid)[0], "nocue-handoff")

    def test_single_device_shortcuts_and_web_hub_are_model_specific(self):
        for pid, name in (("2B02", "K70 CORE TKL WIRELESS"), ("2B0F", "VANGUARD 96 WIRELESS"),
                          ("2B21", "VANGUARD 99 AIR")):
            guide = run_json("--pid", pid.lower(), "--pair")
            self.assertEqual((guide["model"], guide["action"]), (name, "pair-keyboard-guide"))
            self.assertIn("Fn + Delete", str(guide))
            self.assertIn("pairing watch " + pid, str(guide))
            self.assertIn(check.RF_KEYS[pid], guide["steps"])
        self.assertIn(check.VANGUARD_FAQ, run_json("--pid", "2B0F")["steps"])
        self.assertEqual(run_json("--pid", "2B02")["action"], "vendor-list")
        for pid, name in (("2B2E", "HARPOON V2 WIRELESS"), ("2B25", "SABRE V2 PRO CF"), ("2B29", "SABRE V2 PRO MG")):
            pair = run_json("--pid", pid, "--pair")
            firmware = run_json("--pid", pid)
            self.assertEqual((pair["model"], pair["action"]), (name, "pair-web-hub-guide"))
            self.assertEqual(firmware["action"], "web-hub-guide")
            for guide in (pair, firmware):
                self.assertIn(check.HUB, guide["steps"])
                self.assertIn(check.HUB_MICE[pid], guide["steps"])
                self.assertNotIn("Pause and open Corsair", str(guide))
            self.assertNotIn("Update Firmware", str(pair))
            self.assertEqual(run_json("--pid", pid, "--recover", "finished", status=3)["action"], "hold")

    def test_icue_single_and_multipoint_use_different_routes(self):
        self.assertEqual(set(check.KEYBOARD_GUIDES), {pid for pid, kind in check.MULTI_KIND.items() if kind == "keyboard"})
        for pid, detail in (("1B98", "2.4 GHz"), ("1B6E", "keyboard"), ("0A69", "wired USB")):
            guide = run_json("--pid", pid, "--pair")
            self.assertEqual(guide["action"], "pair-icue-guide")
            self.assertIn(detail, str(guide))
            self.assertNotIn("Fn + Delete", str(guide))
        for pids in (["1B6E", "1B98"], ["0A69", "1B6E"], ["1B98", "0A69"], ["1B6E", "1b98", "0A69"]):
            guide = run_json("--pid", pids[0], "--pair", *pids[1:])
            self.assertEqual(guide["action"], "pair-multipoint-guide")
            self.assertEqual(len(guide["additional_devices"]), len(pids) - 1)
            self.assertEqual("headset's own receiver" in str(guide), "0A69" in pids)
            self.assertIn(check.MULTIPOINT, guide["steps"])
            self.assertIn(check.FAQ, guide["steps"])

    def test_receiver_ids_unreviewed_models_and_invalid_combinations_hold(self):
        for group in (["1BA6"], ["1B62"], ["2B1B"], ["2B28"], ["1BAC"], ["0C32"], ["1B98", "1B98"],
                      ["1B98", "1B5E"], ["1B6E", "1BAB"], ["0A69", "0A41"], ["1B6E", "2B2E"],
                      ["2B02", "1B98"], ["1B6E", "1B98", "2B1B"]):
            output = run_json("--pid", group[0], "--pair", *group[1:], status=3)
            self.assertEqual(output["action"], "hold")
            self.assertNotIn("Start Process", str(output))
            self.assertNotIn(check.HUB, str(output))


SUMMARY = {"pid": "1BAC", "handoffModel": "KATAR PRO XT", "observedVersion": "1.10.0",
           "historicalLvfsRecord": None, "updateAvailable": None}
PAUSED = {"paused": True, "needsAttention": True, "blocked": False, "canReviewRemoval": False,
          "candidates": [], "beforePause": SUMMARY}
CANDIDATE = dict(PAUSED, paused=False, needsAttention=False, beforePause=None, candidates=[SUMMARY])


def saved_status(data, *args, pid="1BAC", status=0):
    with patch.object(check, "Path", return_value=memory_file(json.dumps(data).encode())):
        return run_json("--pid", pid, "--nocue", "PRIVATE.json", *args, status=status)


class SavedNoCue(unittest.TestCase):
    def test_every_handoff_model_matches_a_saved_windows_report(self):
        rust = (report.ROOT / "crates/core/src/firmware.rs").read_text(encoding="utf-8")
        table = rust.split("fn supported(", 1)[1].split("pub fn model(", 1)[0]
        candidates = [dict(SUMMARY, pid=pid, handoffModel=name)
                      for arm, name in re.findall(r'([0-9A-Fx |]+) => \((?:Mouse|Keyboard), "([^"]+)"\)', table)
                      for pid in re.findall(r"0x([0-9A-F]{4})", arm)]
        data = json.dumps(dict(CANDIDATE, candidates=candidates)).encode("utf-16")
        state, versions = check.nocue_status(memory_file(data), report.inventory())
        self.assertFalse(state["paused"])
        self.assertEqual(set(versions), check.HANDOFF)

    def test_status_or_wrapped_devices_project_only_public_fields(self):
        data = {"devices": [{"serial": "SECRET"}], "firmwareCheck": dict(PAUSED, private="SECRET")}
        for exported in (PAUSED, data):
            output = saved_status(exported, "--recover", "finished", "--readback", "1.11.0")
            self.assertEqual(output["action"], "verify-in-nocue")
            self.assertEqual(output["installed"], "1.10.0")
            self.assertNotIn("PRIVATE", str(output))
            self.assertNotIn("SECRET", str(output))
            self.assertNotIn("Pause and open Corsair", str(output))
        self.assertEqual(saved_status(CANDIDATE)["action"], "review-in-nocue")
        k100 = dict(SUMMARY, pid="1B7C", handoffModel="K100 RGB")
        self.assertEqual(saved_status(dict(CANDIDATE, candidates=[k100]), pid="1B7C")["action"], "review-in-nocue")

    def test_pause_cannot_be_inferred_or_overridden_by_an_outcome(self):
        for data in (CANDIDATE, dict(PAUSED, blocked=True), dict(PAUSED, canReviewRemoval=True),
                     dict(CANDIDATE, candidates=[], needsAttention=True), dict(CANDIDATE, candidates=[])):
            output = saved_status(data, "--recover", "finished", status=3)
            self.assertEqual(output["action"], "hold")
            self.assertNotIn("Verify and resume", str(output))
        self.assertEqual(saved_status(PAUSED, "--recover", "finished", pid="1B79", status=3)["action"], "hold")
        for args in ([], ["--recover", "running"], ["--recover", "bootloader"], ["--recover", "interrupted"],
                     ["--recover", "finished", "--readback", "1.9.65535"], ["--recover", "skipped", "--readback", "1.11.0"]):
            self.assertEqual(saved_status(PAUSED, *args, status=3)["action"], "hold")

    def test_removal_review_requires_both_explicit_retirement_and_matching_pause(self):
        retired = dict(PAUSED, canReviewRemoval=True)
        for data, outcome in ((CANDIDATE, "retired"), (PAUSED, "retired"), (retired, "missing"), (retired, "interrupted")):
            self.assertNotIn("Clear pause", str(saved_status(data, "--recover", outcome, status=3)))
        output = saved_status(retired, "--recover", "retired")
        self.assertEqual(output["action"], "review-removal")
        self.assertIn("verify absence again", str(output))
        self.assertNotIn("Verify and resume", str(output))

    def test_invalid_exports_and_offline_lookups_are_rejected(self):
        for data in [SUMMARY, {}, [], dict(PAUSED, paused=1), dict(PAUSED, needsAttention=False),
                     dict(PAUSED, beforePause=None), dict(PAUSED, candidates=[SUMMARY]),
                     dict(PAUSED, blocked=True, canReviewRemoval=True), dict(CANDIDATE, candidates=[SUMMARY] * 2),
                     dict(PAUSED, firmwareCheck=CANDIDATE, devices=[]),
                     *(dict(PAUSED, beforePause=dict(SUMMARY, **{key: value})) for key, value in
                       [("pid", "0C32"), ("handoffModel", "wrong"), ("observedVersion", "1.02.3"), ("updateAvailable", True)])]:
            with self.subTest(data=data), self.assertRaises(ValueError):
                check.nocue_status(memory_file(json.dumps(data).encode()), report.inventory())
        for data in (b"", b" " * ((4 << 20) + 1), b'{"paused":true,"paused":false}', b'{"value":NaN}'):
            with self.assertRaises(ValueError):
                report.read_export(memory_file(data))


VERIFICATION = {"before": SUMMARY, "readbackVersion": "1.11.0", "enteredVersion": "1.11.0",
                "recheck": "matched", "recheckVersion": "1.11.0"}
RESUMED = dict(CANDIDATE, candidates=[dict(SUMMARY, observedVersion="1.11.0")], verification=VERIFICATION,
               serviceProblem=False, browserLaunchFailed=False)


def compare_exports(first, second, status=0):
    files = [memory_file(json.dumps(item).encode()) for item in (first, second)]
    with patch.object(check, "Path", side_effect=files):
        return run_json("--pid", "1bac", "--nocue", "BEFORE.json", "--after", "AFTER.json", status=status)


class DesktopReports(unittest.TestCase):
    def test_app_resume_alone_and_with_the_saved_pause(self):
        result = dict(RESUMED, verification=dict(VERIFICATION, serial="PRIVATE", before=dict(SUMMARY, id="SECRET")))
        for output in (saved_status(result), compare_exports(PAUSED, result)):
            self.assertEqual(output["action"], "readback-report")
            self.assertEqual((output["installed"], output["readback"], output["entered"]), ("1.10.0", "1.11.0", "1.11.0"))
            self.assertEqual(output["recheck"], "matched")
            for secret in ("PRIVATE", "SECRET", "BEFORE.json", "AFTER.json", "Verify and resume", "Pause and open"):
                self.assertNotIn(secret, str(output))
        same = dict(CANDIDATE, verification=dict(VERIFICATION, readbackVersion="1.10.0", recheckVersion="1.10.0",
                                                enteredVersion=None))
        output = compare_exports(PAUSED, same)
        self.assertIn("unchanged", str(output))
        self.assertNotIn("entered", output)

    def test_candidates_or_different_baselines_cannot_confirm_an_update(self):
        other = dict(SUMMARY, pid="1B79", handoffModel="SABRE RGB PRO")
        for first, second in (
            (PAUSED, CANDIDATE), (CANDIDATE, RESUMED), (PAUSED, PAUSED), (dict(PAUSED, blocked=True), RESUMED),
            (dict(PAUSED, beforePause=other), RESUMED),
            (dict(PAUSED, beforePause=dict(SUMMARY, observedVersion="1.9.65535")), RESUMED),
            (PAUSED, dict(CANDIDATE, candidates=[other], verification=dict(VERIFICATION, before=other,
                           readbackVersion="1.10.0", recheckVersion="1.10.0", enteredVersion=None))),
        ):
            with self.subTest(first=first, second=second):
                self.assertEqual(compare_exports(first, second, status=3)["action"], "hold")
        self.assertEqual(saved_status(RESUMED, "--recover", "finished", status=3)["action"], "hold")

    def test_a_second_reading_or_browser_disagreement_holds_even_if_both_versions_are_newer(self):
        for updates in ({"recheck": "waiting", "recheckVersion": None}, {"recheck": "different-device", "recheckVersion": None},
                        {"recheck": "different-version", "recheckVersion": "1.11.3"}, {"enteredVersion": "1.12.0"}):
            result = dict(RESUMED, candidates=[], needsAttention=True, verification=dict(VERIFICATION, **updates))
            with self.subTest(updates=updates):
                output = compare_exports(PAUSED, result, status=3)
                self.assertEqual(output["action"], "hold")
                self.assertEqual(output["readback"], "1.11.0")
                if updates.get("recheck") == "different-version":
                    self.assertEqual(output["observed"], "1.11.3")
                self.assertNotIn("Verify and resume", str(output))

    def test_failed_open_and_service_problem_use_distinct_recovery_steps(self):
        failed = dict(PAUSED, browserLaunchFailed=True)
        self.assertIn("could not open", str(saved_status(failed, status=3)))
        self.assertEqual(saved_status(failed, "--recover", "skipped")["action"], "verify-in-nocue")
        service = dict(PAUSED, serviceProblem=True)
        for outcome in ("skipped", "finished", "interrupted"):
            self.assertNotIn("Verify and resume", str(saved_status(service, "--recover", outcome, status=3)))

    def test_reports_must_have_consistent_states_and_canonical_public_fields(self):
        variants = [dict(RESUMED, **{key: value}) for key, value in [
            ("verification", []), ("serviceProblem", True), ("serviceProblem", 0), ("browserLaunchFailed", True),
            ("browserLaunchFailed", None), ("candidates", []), ("candidates", [SUMMARY])]]
        variants += [dict(RESUMED, verification=dict(VERIFICATION, **{key: value})) for key, value in [
            ("recheck", "done"), ("recheck", "waiting"), ("enteredVersion", "1.09.1"), ("enteredVersion", "1.9.65535"),
            ("recheckVersion", "1.12.0"), ("recheckVersion", "PRIVATE"), ("recheckVersion", None),
            ("enteredVersion", "1.12.0"), ("readbackVersion", "1.9.65535"), ("readbackVersion", "1.11.00"),
            ("before", None), ("before", dict(SUMMARY, handoffModel="wrong"))]]
        variants += [dict(PAUSED, verification=VERIFICATION), dict(devices=[], firmwareCheck=RESUMED, verification=VERIFICATION)]
        for invalid in variants:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                check.nocue_status(memory_file(json.dumps(invalid).encode()), report.inventory())


class SavedFwupd(unittest.TestCase):
    def test_only_selected_version_is_taken_from_the_export(self):
        self.assertEqual(check.fwupd_version(fwupd({}, MOUSE), "1BAC"), MOUSE["Version"])
        old = dict(MOUSE, VendorId="USB:0x1B1C", Protocol="com.corsair.bp")
        del old["VendorIds"], old["Protocols"]
        self.assertEqual(check.fwupd_version(fwupd(old), "1BAC"), MOUSE["Version"])
        with patch.object(check, "Path", return_value=fwupd(MOUSE)):
            output = run_json("--pid", "1BAC", "--fwupd", "PRIVATE.json")
        self.assertEqual(output["action"], "fwupd-report")
        self.assertNotIn("PRIVATE", str(output))
        self.assertNotIn("SENSITIVE", str(output))

    def test_ambiguous_incomplete_or_unhealthy_device_reports_fail(self):
        for field, value in (("VendorIds", ["USB:0x1234"]), ("VendorId", "USB:0x1234"), ("Protocols", []),
                             ("Plugin", "other"), ("VersionFormat", "plain"), ("Version", "0.0.0"),
                             ("Flags", ["updatable", "is-bootloader"]), ("Flags", []), ("Problems", ["busy"]),
                             ("ParentDeviceId", "parent"), ("UpdateError", "error"), ("UpdateState", "failed"),
                             ("Guid", [report.guid("1BAC"), report.guid("1B79")])):
            with self.subTest(field=field), self.assertRaises(ValueError):
                check.fwupd_version(fwupd(dict(MOUSE, **{field: value})), "1BAC")
        for path in (fwupd(), fwupd(MOUSE, MOUSE), fwupd({"Name": "KATAR PRO XT"}),
                     memory_file(b'{"Devices":[],"Devices":[]}'), memory_file(b'{"Devices":{}}')):
            with self.assertRaises(ValueError):
                check.fwupd_version(path, "1BAC")
        with self.assertRaises(ValueError):
            check.fwupd_version(fwupd(MOUSE), "1B94")


def audit_xml(record):
    item = record.release
    timestamp = (item.released - date(1970, 1, 1)).days * 86400
    test = ""
    if record.tested_from:
        test = f"""<testing><test_result date="2022-09-21"><vendor_name id="999">Corsair</vendor_name>
            <os version="22.04">ubuntu</os>
            <previous_version>{record.tested_from}</previous_version>
            <custom><value key="FromOEM">x</value></custom></test_result></testing>"""
    return f"""<components origin="lvfs"><component id="{record.component_id}" type="firmware">
        <id>{item.component}</id><provides><firmware type="flashed">{report.guid(item.pid)}</firmware></provides>
        <requires><firmware compare="eq" version="USB:0x1B1C">vendor-id</firmware></requires>
        <custom><value key="LVFS::UpdateProtocol">com.corsair.bp</value>
        <value key="LVFS::VersionFormat">triplet</value></custom>
        <releases><release timestamp="{timestamp}" version="{item.version}" id="{record.release_id}">
        <checksum type="sha256" target="content" filename="{record.image_name}">{record.image_sha256}</checksum>
        <artifacts><artifact type="binary"><size type="download">{item.archive[0]}</size>
        <size type="installed">{record.image_size}</size><checksum type="sha256">{item.archive[1]}</checksum>
        {test}</artifact></artifacts></release></releases></component></components>"""


def fake_cab(files, mszip=False):
    body, entries, blocks = b"", b"", b""
    for name, data in files:
        entries += struct.pack("<IIHHHH", len(data), len(body), 0, 0, 0, 32) + name.encode() + b"\0"
        body += data
    for start in range(0, len(body), 32768):
        raw = packed = body[start:start + 32768]
        if mszip:
            stream = zlib.compressobj(wbits=-15, zdict=body[max(0, start - 32768):start])
            packed = b"CK" + stream.compress(raw) + stream.flush()
        blocks += struct.pack("<IHH", 0, len(packed), len(raw)) + packed
    size = 44 + len(entries) + len(blocks)
    header = struct.pack("<4sIIIIIBBHHHHH", b"MSCF", 0, size, 0, 44, 0, 3, 1, 1, len(files), 0, 0, 0)
    return header + struct.pack("<IHH", 44 + len(entries), (len(body) + 32767) // 32768, mszip) + entries + blocks


def pinned_test_record(record, blob, image):
    archive = len(blob), hashlib.sha256(blob).hexdigest()
    return replace(record, release=replace(record.release, archive=archive), image_size=len(image),
                   image_sha256=hashlib.sha256(image).hexdigest())


class Payload(unittest.TestCase):
    def test_pins_match_all_reviewed_devices_and_only_one_oem_path(self):
        self.assertEqual(set(payload.RECORDS), set(report.COMPONENTS))
        self.assertEqual([(pid, r.tested_from) for pid, r in payload.RECORDS.items() if r.tested_from],
                         [("1B7A", "1.9.23")])
        for pid, record in payload.RECORDS.items():
            self.assertEqual(record.release.pid, pid)
            self.assertEqual(record.release.component, report.COMPONENTS[pid])
            payload.check_record(report.catalogue_root(compressed(audit_xml(record))), record)

    def test_reject_missing_conflicting_or_wrong_oem_and_image_data(self):
        record = update.RECORD
        xml = audit_xml(record)
        for key in ("FromOEM", "Corsair", "ubuntu", "2022-09-21", "1.9.23", "11335", "13702", "44312",
                    record.image_name, record.image_sha256, record.release.archive[1], "content", "vendor-id"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                payload.check_record(report.catalogue_root(compressed(xml.replace(key, "wrong"))), record)
        for duplicate in ('<previous_version>1.9.23</previous_version>', '<size type="installed">44312</size>',
                          '<value key="FromOEM">x</value>'):
            with self.assertRaises(ValueError):
                payload.check_record(report.catalogue_root(compressed(xml.replace(duplicate, duplicate * 2))), record)
        other = '<component id="99"><provides><firmware>' + report.guid("1B7A") + '</firmware></provides></component>'
        with self.assertRaises(ValueError):
            payload.check_record(report.catalogue_root(compressed(xml.replace("</components>", other + "</components>"))),
                                 record)

    def test_stored_and_mszip_including_dictionary_across_blocks(self):
        for record in payload.RECORDS.values():
            image = (b"simulated text " * 6000)[:record.image_size]
            for compressed_blocks in (False, True):
                files = [("sample.xml", b"text"), (record.image_name, image), ("sample.jcat", b"more text")]
                blob = fake_cab(files, compressed_blocks)
                test = pinned_test_record(record, blob, image)
                payload.check_archive(blob, test)
                with self.assertRaisesRegex(ValueError, "image digest"):
                    payload.check_archive(blob, replace(test, image_sha256="0" * 64))

    def test_no_parser_for_unpinned_cabinet_and_no_ambiguous_or_unsafe_members(self):
        name, image = update.RECORD.image_name, b"fake"
        single = [(name, image)]
        normal = fake_cab(single)
        with patch.object(payload, "_image") as parse, self.assertRaisesRegex(ValueError, "cabinet"):
            payload.check_archive(normal, update.RECORD)
        parse.assert_not_called()
        for files in (single * 2, single + [("other.bin", image)], single + [("../bad", image)],
                      [("different.bin", image)], [("missing.txt", image)], single + [("One", image), ("one", image)]):
            blob = fake_cab(files)
            with self.assertRaises(ValueError):
                payload.check_archive(blob, pinned_test_record(update.RECORD, blob, image))

    def test_unsupported_truncated_and_misreported_cabinet_blocks_fail(self):
        image = b"text" * 8000
        original = fake_cab([(update.RECORD.image_name, image)], True)
        start = int.from_bytes(original[36:40], "little")
        for byte in (0, 24, 26, 30, 36, 40, 42, 44, 48, 52, start + 4, start + 6, start + 8, start + 10):
            blob = bytearray(original)
            blob[byte] ^= 0x40
            blob = bytes(blob)
            with self.subTest(byte=byte), self.assertRaises(ValueError):
                payload.check_archive(blob, pinned_test_record(update.RECORD, blob, image))
        for length in (0, 1, 36, start - 1, len(original) - 1):
            with self.assertRaises(ValueError):
                payload.check_archive(original[:length], pinned_test_record(update.RECORD, original[:length], image))


class FirmwareUpdate(unittest.TestCase):
    def mock(self, *args, **kwargs):
        replacement = patch.object(*args, **kwargs)
        self.addCleanup(replacement.stop)
        return replacement.start()

    def setUp(self):
        # Every external boundary is fake, including on a Linux test machine.
        self.manager = self.mock(subprocess, "run", side_effect=AssertionError("unexpected process"))
        self.network = self.mock(report, "build_opener")
        self.mock(report, "read_files")
        self.mock(report, "verify", return_value=compressed(audit_xml(update.RECORD)))
        self.mock(update, "USB")
        self.mock(update, "SUPPLIES")
        self.serial = self.mock(windows_usb, "serial", return_value="SENSITIVE")
        self.mock(update.time, "sleep")
        self.mock(update.signal, "signal")
        self.out = StringIO()
        self.mock(sys, "stdout", self.out)
        self.mock(sys, "stderr", self.out)
        self.device = dict(MOUSE, Guid=[report.guid("1B7A")], Version="1.9.23", VersionBootloader="0.5.2",
                           Flags=["updatable", "supported", "unsigned-payload"], DeviceId="a" * 40,
                           Status=1, UpdateState=0)
        self.offer = dict(AppstreamId="com.corsair.tongs.firmware", Version="1.15.25", RemoteId="lvfs",
                          Checksum=["a" * 40, update.DIGEST], Flags=["trusted-metadata", "is-upgrade"])
        self.before = update.Connection("1-3", "SENSITIVE", "23")
        self.after = update.Connection("1-3", "SENSITIVE", "24")

    @staticmethod
    def entry(name, **fields):
        node = MagicMock()
        node.name = name

        def read(key):
            result = Mock()
            result.exists.return_value = key in fields
            result.read_text.return_value = fields.get(key, "")
            return result

        node.__truediv__.side_effect = read
        return node

    def test_direct_mouse_is_unique_even_when_the_second_mouse_is_on_a_hub(self):
        info = dict(idVendor="1b1c\n", idProduct="1b7a\n", serial="SENSITIVE\n", devnum="23\n")
        direct = self.entry("1-3", **info)
        hub = self.entry("1-4.5", **info)
        update.USB.iterdir.return_value = [direct, self.entry("1-3:1.0"), self.entry("2-2", idVendor="other")]
        self.assertEqual(update.connection(), self.before)
        for ports in ([], [direct, hub], [hub], [self.entry("1-3", **dict(info, serial="00000000"))],
                      [self.entry("1-3", **dict(info, serial=""))]):
            update.USB.iterdir.return_value = ports
            with self.assertRaises(update.Hold):
                update.connection()

    def test_system_power_checks_skip_wireless_devices(self):
        for status, level in (("Discharging", "80"), ("Charging", "29"), ("Unknown", "70")):
            update.SUPPLIES.iterdir.return_value = [self.entry("BAT0", type="Battery", status=status, capacity=level)]
            with self.assertRaises(update.Hold):
                update.check_power()
        update.SUPPLIES.iterdir.return_value = [self.entry("BAT0", type="Battery", status="Full", capacity="100"),
                                                self.entry("mouse", type="Battery", scope="Device")]
        update.check_power()

    def test_fresh_catalogue_must_still_list_exactly_the_pinned_release(self):
        archive = (update.SIZE, "0" * 64)
        wrong = report.Release("1B7A", update.RELEASE.released, update.AFTER, update.RELEASE.component, archive)
        rows = self.mock(report, "catalogue_releases", return_value=[update.RELEASE])
        update.catalogue()
        for candidate in ([], [wrong], [update.RELEASE, update.RELEASE]):
            rows.return_value = candidate
            with self.assertRaises(update.Hold):
                update.catalogue()
        report.verify.side_effect = ValueError("bad signature")
        with self.assertRaises(ValueError):
            update.catalogue()
        self.manager.assert_not_called()

    def test_audit_verifies_local_file_and_snapshot_without_a_device_or_download(self):
        for pid, record in payload.RECORDS.items():
            with self.subTest(pid=pid), tempfile.TemporaryDirectory() as folder:
                image = b"short test"
                blob = fake_cab([(record.image_name, image)], True)
                test = pinned_test_record(record, blob, image)
                report.verify.return_value = compressed(audit_xml(test))
                path = Path(folder) / "SENSITIVE.cab"
                path.write_bytes(blob)
                args = ["--audit", pid.lower(), "--cab", str(path), "--snapshot", "local"]
                with patch.dict(payload.RECORDS, {pid: test}):
                    self.assertEqual(update.main(args), 0)
                    self.assertIn(record.release_id, self.out.getvalue())
                    self.assertIn("Cabinet and firmware image match", self.out.getvalue())
                    report.read_files.assert_called_with(Path("local"))
                    path.write_bytes(blob + b"x")
                    self.assertEqual(update.main(args), 1)
                    path.write_bytes(blob)
                    report.verify.return_value = compressed(audit_xml(test).replace(test.image_sha256, "0" * 64))
                    self.assertEqual(update.main(args), 1)
        self.assertNotIn("SENSITIVE", self.out.getvalue())
        self.serial.assert_not_called()
        self.manager.assert_not_called()
        self.network.assert_not_called()

    def test_live_windows_audits_all_three_models_and_blocks_swaps_or_pauses(self):
        self.mock(sys, "platform", "win32")
        self.mock(Path, "is_file", return_value=True)
        for pid, record in payload.RECORDS.items():
            summary = dict(SUMMARY, pid=pid, handoffModel=report.inventory()[pid], observedVersion="2.0.1")
            clean = Mock(stdout=json.dumps(dict(CANDIDATE, candidates=[summary])).encode())
            paused = Mock(stdout=json.dumps(dict(PAUSED, beforePause=summary)).encode())
            report.verify.return_value = compressed(audit_xml(record))
            args = ["--audit", pid, "--live"]
            self.manager.side_effect = [clean, clean, clean, paused, clean, clean]
            self.serial.side_effect = None
            self.assertEqual(update.main(args), 0)
            self.assertIn("2.0.1 twice", self.out.getvalue())
            self.assertIn("Do not downgrade", self.out.getvalue())
            self.assertEqual(update.main(args), 1)
            self.serial.side_effect = ["SENSITIVE", "SENSITIVE", "OTHER", "OTHER"]
            self.assertEqual(update.main(args), 1)
            self.serial.assert_called_with(pid)
        self.assertNotIn("SENSITIVE", self.out.getvalue())
        self.network.assert_not_called()
        for call in self.manager.call_args_list:
            self.assertEqual(call.args[0], [str(report.ROOT / "nocuectl.exe"), "--json", "firmware"])

    def test_audit_cannot_select_an_installation_or_an_unreviewed_device(self):
        for args in (["--audit", "1B94"], ["--audit", "0C32"], ["--audit", "1BAC", "--install"],
                     ["--audit", "1B79", "--prepare", "mouse.nocupd"], ["--live", "--install"],
                     ["--audit", "1B7A", "--audit", "1B79"], ["--audit", "1BAC", "--prepared", "a.nocupd"],
                     ["--prepare", "a.nocupd", "--cab", "file.cab"]):
            with self.subTest(args=args), self.assertRaises(SystemExit):
                update.main(args)
        self.mock(sys, "platform", "linux")
        self.assertEqual(update.main(["--audit", "1BAC", "--live"]), 1)
        self.serial.assert_not_called()
        self.manager.assert_not_called()
        report.read_files.assert_not_called()
        self.network.assert_not_called()

    def test_windows_report_is_advisory_only_and_never_resolves_a_pause(self):
        self.mock(sys, "platform", "win32")
        summary = dict(SUMMARY, pid="1B7A", handoffModel="SABRE PRO CS", observedVersion="1.9.23")
        export = self.mock(report, "read_export", return_value=dict(CANDIDATE, candidates=[summary]))
        self.assertEqual(update.main(["--nocue", "saved.json", "--snapshot", "folder"]), 0)
        report.read_files.assert_called_once_with(Path("folder"))
        for data in (dict(PAUSED, beforePause=summary), CANDIDATE,
                     dict(CANDIDATE, candidates=[dict(summary, observedVersion="1.15.25")])):
            export.return_value = data
            self.assertEqual(update.main(["--nocue", "saved.json"]), 1)
        self.assertEqual(update.main(["--install"]), 1)
        self.manager.assert_not_called()
        self.network.assert_not_called()

    def test_installed_windows_check_only_reads_and_requires_matching_clean_reports(self):
        self.mock(sys, "platform", "win32")
        self.mock(Path, "is_file", return_value=True)
        summary = dict(SUMMARY, pid="1B7A", handoffModel="SABRE PRO CS", observedVersion="1.9.23")
        clean = Mock(stdout=json.dumps(dict(CANDIDATE, candidates=[summary])).encode())
        changed = Mock(stdout=json.dumps(dict(CANDIDATE, candidates=[summary, SUMMARY])).encode())
        paused = Mock(stdout=json.dumps(dict(PAUSED, beforePause=summary)).encode())
        self.manager.side_effect = [clean, clean, clean, changed, clean, paused]
        self.assertEqual(update.main(["--check"]), 0)
        self.assertEqual(update.main(["--check"]), 1)
        self.assertEqual(update.main(["--check"]), 1)
        self.assertEqual(self.manager.call_count, 6)
        for call in self.manager.call_args_list:
            self.assertEqual(call.args[0], [str(report.ROOT / "nocuectl.exe"), "--json", "firmware"])
            self.assertEqual(call.kwargs["cwd"], report.ROOT)
        self.network.assert_not_called()

    def test_windows_check_never_searches_path_for_a_missing_cli(self):
        self.mock(sys, "platform", "win32")
        self.mock(Path, "is_file", return_value=False)
        self.assertEqual(update.main(["--check"]), 1)
        self.manager.assert_not_called()
        report.read_files.assert_not_called()

    def test_no_force_arbitrary_file_or_snapshot_install_or_redirected_confirmation(self):
        for args in ([], ["--install", "--snapshot", "folder"], ["--install", "--nocue", "x.json"],
                     ["--install", "--yes"], ["--install", "--cab", "x.cab"], ["--inst"]):
            with self.assertRaises(SystemExit):
                update.main(args)
        self.mock(sys, "platform", "linux")
        self.mock(Path, "is_file", return_value=True)
        self.mock(sys, "stdin", StringIO("UPDATE 1B7A 1.15.25 aaaaaa\n"))
        self.assertEqual(update.main(["--install"]), 1)
        self.manager.assert_not_called()
        self.network.assert_not_called()

    def test_normal_mode_and_exact_identity_are_required(self):
        for field, value in (("DeviceId", "*"), ("DeviceId", "a" * 8), ("Status", True), ("Status", 3),
                             ("UpdateState", 1), ("UpdateState", 3), ("UpdateState", 4), ("UpdateState", 2.0),
                             ("Version", "1.9.22"), ("Version", "1.15.25"), ("Serial", "SWAPPED"),
                             ("VersionBootloader", "0.0.0"), ("Branch", "beta"), ("Guid", [report.guid("1BAC")])):
            with self.subTest(field=field, value=value), self.assertRaises((ValueError, update.Hold)):
                update.runtime({"Devices": [dict(self.device, **{field: value})]}, self.before, update.BEFORE)
        for flag in ("is-bootloader", "emulated", "needs-activation", "wildcard-install", "wait-for-replug",
                     "locked", "needs-reboot", "needs-shutdown", "unreachable", "another-write-required"):
            with self.subTest(flag=flag), self.assertRaises((ValueError, update.Hold)):
                update.runtime({"Devices": [dict(self.device, Flags=self.device["Flags"] + [flag])]},
                               self.before, update.BEFORE)
        for other in (self.device, {"ParentDeviceId": "a" * 40}, {"DeviceId": "a" * 40}, {"CompositeId": "shared"}):
            with self.assertRaises((ValueError, update.Hold)):
                update.runtime({"Devices": [dict(self.device, CompositeId="shared"), other]},
                               self.before, update.BEFORE)

    def test_only_trusted_offered_upgrade_from_stable_lvfs(self):
        update.offer({"Releases": [self.offer]})
        for field, value in (("AppstreamId", "com.corsair.bora.firmware"), ("Version", "1.15.26"),
                             ("RemoteId", "lvfs-testing"), ("Protocol", "other"), ("Branch", "beta"),
                             ("Checksum", ["0" * 64]), ("Checksum", [update.DIGEST, "0" * 64]),
                             ("Flags", ["is-upgrade"]), ("Flags", self.offer["Flags"] + ["blocked-approval"])):
            with self.subTest(field=field), self.assertRaises(update.Hold):
                update.offer({"Releases": [dict(self.offer, **{field: value})]})
        for releases in (None, [], [self.offer, self.offer]):
            with self.assertRaises(update.Hold):
                update.offer({"Releases": releases})

    def test_no_write_on_wrong_confirmation_or_changed_usb(self):
        target = update.Target(self.before, self.device["DeviceId"], "0.5.2")
        with patch("builtins.input", return_value="yes"), self.assertRaises(update.Hold):
            update.install(target)
        self.manager.assert_not_called()
        self.network.assert_not_called()
        self.mock(update, "connection", side_effect=[self.before, self.after])
        self.mock(update, "query", return_value={"Devices": [dict(self.device, Releases=[self.offer])]})
        with self.assertRaises(update.Hold):
            update.inspect(update.BEFORE)

    def test_cabinet_must_match_size_and_sha256_before_staging(self):
        response = self.network.return_value.open.return_value.__enter__.return_value
        for size in (update.SIZE - 1, update.SIZE, update.SIZE + 1):
            response.read.return_value = b"x" * size
            with self.assertRaises(update.Hold):
                update.download()
        self.network.return_value.open.assert_called_with(report.CDN + update.FILENAME, timeout=30)
        response.read.assert_called_with(update.SIZE + 1)

    def test_windows_usb_uses_present_started_unique_physical_devices_only(self):
        cm = Mock()
        prefix = "USB\\VID_1B1C&PID_1B7A\\"
        physical = prefix + "Sensitive"
        interface = r"USB\VID_1B1C&PID_1B7A&MI_01\6&OTHER"

        def size(length, bus, flags):
            self.assertEqual((bus, flags), ("USB", 0x101))
            length._obj.value = len(entries)
            return 0

        def fill(bus, buffer, length, flags):
            self.assertEqual((bus, length, flags), ("USB", len(entries), 0x101))
            buffer[:] = entries
            return 0

        def state(status, code, node, flags):
            status._obj.value = node_flags
            return 0

        def caps(node, key, kind, value, length, flags):
            self.assertEqual(key, 0x10)
            kind._obj.value = 4
            value._obj.value = capabilities
            return 0

        cm.CM_Get_Device_ID_List_SizeW.side_effect = size
        cm.CM_Get_Device_ID_ListW.side_effect = fill
        cm.CM_Locate_DevNodeW.return_value = 0
        cm.CM_Get_DevNode_Status.side_effect = state
        cm.CM_Get_DevNode_Registry_PropertyW.side_effect = caps
        entries = physical + "\0" + interface + "\0\0"
        node_flags, capabilities = 8, 0x10
        self.assertEqual(windows_usb.read(cm), "SENSITIVE")
        for pid in ("1BAC", "1B79"):
            entries = physical + "\0" + prefix.replace("1B7A", pid) + "Another\0\0"
            self.assertEqual(windows_usb.read(cm, pid), "ANOTHER")
        with self.assertRaises(ValueError):
            windows_usb.read(cm, "1B94")
        for node_flags, capabilities in ((0, 0x10), (0x408, 0x10), (8, 0)):
            with self.assertRaises(ValueError):
                windows_usb.read(cm)
        node_flags, capabilities = 8, 0x10
        for entries in (physical + "\0" + physical + "\0\0", interface + "\0\0",
                        prefix + "7&12345&0&4\0\0", physical + "\0",
                        physical + "\0\0" + physical + "\0\0", prefix + "00000000\0\0"):
            with self.assertRaises(ValueError):
                windows_usb.read(cm)

    def synthetic_release(self):
        # The generated data is a few text bytes, never an actual firmware file.
        image = b"synthetic test"
        blob = fake_cab([(update.RECORD.image_name, image)])
        record = pinned_test_record(update.RECORD, blob, image)
        self.mock(update, "RECORD", record)
        self.mock(update, "RELEASE", record.release)
        self.mock(update, "SIZE", len(blob))
        self.mock(update, "DIGEST", record.release.archive[1])
        report.verify.return_value = compressed(audit_xml(record))
        self.network.return_value.open.return_value.__enter__.return_value.read.return_value = blob
        report.read_files.return_value = {name: name.encode() for name in update.METADATA_FILES}
        return blob

    def windows_report(self, version):
        summary = dict(SUMMARY, pid="1B7A", handoffModel="SABRE PRO CS", observedVersion=version)
        return Mock(stdout=json.dumps(dict(CANDIDATE, candidates=[summary])).encode())

    def windows_setup(self):
        self.mock(sys, "platform", "win32")
        self.mock(Path, "is_file", return_value=True)
        self.manager.side_effect = None
        self.manager.return_value = self.windows_report(update.BEFORE)
        self.synthetic_release()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        return Path(folder.name) / "mouse.nocupd"

    def test_windows_prepare_then_verify_after_return_never_writes_a_device(self):
        package = self.windows_setup()
        self.assertEqual(update.main(["--prepare", str(package)]), 0)
        self.assertNotIn(b"SENSITIVE", package.read_bytes())
        self.assertEqual(update.read_package(package, "sensitive"), fake_cab([(update.RECORD.image_name, b"synthetic test")]))
        self.assertEqual(update.main(["--verify", str(package)]), 1)
        self.assertIn("No upgrade confirmed", self.out.getvalue())
        self.manager.return_value = self.windows_report(update.AFTER)
        self.assertEqual(update.main(["--verify", str(package)]), 0)
        self.assertIn("reported 1.15.25 twice", self.out.getvalue())
        self.assertNotIn("SENSITIVE", self.out.getvalue())
        for call in self.manager.call_args_list:
            self.assertEqual(call.args[0], [str(report.ROOT / "nocuectl.exe"), "--json", "firmware"])
        self.network.return_value.open.assert_called_once()
        report.read_files.assert_called_once_with(None)

    def test_windows_preparation_does_not_overwrite_or_follow_a_swapped_mouse(self):
        package = self.windows_setup()
        self.serial.side_effect = ["SENSITIVE", "SENSITIVE", "SWAPPED", "SWAPPED"]
        self.assertEqual(update.main(["--prepare", str(package)]), 1)
        self.assertFalse(package.exists())
        package.write_bytes(b"keep")
        self.assertEqual(update.main(["--prepare", str(package)]), 1)
        self.assertEqual(package.read_bytes(), b"keep")
        self.network.return_value.open.assert_called_once()

    def test_no_preparation_without_oem_evidence_and_matching_internal_image(self):
        package = self.windows_setup()
        original = update.RECORD
        report.verify.return_value = compressed(audit_xml(original).replace("FromOEM", "Missing"))
        self.assertEqual(update.main(["--prepare", str(package)]), 1)
        self.network.assert_not_called()
        self.assertFalse(package.exists())
        # The outer cabinet matches the simulated signed catalogue exactly.
        # An inconsistent inner image must still prevent a saved package.
        update.RECORD = replace(original, image_sha256="0" * 64)
        report.verify.return_value = compressed(audit_xml(update.RECORD))
        self.assertEqual(update.main(["--prepare", str(package)]), 1)
        self.network.return_value.open.assert_called_once()
        self.assertFalse(package.exists())

    def test_windows_return_requires_matching_identity_and_version_twice(self):
        package = self.windows_setup()
        self.assertEqual(update.main(["--prepare", str(package)]), 0)
        self.manager.return_value = self.windows_report(update.AFTER)
        self.serial.return_value = "DIFFERENT"
        self.assertEqual(update.main(["--verify", str(package)]), 1)
        self.serial.return_value = "SENSITIVE"
        self.manager.side_effect = [self.windows_report(update.AFTER), self.windows_report("1.16.0")]
        self.assertEqual(update.main(["--verify", str(package)]), 1)
        self.manager.side_effect = [Mock(stdout=json.dumps(PAUSED).encode())]
        self.assertEqual(update.main(["--verify", str(package)]), 1)
        self.assertNotIn("reported 1.15.25 twice", self.out.getvalue())

    def test_prepared_package_is_bounded_and_requires_both_signature_and_pinned_bytes(self):
        package = self.windows_setup()
        self.assertEqual(update.main(["--prepare", str(package)]), 0)
        original = package.read_bytes()
        frame = len(update.PACKAGE) + 48
        for data in (b"raw", original[:frame], original[:frame] + b"\xff" * 4,
                     original[:-1], original[:-1] + b"x", original + b"x"):
            package.write_bytes(data)
            with self.assertRaises(update.Hold):
                update.read_package(package, "SENSITIVE")
        package.write_bytes(original)
        report.verify.side_effect = ValueError("untrusted metadata")
        with self.assertRaises(ValueError):
            update.read_package(package, "SENSITIVE")

    def simulate(self, failure=None, prepared=None):
        blob = self.synthetic_release()
        digest = update.DIGEST
        temp = tempfile.TemporaryDirectory
        self.mock(tempfile, "TemporaryDirectory", side_effect=lambda **_: temp())
        self.mock(sys, "platform", "linux")
        self.mock(Path, "is_file", return_value=True)
        self.mock(update, "connection", side_effect=[self.before] * (2 if failure == "swap" else 4) + [self.after] * 4)
        self.mock(sys, "stdin", Mock())
        self.mock(self.out, "isatty", return_value=True)
        writes = []

        def run(cmd, **kwargs):
            self.assertEqual(cmd[0], "/usr/bin/fwupdmgr")
            self.assertEqual(kwargs["cwd"], "/")
            self.assertTrue(kwargs["check"])
            self.assertNotIn("DBUS_SYSTEM_BUS_ADDRESS", kwargs["env"])
            if cmd[1] == "local-install":
                self.assertEqual(Path(cmd[2]).read_bytes(), blob)
                self.assertEqual(cmd[3:], ["a" * 40, "--no-reboot-check"])
                self.assertNotIn("timeout", kwargs)
                writes.append(cmd)
                if failure == "interrupted":
                    raise subprocess.CalledProcessError(1, cmd)
                return
            self.assertIn(cmd[1:], [["get-devices", "--json"], ["get-updates", "a" * 40, "--json"]])
            device = dict(self.device, Releases=[dict(self.offer, Checksum=[digest])])
            if writes and failure != "unchanged":
                device.update(Version=update.AFTER, UpdateState=2)
                if failure == "replacement":
                    device["Serial"] = "REPLACEMENT"
            return Mock(stdout=json.dumps({"Devices": [device]}).encode())

        self.manager.side_effect = run
        with patch("builtins.input", return_value="UPDATE 1B7A 1.15.25 aaaaaa"):
            args = ["--check" if failure == "check" else "--install"]
            status = update.main(args + (["--prepared", str(prepared)] if prepared else []))
        self.assertNotIn("SENSITIVE", self.out.getvalue())
        return status, len(writes)

    def test_live_check_does_not_download_a_cabinet(self):
        self.assertEqual(self.simulate("check"), (0, 0))
        self.network.assert_not_called()

    def test_prepared_install_uses_the_checked_cabinet_and_rechecks_current_metadata(self):
        package = self.windows_setup()
        self.assertEqual(update.main(["--prepare", str(package)]), 0)
        self.network.reset_mock()
        report.read_files.reset_mock()
        self.assertEqual(self.simulate(prepared=package), (0, 1))
        self.network.assert_not_called()
        report.read_files.assert_called_once_with(None)

    def test_prepared_install_for_another_mouse_does_not_fallback_to_a_download(self):
        package = self.windows_setup()
        self.serial.return_value = "DIFFERENT"
        self.assertEqual(update.main(["--prepare", str(package)]), 0)
        self.network.reset_mock()
        self.assertEqual(self.simulate(prepared=package), (1, 0))
        self.network.assert_not_called()

    def test_one_scoped_install_and_two_stable_runtime_readings(self):
        self.assertEqual(self.simulate(), (0, 1))
        self.assertEqual(self.manager.call_count, 7)
        self.assertIn("reported 1.15.25 twice", self.out.getvalue())

    def test_device_replug_before_write_aborts(self):
        self.assertEqual(self.simulate("swap"), (1, 0))

    def test_failed_installer_never_retries(self):
        self.assertEqual(self.simulate("interrupted"), (1, 1))
        self.assertIn(update.RECOVERY, self.out.getvalue())

    def test_unchanged_runtime_does_not_count_as_success(self):
        self.assertEqual(self.simulate("unchanged"), (1, 1))
        self.assertIn(update.RECOVERY, self.out.getvalue())

    def test_wrong_serial_after_success_is_uncertain(self):
        self.assertEqual(self.simulate("replacement"), (1, 1))
        self.assertIn(update.RECOVERY, self.out.getvalue())

    def test_no_usb_reenumeration_does_not_confirm_an_update(self):
        self.after = self.before
        self.assertEqual(self.simulate(), (1, 1))
        self.assertIn(update.RECOVERY, self.out.getvalue())


if __name__ == "__main__":
    unittest.main()
