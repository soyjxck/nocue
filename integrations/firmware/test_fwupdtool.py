# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline regression tests with synthetic Windows exports, cabinets and local metadata."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from integrations.firmware import check, fwupdtool, payload, update, windows_usb
from tools import firmware_report as report
from tools.test_firmware_report import audit_xml, compressed, fake_cab, pinned_test_record


def mouse(pid=update.PID, version=update.BEFORE):
    major, minor, build = report.triplet(version)
    return {
        "DeviceId": "a" * 40, "Serial": "USB-private-789", "Name": "PRIVATE",
        "InstanceIds": [rf"USB\VID_1B1C&PID_{pid}&REV_0102", rf"USB\VID_1B1C&PID_{pid}"],
        "Guid": [report.guid(pid)], "VendorIds": ["USB:0x1B1C"], "Protocols": ["com.corsair.bp"],
        "Plugin": "corsair", "Flags": ["updatable", "supported", "unsigned-payload", "can-emulation-tag"],
        "VersionFormat": "triplet", "VersionBootloader": "0.5.2", "Version": version,
        "VersionRaw": major + 256 * minor + 65536 * build, "UpdateState": 0, "Status": 1,
    }


class RecordedUpdate(unittest.TestCase):
    def setUp(self):
        root = report.ROOT / "artifacts" / "firmware"
        root.mkdir(exist_ok=True, parents=True)
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory(dir=root, prefix="dry-run-PRIVATE-")))
        for module, name in ((report, "build_opener"), (update, "query"), (windows_usb, "serial"),
                             (update, "install"), (update.subprocess, "run")):
            self.enterContext(patch.object(module, name, side_effect=AssertionError("Unexpected live action")))

        # Substitute only the LVFS signature result and the pinned test data.
        # The normal catalogue checks, cabinet reader and package format still run.
        image = b"synthetic image " * 2200
        blob = fake_cab([(update.RECORD.image_name, image)], mszip=True)
        record = pinned_test_record(update.RECORD, blob, image)
        self.enterContext(patch.dict(payload.RECORDS, {update.PID: record}))
        self.enterContext(patch.multiple(update, RECORD=record, SIZE=len(blob), DIGEST=record.release.archive[1]))
        files = {name: b"test-only" for name in update.METADATA_FILES}
        files[report.INDEX] = compressed(audit_xml(record))
        for name, data in files.items():
            (self.folder / name).write_bytes(data)

        def signed(contents):
            if contents != files:
                raise ValueError("mismatched snapshot")
            return contents[report.INDEX]

        self.verify = self.enterContext(patch.object(report, "verify", side_effect=signed))
        self.cab = self.folder / "fixture.cab"
        self.cab.write_bytes(blob)
        self.package = self.folder / "fixture.nocupd"
        update.write_package(self.package, files, blob, mouse()["Serial"])
        self.offer = {"AppstreamId": record.release.component, "RemoteId": "lvfs", "Version": update.AFTER,
                      "Size": record.image_size,
                      "Protocol": "com.corsair.bp", "ReleaseId": record.release_id,
                      "Checksum": ["b" * 40, update.DIGEST], "Flags": ["trusted-metadata", "is-upgrade"]}
        self.start = dict(mouse(), Releases=[self.offer])
        self.end = dict(mouse(version=update.AFTER), UpdateState=2)
        self.first = self.save("start", self.start, encoding="utf-16")
        self.second = self.save("again", self.start)
        self.after = [self.save("returned", self.end), self.save("readback", self.end)]
        self.recheck = ["--recheck", self.second]
        self.local = ["--snapshot", self.folder, "--cab", self.cab]
        self.prepared = ["--prepared", self.package]
        self.completed = ["--outcome", "completed", "--after", *self.after]

    def save(self, name, *devices, encoding="utf-8-sig"):
        path = self.folder / (name + ".json")
        path.write_text(json.dumps({"Devices": devices}), encoding=encoding)
        return path

    def run_check(self, *args, pid="1B7A", hold=False):
        argv = ["--pid", pid, "--inventory", str(self.first), *map(str, args), "--json"]
        with redirect_stdout(StringIO()) as out, redirect_stderr(StringIO()) as err:
            code = fwupdtool.main(argv)
        text = out.getvalue()
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(code, 3 if hold else 0, text)
        for private in ("PRIVATE", "USB-private-789", "a" * 40, "b" * 40, str(self.folder)):
            self.assertNotIn(private, text)
        result = json.loads(text)
        self.assertIs(result["native_write"], False)
        self.assertIs(result["dry_run"], True)
        self.assertEqual(result["action"] == "hold", hold)
        return result

    def test_compare_all_three_models_without_installation_or_identity_claims(self):
        for pid in payload.RECORDS:
            item = mouse(pid, "1.10.65535")
            del item["Serial"], item["VersionBootloader"], item["VendorIds"], item["Protocols"]
            item.update(VendorId="USB:0x1B1C", Protocol="com.corsair.bp", Status="idle")
            self.save("start", item, {"DeviceId": "b" * 40})
            result = self.run_check(pid=pid)
            self.assertEqual((result["action"], result["observed"]), ("comparison", "1.10.65535"))
            self.assertEqual(result["historical"], payload.RECORDS[pid].release.version)
            self.assertEqual(result["stages"], ["inventory"])
        self.verify.assert_not_called()

    def test_comparisons_use_numeric_versions_and_never_recommend_a_downgrade(self):
        for version, relation in (("1.9.23", "older"), (update.AFTER, "equal"), ("1.100.0", "newer")):
            self.save("start", mouse(version=version))
            result = self.run_check()
            self.assertEqual(result["recorded_is"], relation)
            if relation == "newer":
                self.assertIn("Do not downgrade", result["message"])
        self.verify.assert_not_called()

    def test_local_files_and_prepared_package_replay_the_same_observations(self):
        for package in (self.local, self.prepared):
            partial = self.run_check(*package)
            self.assertEqual(partial["stages"], ["inventory", "package"])
            ready = self.run_check(*package, *self.recheck)
            self.assertEqual(ready["action"], "rehearsal")
            self.assertNotIn("readback", ready)
            done = self.run_check(*package, *self.recheck, *self.completed)
            self.assertEqual(done["stages"], ["inventory", "package", "offer", "recheck",
                                              "reported-completion", "return", "readback"])
            self.assertEqual((done["action"], done["readback"]), ("readback-match", update.AFTER))

    def test_nocue_report_must_match_and_have_no_pause(self):
        path = self.folder / "nocue.json"
        candidate = {"pid": update.PID, "handoffModel": "SABRE PRO CS", "observedVersion": update.BEFORE,
                     "updateAvailable": None}
        clean = {"paused": False, "needsAttention": False, "blocked": False, "canReviewRemoval": False,
                 "candidates": [candidate], "beforePause": None}
        path.write_text(json.dumps(clean))
        self.assertIn("nocue", self.run_check("--nocue", path)["stages"])
        for bad in (dict(clean, paused=True, beforePause=candidate, candidates=[], needsAttention=True),
                    dict(clean, blocked=True, candidates=[]),
                    dict(clean, candidates=[dict(candidate, observedVersion="1.1.1")])):
            path.write_text(json.dumps(bad))
            self.run_check("--nocue", path, *self.local, *self.recheck, hold=True)
        self.verify.assert_not_called()

    def test_duplicate_device_receiver_or_group_is_never_a_single_target(self):
        for other in (self.start, {"DeviceId": "a" * 40}, {"DeviceId": "b" * 40, "ParentDeviceId": "a" * 40},
                      {"DeviceId": "b" * 40, "Serial": self.start["Serial"].upper()},
                      {"DeviceId": "b" * 40, "InstanceIds": self.start["InstanceIds"]},
                      {"DeviceId": "b" * 40, "CompositeId": "a" * 40}):
            self.save("start", self.start, other)
            self.run_check(hold=True)
        grouped = dict(self.start, CompositeId="b" * 40)
        self.save("start", grouped, {"DeviceId": "b" * 40})
        self.run_check(hold=True)
        self.save("start", grouped, {"DeviceId": "c" * 40, "CompositeId": "b" * 40})
        self.run_check(hold=True)

    def test_bad_identity_or_status_blocks_inventory(self):
        for changes in ({"Guid": [report.guid(update.PID), report.guid("1B94")]},
                        {"InstanceIds": [r"USB\VID_1B1C&PID_1BA6"]}, {"VendorId": "USB:0xFFFF"},
                        {"ParentId": "b" * 40}, {"Problems": ["in-use"]}, {"Status": True}, {"DeviceId": "short"},
                        {"VersionRaw": 1}, {"Version": "1.09.23"}, {"UpdateError": "PRIVATE"}, {"Serial": "000000"}):
            with self.subTest(changes=changes):
                self.save("start", dict(self.start, **changes))
                self.run_check(hold=True)
        for flag in ("is-bootloader", "emulated", "emulation-tag", "needs-reboot", "locked", "unknown-flag"):
            self.save("start", dict(self.start, Flags=self.start["Flags"] + [flag]))
            self.run_check(hold=True)

    def test_recheck_refuses_stale_identity_or_wrong_offer(self):
        for changed in ({"Serial": "another-123"}, {"DeviceId": "b" * 40}, {"VersionBootloader": "1.0.0"},
                        {"VersionHighest": "1.10.0"}, {"Releases": [self.offer, self.offer]}, {"Releases": []},
                        {"Releases": [dict(self.offer, Checksum=["0" * 64])]},
                        {"Releases": [dict(self.offer, Flags=["is-upgrade"])]},
                        {"Releases": [dict(self.offer, Size=update.SIZE)]},
                        {"Releases": [dict(self.offer, Protocols=["wrong"])]},
                        {"Releases": [dict(self.offer, ReleaseId="12345")]},
                        {"Releases": [dict(self.offer, RemoteId="testing")]}):
            self.save("again", dict(self.start, **changed))
            self.run_check(*self.prepared, *self.recheck, hold=True)
        for key in ("Serial", "VersionBootloader", "Releases"):
            self.save("again", {k: v for k, v in self.start.items() if k != key})
            self.run_check(*self.local, *self.recheck, hold=True)
        self.save("again", self.end)
        self.run_check(*self.local, *self.recheck, hold=True)

    def test_interruption_and_mismatched_return_are_never_confirmed(self):
        for outcome in ("interrupted", "failed", "unknown"):
            held = self.run_check("--outcome", outcome, hold=True)
            self.assertEqual((held["stages"], held["message"]), ([], fwupdtool.STOP))
        for stage in ("returned", "readback"):
            for bad in (self.start, dict(self.end, Serial="another-123"), dict(self.end, DeviceId="b" * 40),
                        dict(self.end, Flags=["updatable", "is-bootloader"]), dict(self.end, VersionBootloader="1.0.1")):
                self.save(stage, bad)
                held = self.run_check(*self.local, *self.recheck, *self.completed, hold=True)
                self.assertNotIn("readback", held)
                self.assertEqual(held["message"], fwupdtool.STOP)
            self.save(stage, self.end)
        self.after[1].unlink()
        self.run_check(*self.local, *self.recheck, *self.completed, hold=True)

    def test_untrusted_files_swaps_and_reused_observations(self):
        self.run_check(*self.local, "--recheck", self.first, hold=True)
        self.run_check(*self.local, *self.recheck, "--outcome", "completed", "--after", self.after[0], self.after[0],
                       hold=True)
        self.save("start", dict(self.start, Serial="another-123"))
        self.run_check(*self.prepared, hold=True)
        self.save("start", self.start)
        self.package.write_bytes(self.package.read_bytes()[:-1])
        self.run_check(*self.prepared, hold=True)
        self.cab.write_bytes(self.cab.read_bytes() + b"x")
        self.run_check(*self.local, hold=True)
        (self.folder / report.CA).write_bytes(b"wrong")
        self.run_check(*self.local, hold=True)
        for data in (b'{"Devices": [], "Devices": []}', b"[]", b"{PRIVATE", b"x" * ((4 << 20) + 1)):
            self.first.write_bytes(data)
            self.run_check(hold=True)

    def test_no_live_or_ambiguous_options(self):
        for extra in (["--install"], ["--live"], ["--pid", "1BAC"], ["--outcome", "completed"],
                      ["--prepared", "a", "--snapshot", "b"], ["--snapshot", "b"], ["--recheck", "same"],
                      ["--after", "one", "two"], ["--inventory", "other"]):
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                fwupdtool.main(["--pid", "1B7A", "--inventory", "file", *extra])
        for pid in ("1BAC", "1B79", "0C32", "1BA6"):
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                fwupdtool.main(["--pid", pid, "--inventory", "file", "--prepared", "package"])


class WiredGuides(unittest.TestCase):
    def test_web_hub_keyboards_remain_independent(self):
        for pid, name in (("2B0C", "GALLEON 100 SD"), ("2B31", "CLIPPER PRO MINI 60")):
            self.assertNotIn(pid, check.HANDOFF | check.VENDOR_ONLY)
            action, steps = check.route(pid)
            self.assertEqual(action, "web-hub-guide")
            self.assertIn(name, str(steps))
            self.assertIn(check.HUB, steps)
            self.assertIn(check.HUB_KEYBOARDS[pid], steps)
            self.assertNotIn("receiver", str(steps))
            for state in ("finished", "interrupted", "bootloader", "skipped"):
                outcome, notes = check.recovery(pid, state, None, None)
                self.assertEqual(outcome, "hold")
                self.assertIn(check.HUB_KEYBOARDS[pid], notes)
                self.assertNotIn(check.HUB, notes)
                self.assertNotIn("Verify and resume", str(notes))


if __name__ == "__main__":
    unittest.main()
