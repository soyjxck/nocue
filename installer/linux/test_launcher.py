#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the launcher with stand-ins for the service and the window. Nothing of noCUE itself runs here."""
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import unittest

LAUNCHER = Path(__file__).resolve().with_name("nocue")
# Both write down what happens to them. The service takes its lock the way the real one does, or finds out late that another one has it.
SERVICE = """#!{python}
import fcntl, os, signal, sys, time
def note(text):
    with open("events", "a") as f: print(text, file=f)
def stop(*_):
    note("service stopped")
    sys.exit(0)
signal.signal(signal.SIGTERM, stop)
time.sleep(float(os.environ.get("SLOW", 0)))
if os.environ.get("TAKEN"): sys.exit(1)
lock = open("lock", "w")
fcntl.flock(lock, fcntl.LOCK_EX)
note("service " + " ".join(sys.argv[1:]))
while True: signal.pause()
"""
WINDOW = """#!{python}
import os, signal, sys, time
def note(text):
    with open("events", "a") as f: print(text, file=f)
def stop(*_):
    note("window stopped")
    sys.exit(0)
signal.signal(signal.SIGTERM, stop)
note("window " + " ".join(sys.argv[1:]))
time.sleep(float(os.environ.get("OPEN", 0)))
sys.exit(int(os.environ.get("CODE", 0)))
"""


class Launcher(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        shutil.copy(LAUNCHER, self.folder / "nocue")
        for name, text in ("nocue-service", SERVICE), ("noCUE", WINDOW):
            (self.folder / name).write_text(text.replace("{python}", sys.executable))
            (self.folder / name).chmod(0o755)

    def start(self, *args, **env):
        process = subprocess.Popen(["sh", self.folder / "nocue", *args], cwd=self.folder, env=dict(os.environ, **env),
                                   stderr=subprocess.PIPE, text=True, start_new_session=True)
        self.addCleanup(process.stderr.close)
        self.addCleanup(self.end, process)
        return process

    def end(self, process):
        # Whatever a launcher that failed has left behind.
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()

    def events(self):
        path = self.folder / "events"
        return path.read_text().splitlines() if path.exists() else []

    def until(self, event):
        end = time.monotonic() + 10
        while event not in self.events():
            self.assertLess(time.monotonic(), end, self.events())
            time.sleep(0.02)

    def test_closing_the_window_ends_the_session(self):
        for args in (), ("--no-hardware",):
            (self.folder / "events").unlink(missing_ok=True)
            self.assertEqual(self.start(*args).wait(10), 0)
            self.assertEqual(self.events(), ["service " + " ".join(args), "window ", "service stopped"])

    def test_a_window_that_fails_says_so_and_ends_the_session(self):
        self.assertEqual(self.start(CODE="3").wait(10), 3)
        self.assertEqual(self.events()[-1], "service stopped")

    def test_signals_end_the_window_and_the_service_at_once(self):
        for sign in signal.SIGTERM, signal.SIGHUP, signal.SIGINT:
            with self.subTest(sign.name):
                (self.folder / "events").unlink(missing_ok=True)
                process = self.start(OPEN="30")
                self.until("window ")
                process.send_signal(sign)
                self.assertNotEqual(process.wait(5), 0)
                self.assertEqual(sorted(self.events()[2:]), ["service stopped", "window stopped"])

    def test_no_window_opens_beside_another_service_however_late_this_one_notices(self):
        for late in "0", "1":
            process = self.start(TAKEN="1", SLOW=late)
            self.assertNotEqual(process.wait(10), 0)
            self.assertIn("already running", process.stderr.read())
        self.assertEqual(self.events(), [])

    def test_a_slow_service_is_waited_for(self):
        self.assertEqual(self.start(SLOW="1").wait(10), 0)
        self.assertEqual(self.events(), ["service ", "window ", "service stopped"])

    def test_the_demo_starts_no_service(self):
        for args in ("--demo",), ("--demo", "--full"):
            self.assertEqual(self.start(*args).wait(10), 0)
        self.assertEqual(self.events(), ["window --demo", "window --demo --full"])
        self.assertEqual(self.start("--full").wait(10), 2)


if __name__ == "__main__":
    unittest.main()
