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
        guide = Links()
        guide.feed((hub / "index.html").read_text(encoding="utf-8"))
        for name in ("community", "platinum", "psu", "slipstream"):
            self.assertIn(name + "/index.html", guide.paths)
        for page in hub.rglob("*.html"):
            with self.subTest(page=page.relative_to(hub)):
                doc = Links()
                doc.feed(page.read_text(encoding="utf-8"))
                self.assertFalse(doc.anchors - doc.ids)
                for path in doc.paths:
                    filename, _, fragment = path.partition("#")
                    target = (page.parent / filename).resolve()
                    self.assertTrue(target.is_relative_to(self.folder) and target.is_file(), path)
                    if fragment:
                        linked = Links()
                        linked.feed(target.read_text(encoding="utf-8"))
                        self.assertIn(fragment, linked.ids, path)

    def test_offline_slot_converter_and_plugin_sources_are_complete(self):
        self.assertIn("--slot", self.invoke("integrations/platinum/inspect_slot.py", "--help"))
        for name in ("setup.ps1", "build.ps1", "src/NoCuePlugin.cs"):
            self.assertTrue((self.folder / "integrations/fan-control" / name).is_file())

    def test_installed_migration_can_load_cooling_and_preview_an_export(self):
        tool = "integrations/migration/migrate.py"
        self.assertIn("--curves", self.invoke(tool, "--help"))
        fixture = ROOT / "integrations/migration/fixtures/desk.cueprofile"
        preview = json.loads(self.invoke(tool, str(fixture)))
        self.assertEqual(preview["items"]["L1"]["effect"]["colors"], ["#0080FF"])
        self.assertEqual(preview["items"]["K1"]["playback"], ["down F13", "wait 45 ms", "up F13"])

    def test_offline_firmware_lookup(self):
        self.assertIn("--inventory", self.invoke("-m", "integrations.firmware.fwupdtool", "--help"))
        help_text = self.invoke("-m", "integrations.firmware.update", "--help")
        self.assertTrue((self.folder / "integrations/firmware/windows_usb.py").is_file())
        self.assertTrue((self.folder / "integrations/firmware/payload.py").is_file())
        for flag in ("--check", "--nocue", "--install", "--prepare", "--prepared", "--verify", "--audit"):
            self.assertIn(flag, help_text)
        for pid, route in (("1BAC", "nocue-handoff"), ("2B0D", "nocue-handoff"), ("2B0E", "nocue-handoff"),
                           ("2B0C", "web-hub-guide"), ("2B31", "web-hub-guide"),
                           ("2B0F", "web-hub-guide"), ("1BC6", "vendor-list"), ("0C32", "read-only")):
            data = self.invoke("-m", "integrations.firmware.check", "--pid", pid, "--json")
            result = json.loads(data)
            self.assertEqual(result["action"], route)
            self.assertIs(result["native_write"], False)
        for pid in ("2B02", "2B0F", "2B21"):
            guide = json.loads(self.invoke("-m", "integrations.firmware.check", "--pid", pid, "--pair", "--json"))
            self.assertEqual(guide["action"], "pair-keyboard-guide")
            self.assertIn("pairing watch " + pid, " ".join(guide["steps"]))
            self.assertIs(guide["native_write"], False)

    def test_k65_uses_its_own_adapter_sequence(self):
        for pid in ("2B10", "2B11", "2B23"):
            guide = json.loads(self.invoke("-m", "integrations.firmware.check", "--pid", pid, "--pair", "--json"))
            self.assertEqual(guide["action"], "pair-keyboard-guide")
            steps = " ".join(guide["steps"])
            self.assertLess(steps.index("adapter unplugged"), steps.index("Fn + Delete for three seconds"))
            self.assertLess(steps.index("Fn + Delete"), steps.index("Insert the adapter"))
            self.assertIn("120 seconds", steps)
            self.assertNotIn("pairing watch", steps)
            self.assertIs(guide["native_write"], False)

    def test_installed_ironclaw_tool_help_offline(self):
        help_text = self.invoke("-m", "integrations.slipstream.ironclaw", "--help")
        self.assertIn("--check", help_text)
        self.assertIn("--repair", help_text)
        self.assertTrue((self.folder / "integrations/slipstream/README.md").is_file())

    def test_installed_limits_and_recovery_references_are_available_offline(self):
        guide = self.folder / "docs/BLOCKERS.md"
        references = re.findall(r"\]\(([^)#]+)", guide.read_text(encoding="utf-8"))
        self.assertTrue(references)
        for name in references:
            if not name.startswith("https://"):
                target = (guide.parent / name).resolve()
                self.assertTrue(target.is_relative_to(self.folder) and target.is_file(), name)

    def test_installed_board_inspector_includes_simulation_and_headers(self):
        folder = self.folder / "integrations/board-pwm"
        for part in ("README.md", "inspect.hpp", "main.cpp", "tests/fake.hpp", "tests/simulation.cpp"):
            self.assertTrue((folder / part).is_file(), part)

    def test_settings_shortcuts_have_installed_targets(self):
        for page in ("index.html", "audio/index.html", "keyboard/onboard.html"):
            self.assertTrue((self.folder / "integrations" / page).is_file(), page)
        setup = (ROOT / "installer/noCUE.iss").read_text(encoding="utf-8")
        self.assertIn(r'Source: "{#Stage}\nocue-audio.exe"; DestDir: "{app}"', setup)
        self.assertIn(r'Filename: "{app}\nocue-audio.exe"', setup)

    def test_home_assistant_repack_with_installed_licence(self):
        name = self.invoke("integrations/home-assistant/package_nocue.py", "output").strip()
        with zipfile.ZipFile(self.folder / name) as archive:
            self.assertIsNone(archive.testzip())
            self.assertTrue(all(p.startswith("custom_components/nocue/") for p in archive.namelist()))
            self.assertEqual(archive.read("custom_components/nocue/LICENSE"), (ROOT / "LICENSE").read_bytes())


    def test_installed_onboard_editor_has_a_complete_offline_demo(self):
        folder = self.folder / "integrations/keyboard"
        self.assertTrue((folder / "onboard_hid.py").is_file())
        self.assertTrue((folder / "onboard.html").is_file())
        for pid in ("1B11", "1B13", "1B15", "1B17", "1B20", "1B33", "1B37", "1B38", "1B39",
                    "1B3F", "1B40", "1B44", "1B4F"):
            for slot in ((1, 2, 3) if pid == "1B11" else (1,)):
                filename = f"{pid}-{slot}.json"
                self.invoke("integrations/keyboard/onboard.py", "demo", pid, str(slot), filename)
                data = json.loads((self.folder / filename).read_text(encoding="utf-8"))
                self.assertEqual((data["pid"], data["slot"], len(data["colors"])), (pid, slot, 144))
                self.assertEqual(data["names"]["slot"], f"Mode {slot}")
        for pid, zones in (("1B1E", 4), ("1B2E", 2), ("1B12", 2), ("1B14", 3), ("1B19", 3),
                           ("1B2F", 3), ("1B32", 3)):
            self.invoke("integrations/keyboard/onboard.py", "demo", pid, "1", f"{pid}.json")
            mouse = json.loads((self.folder / f"{pid}.json").read_text(encoding="utf-8"))
            self.assertEqual(len(mouse["mouse"]["stages"]), 6)
            self.assertEqual(len(mouse["colors"]), zones + 6)
        page = (folder / "onboard.html").read_text(encoding="utf-8")
        fixtures = dict(re.findall(r'<script type="application/json" id="(\w+)">(.*?)</script>', page, re.DOTALL))
        for key, backup in (("keyboardData", "1B11-3.json"), ("mouseData", "1B2E.json")):
            source = json.loads((self.folder / backup).read_text(encoding="utf-8"))
            self.assertEqual(source.pop("device"), "0" * 64)
            self.assertEqual(source.pop("profile"), "0" * 64)
            self.assertEqual(set(source.pop("colors")), {"#194853"})
            self.assertEqual(json.loads(fixtures[key]), source)


if __name__ == "__main__":
    unittest.main()
