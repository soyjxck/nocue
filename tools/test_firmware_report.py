# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for the research report. No USB or network dependencies."""
from datetime import date
import gzip
import json
import lzma
import unittest

import firmware_report as report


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


if __name__ == "__main__":
    unittest.main()
