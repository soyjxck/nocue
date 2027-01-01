# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise installed companion paths without starting Setup or accessing devices."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[1]
# Only data copied from the checkout. Skip binaries, generated licences and setup helpers.
SOURCE = re.compile(
    r'Source: "\.\.\\([^"]+)"; DestDir: "\{app\}([^"]*)"; (?:DestName: "([^"]+)"; )?Flags: ignoreversion$'
)


class Links(HTMLParser):
    def __init__(self):
        super().__init__()
        self.paths = set()
        self.ids = set()
        self.anchors = set()

    def handle_starttag(self, tag, attrs):
        props = dict(attrs)
        if "id" in props:
            self.ids.add(props["id"])
        for key in ("href", "src"):
            value = props.get(key)
            if not value:
                continue
            if value.startswith("#"):
                self.anchors.add(value[1:])
            elif not value.startswith(("http:", "https:", "data:")):
                self.paths.add(value)


class Companions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        staged = tempfile.TemporaryDirectory(dir=target, prefix="noCUE installed ")
        cls.addClassCleanup(staged.cleanup)
        cls.folder = Path(staged.name).resolve()
        for name in ("noCUE.iss", "integrations.iss"):
            for line in (ROOT / "installer" / name).read_text(encoding="utf-8").splitlines():
                match = SOURCE.fullmatch(line)
                if not match:
                    if name == "integrations.iss" and line.strip() and not line.startswith(";"):
                        raise ValueError(line)
                    continue
                src = (ROOT / match[1].replace("\\", "/")).resolve()
                nested = match[2].lstrip("\\").replace("\\", "/")
                dest = (cls.folder / nested / (match[3] or src.name)).resolve()
                if not src.is_relative_to(ROOT) or not dest.is_relative_to(cls.folder) or dest.exists():
                    raise ValueError(line)
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dest)

    def invoke(self, *args):
        return subprocess.check_output(
            [sys.executable, "-B", "-X", "utf8", *args], cwd=self.folder, timeout=20, text=True, encoding="utf-8"
        )

    def test_guide_links_and_editor_assets(self):
        hub = self.folder / "integrations"
        self.assertTrue((hub / "index.html").is_file())
        for page in hub.rglob("*.html"):
            with self.subTest(page=page.relative_to(hub)):
                doc = Links()
                doc.feed(page.read_text(encoding="utf-8"))
                self.assertFalse(doc.anchors - doc.ids)
                for path in doc.paths:
                    target = (page.parent / path).resolve()
                    self.assertTrue(target.is_relative_to(self.folder) and target.is_file(), path)

    def test_offline_firmware_lookup(self):
        for pid, route in (("1BAC", "nocue-handoff"), ("2B0D", "nocue-handoff"), ("2B0E", "nocue-handoff"),
                           ("2B0F", "read-only"), ("1BC6", "vendor-list"), ("0C32", "read-only")):
            data = self.invoke("-m", "integrations.firmware.check", "--pid", pid, "--json")
            self.assertIn(route, data)
            self.assertIsInstance(json.loads(data), dict)

    def test_home_assistant_repack_with_installed_licence(self):
        name = self.invoke("integrations/home-assistant/package_nocue.py", "output").strip()
        with zipfile.ZipFile(self.folder / name) as archive:
            self.assertIsNone(archive.testzip())
            self.assertTrue(all(p.startswith("custom_components/nocue/") for p in archive.namelist()))
            self.assertEqual(archive.read("custom_components/nocue/LICENSE"), (ROOT / "LICENSE").read_bytes())


if __name__ == "__main__":
    unittest.main()
