# SPDX-License-Identifier: GPL-3.0-or-later
"""End-to-end community workflow. Only a demo and a unique fake pipe are used."""
import json
from pathlib import Path
import subprocess as sp
from tempfile import TemporaryDirectory
import unittest

from test_control import ARGS, DEBUG, ENV, PIPE, ROOT, lines, send

CTL = DEBUG / "nocuectl.exe"
REVIEW = """
const api = require('./integrations/community/report.js');
const readings = api.parse(require('fs').readFileSync(0, 'utf8'));
const report = api.select(readings, 0, '0C32', 'internal', [{test:'telemetry',result:'pass'}]);
process.stdout.write(JSON.stringify(report));
"""


class Community(unittest.TestCase):
    def test_copy_review_replay(self):
        raw = sp.check_output([CTL, "--json", "--demo", "community"], timeout=15)
        self.assertEqual(len(json.loads(raw)["devices"]), 2)
        payload = sp.check_output(["node", "-e", REVIEW], input=raw, cwd=ROOT, timeout=10)
        data = json.loads(payload)
        self.assertEqual(data["source"], "simulation")
        self.assertEqual(data["device"]["coolantC"], 34.5)
        self.assertNotIn("devices", data)
        with TemporaryDirectory(dir=DEBUG) as folder:
            path = Path(folder) / "reviewed report.json"
            path.write_bytes(payload)
            for key in ("devices", "status", "sensors", "channels", "zones"):
                replay = json.loads(sp.check_output([CTL, "--json", "replay", path, key], timeout=10))
                self.assertFalse(replay["replay"]["verified"])
                self.assertTrue(replay["replay"]["offline"])
                self.assertEqual(replay["replay"]["pid"], "0C32")
                if key == "channels":
                    self.assertEqual([c["rpm"] for c in replay["view"]["channels"]], [2350, 1100, 1100, 1100, 850, 850, 850])
                if key == "zones":
                    self.assertEqual(replay["view"]["zones"], [{"name":"Ring 0", "shape":"ring", "leds":12}])
            with sp.Popen([DEBUG / "fake-pc.exe", "--replay", path, "60"], env=ENV,
                          stdin=sp.PIPE, stdout=sp.PIPE, encoding="utf-8") as pc:
                try:
                    self.assertEqual(lines(pc.stdout)(), PIPE)
                    status = json.loads(sp.check_output([*ARGS, "status"], env=ENV, timeout=12))
                    self.assertEqual(status["alerts"][0]["level"], "info")
                    self.assertIn("replay", status["alerts"][0]["message"].lower())
                    self.assertEqual(status["channels"][0]["rpm"], 2350)
                    captured = json.loads(sp.check_output([*ARGS, "community"], env=ENV, timeout=12))
                    self.assertEqual(captured["source"], "simulation")
                    self.assertEqual(len(captured["devices"]), 1)
                    self.assertEqual(captured["devices"][0]["coolantC"], 34.5)
                    rejected = sp.run([*ARGS, "set", "brightness", "10"], env=ENV, capture_output=True, timeout=12)
                    self.assertNotEqual(rejected.returncode, 0)
                    self.assertIn(b"replay", rejected.stderr.lower())
                finally:
                    if pc.poll() is None:
                        send(pc, "quit")
                        pc.wait(timeout=10)
            path.write_bytes(raw)
            bad = sp.run([CTL, "replay", path], capture_output=True, timeout=10)
            self.assertNotEqual(bad.returncode, 0)
            self.assertFalse(bad.stdout)


if __name__ == "__main__":
    unittest.main()
