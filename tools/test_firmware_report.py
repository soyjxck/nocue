# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for LVFS metadata, compatibility and handoff recovery."""
import argparse
from contextlib import redirect_stderr, redirect_stdout
from datetime import date
import gzip
import hashlib
from io import BytesIO, StringIO
import json
import lzma
from pathlib import Path
import re
import sys
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from integrations.firmware import check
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
                    r"HID\VID_1B1C&PID_1BAC", r"USB\VID_1B1C&PID_1BAC&DEV_MOUSE", "1BAC"):
            with self.assertRaises(argparse.ArgumentTypeError):
                check.product_id(bad)

    def test_no_accidental_online_or_mixed_modes(self):
        for args in (["--online"], ["--cab", "file.cab"], ["--recover", "running", "--snapshot", "example"],
                     ["--readback", "1.2.3"], ["--recover", "missing", "--installed", "1.2.3", "--readback", "2.0.0"]):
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


if __name__ == "__main__":
    unittest.main()
