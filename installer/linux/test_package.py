#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for the Linux package. No Cargo, devices, desktop or service needed."""
import configparser
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from licenses import ROOT, bundle, dependencies
from smoke import numeric_readings


class Package(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(dir=Path.cwd())
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.font = self.write("crates/app/ui/fonts/OFL-HostGrotesk.txt", "Font copyright\nOFL terms")

    def write(self, name, contents):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")
        return path

    def library(self, name, license_id="MIT"):
        manifest = self.write(name + "/Cargo.toml", "")
        return dict(name=name, version="1.0.0", source="registry", license=license_id, manifest_path=str(manifest))

    def test_tree_excludes_unlinked_crates_and_groups_duplicate_texts(self):
        app = dict(self.library("app"), source=None)
        packages = [app, self.library("one"), self.library("two"), self.library("unused")]
        tree = "app v1.0.0 (/project)\none v1.0.0 (git)\ntwo v1.0.0\none v1.0.0 (git) (*)"
        self.write("one/LICENSE-MIT", "Copyright contributors\nPermission granted.")
        self.write("two/licenses/MIT.txt", "Copyright contributors\n\nPermission granted.")
        self.write("two/NOTICE", "Extra notice")
        report = bundle(dependencies(packages, tree), self.root)
        self.assertEqual(report.count("Permission granted."), 1)
        for name in ("one 1.0.0", "two 1.0.0", "Extra notice", "Host Grotesk", "OFL terms"):
            self.assertIn(name, report)
        for name in ("app 1.0.0", "unused"):
            self.assertNotIn(name, report)

    def test_licence_file_and_git_link_are_resolved(self):
        package = dict(self.library("one"), license_file="terms.txt")
        self.write("one/terms.txt", "Terms of use.")
        self.write("one/LICENCE", "terms/LICENSE-MIT")
        target = self.write("one/terms/LICENSE-MIT", "Copyright holder\nMIT terms")
        report = bundle([package], self.root)
        self.assertIn("Terms of use.", report)
        self.assertIn("MIT terms", report)
        self.assertNotIn("terms/LICENSE", report)
        target.unlink()
        with self.assertRaisesRegex(ValueError, "unresolved"):
            bundle([package], self.root)
        self.write("one/LICENCE", "../LICENSE")
        self.write("LICENSE", "Text outside the package")
        with self.assertRaisesRegex(ValueError, "leaves"):
            bundle([package], self.root)

    def test_shader_credit_is_collected_from_the_git_checkout(self):
        self.write("checkout/.git", "test fixture")
        package = dict(self.library("checkout/crates/gpui"), name="gpui", source="git+fixture")
        self.write("checkout/crates/gpui/LICENSE", "../../LICENSE-APACHE")
        self.write("checkout/LICENSE-APACHE", "Apache terms\nCopyright Zed Industries")
        with self.assertRaisesRegex(ValueError, "rust-glass"):
            bundle([package], self.root)
        self.write("checkout/LICENSE-rust-glass", "MIT terms\nCopyright Mohammad Amara")
        report = bundle([package], self.root)
        self.assertEqual(report.count("Zed Industries"), 1)
        self.assertIn("Copyright Mohammad Amara", report)

    def test_standard_or_supplied_text_is_required_for_every_library(self):
        one = self.library("one", "MIT OR Apache-2.0")
        two = self.library("two", "Apache-2.0")
        self.write("two/LICENSE", "Apache License\nVersion 2.0\nTerms")
        self.assertIn("one 1.0.0", bundle([one, two], self.root))
        missing = self.library("missing", "MIT AND Apache-2.0")
        with self.assertRaisesRegex(ValueError, "missing 1.0.0"):
            bundle([one, two, missing], self.root)
        self.write("installer/licenses/missing.txt", "Combined terms")
        self.assertIn("Combined terms", bundle([missing], self.root))
        self.font.write_text("")
        with self.assertRaisesRegex(ValueError, "Empty"):
            bundle([two], self.root)

    def test_desktop_entry_names_the_packaged_launcher(self):
        entry = configparser.ConfigParser(interpolation=None)
        entry.read(ROOT / "installer/linux/nocue.desktop", encoding="utf-8")
        desktop = entry["Desktop Entry"]
        self.assertEqual(desktop["Exec"], "nocue")
        self.assertEqual(desktop["TryExec"], "nocue")
        self.assertTrue((ROOT / "docs/images" / (desktop["Icon"] + ".svg")).is_file())
        for action in desktop["Actions"].strip(";").split(";"):
            self.assertIn(entry[f"Desktop Action {action}"]["Exec"], ["nocue --demo", "nocue --no-hardware"])

    def test_smoke_counts_numeric_readings_only(self):
        self.assertEqual(numeric_readings([{"name": "fan", "value": None}] * 6), 0)
        values = [0, 950, 24.5, -1, None, "12", False, True, float("nan"), float("inf")]
        self.assertEqual(numeric_readings([{}, *({"value": v} for v in values)]), 4)


if __name__ == "__main__":
    unittest.main()
