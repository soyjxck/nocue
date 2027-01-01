# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for the manual Windows Stream Deck distribution."""

from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

SOURCE = Path(__file__).resolve().parents[1]
OUTPUT = SOURCE.parents[1] / "artifacts" / "stream-deck"
sys.path.insert(0, str(SOURCE))
import pack_manual as pack


class ManualPackage(unittest.TestCase):
    def working_directory(self):
        OUTPUT.mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=OUTPUT)
        self.addCleanup(temp.cleanup)
        return Path(temp.name)

    def test_repeatable_and_complete(self):
        name, data = pack.bundle()
        self.assertEqual((name, data), pack.bundle())
        version = json.loads((pack.PLUGIN / "manifest.json").read_bytes())["Version"]
        self.assertEqual(name, f"noCUE-stream-deck-{version}-manual.zip")
        with ZipFile(BytesIO(data)) as archive:
            self.assertIsNone(archive.testzip())
            runtime = {path.relative_to(SOURCE).as_posix(): path.read_bytes()
                       for path in pack.PLUGIN.rglob("*") if path.is_file()}
            self.assertEqual(archive.namelist(), sorted([*runtime, "INSTALL.txt"]))
            for entry, content in runtime.items():
                self.assertEqual(archive.read(entry), content)
            guide = archive.read("INSTALL.txt").decode("utf-8-sig")
            for text in (pack.FOLDER, "manual", r"%APPDATA%\Elgato\StreamDeck\Plugins", "Dashboard and API"):
                self.assertIn(text, guide)

    def test_unlisted_files_are_never_shipped(self):
        original = pack.bundle()
        copy = shutil.copytree(pack.PLUGIN, self.working_directory() / pack.FOLDER)
        (copy / "ui" / "local.log").write_bytes(b"not part of the plugin")
        with patch.object(pack, "PLUGIN", copy):
            self.assertEqual(pack.bundle(), original)

    def test_missing_or_empty_runtime_files_fail(self):
        copy = shutil.copytree(pack.PLUGIN, self.working_directory() / pack.FOLDER)
        asset = copy / "images" / "lighting-key.svg"
        with patch.object(pack, "PLUGIN", copy):
            asset.write_bytes(b"")
            with self.assertRaises(ValueError):
                pack.bundle()
            asset.unlink()
            with self.assertRaises(FileNotFoundError):
                pack.bundle()

    def test_manifest_mismatches_fail(self):
        manifest = (pack.PLUGIN / "manifest.json").read_bytes()
        for key, value in (
            ("UUID", "other.plugin"), ("CodePath", "../plugin.mjs"),
            ("PropertyInspectorPath", "missing.html"), ("CategoryIcon", "images/unknown"),
            ("Version", "0.1"), ("Version", "0.1.2.3/../other"),
            ("Nodejs", {"Version": "22"}), ("Software", {"MinimumVersion": "8.0"}),
        ):
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                changed = json.loads(manifest) | {key: value}
                pack.validate({"manifest.json": json.dumps(changed).encode()})
        actions = json.loads(manifest)["Actions"]
        for changed in (actions[:-1], actions + actions[:1],
                        [actions[0] | {"States": [{"Image": "missing"}]}, *actions[1:]]):
            with self.assertRaises(ValueError):
                pack.validate({"manifest.json": json.dumps(json.loads(manifest) | {"Actions": changed}).encode()})

    def test_build_and_verify_refuse_changed_archives(self):
        dest = self.working_directory()
        name, data = pack.bundle()
        path = dest / name
        with patch.object(sys, "argv", ["pack_manual.py", "--output", str(dest)]), redirect_stdout(StringIO()):
            pack.main()
            pack.main()
            pack.verify(path, data)
            altered = data[:-1] + bytes([data[-1] ^ 1])
            path.write_bytes(altered)
            with self.assertRaises(ValueError):
                pack.verify(path, data)
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit) as error:
                pack.main()
            self.assertEqual(error.exception.code, 2)
            self.assertEqual(path.read_bytes(), altered)


if __name__ == "__main__":
    unittest.main()
