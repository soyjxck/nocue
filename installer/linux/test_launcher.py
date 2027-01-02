#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the launcher with stand-ins for the service and the window. Nothing of noCUE itself runs here."""
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import unittest

LAUNCHER = Path(__file__).resolve().with_name("nocue")
# Both write down what happens to them. The service takes its lock before binding its socket.
SERVICE = """#!{python}
import fcntl, os, signal, socket, sys, time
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
listener = socket.socket(socket.AF_UNIX)
try:
    listener.bind(bytes(1) + os.environ["TEST_NAME"].encode())
except OSError:
    note("bind failed")
    time.sleep(0.7)
    sys.exit(1)
time.sleep(float(os.environ.get("WAIT_TO_LISTEN", 0)))
listener.listen()
note("listening")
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
        folder = TemporaryDirectory(dir=Path.cwd())
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        # Give the stand-ins a private address. A test must never claim the real monitor's socket.
        tag = f"noCUE.Test.{self.folder.name}"
        self.address = f"nocue.1001.{tag}"
        launcher = self.folder / "nocue"
        launcher.write_text(LAUNCHER.read_text().replace("noCUE.Service", tag))
        launcher.chmod(0o755)
        # Simulate both user IDs even in a rootless build container that reports UID 0.
        identity = '#!/bin/sh\necho "${TEST_UID:-1001}"\n'
        for name, text in ("nocue-service", SERVICE), ("nocue-app", WINDOW), ("id", identity):
            (self.folder / name).write_text(text.replace("{python}", sys.executable))
            (self.folder / name).chmod(0o755)

    def start(self, *args, launcher=None, **env):
        environment = dict(os.environ, TEST_NAME=self.address, TEST_UID="1001", DISPLAY=":test", WAYLAND_DISPLAY="")
        environment.update(env)
        environment["PATH"] = f"{self.folder}:{environment['PATH']}"
        process = subprocess.Popen([launcher or self.folder / "nocue", *args], cwd=self.folder, env=environment,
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
            self.assertEqual(self.events(), ["service " + " ".join(args), "listening", "window ", "service stopped"])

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
                self.assertEqual(sorted(self.events()[3:]), ["service stopped", "window stopped"])

    def test_no_window_opens_beside_another_service_however_late_this_one_notices(self):
        for late in "0", "1":
            process = self.start(TAKEN="1", SLOW=late)
            self.assertNotEqual(process.wait(10), 0)
            self.assertIn("already running", process.stderr.read())
        self.assertEqual(self.events(), [])

    def test_a_slow_service_is_waited_for(self):
        self.assertEqual(self.start(SLOW="1", WAIT_TO_LISTEN="0.5").wait(10), 0)
        self.assertEqual(self.events(), ["service ", "listening", "window ", "service stopped"])

    def test_another_listener_with_a_different_state_lock_never_gets_the_window(self):
        with socket.socket(socket.AF_UNIX) as existing:
            existing.bind(b"\0" + self.address.encode())
            existing.listen()
            self.assertNotEqual(self.start("--no-hardware").wait(10), 0)
        self.assertEqual(self.events(), ["service --no-hardware", "bind failed"])

    def test_links_and_path_lookups_use_the_programs_beside_the_launcher(self):
        links = self.folder / "my desktop"
        links.mkdir()
        link = links / "noCUE shortcut"
        link.symlink_to("../nocue")
        self.assertEqual(self.start("--demo", launcher=link).wait(10), 0)
        path = f"{links}:{os.environ['PATH']}"
        self.assertEqual(self.start("--no-hardware", launcher=link.name, PATH=path).wait(10), 0)
        self.assertEqual(self.events(), ["window --demo", "service --no-hardware", "listening", "window ", "service stopped"])

    def test_no_display_is_reported_before_starting_the_monitor(self):
        process = self.start(DISPLAY="")
        self.assertNotEqual(process.wait(10), 0)
        self.assertIn("Wayland or X11", process.stderr.read())
        self.assertEqual(self.events(), [])

    def test_root_is_refused_before_starting_the_monitor(self):
        process = self.start(TEST_UID="0")
        self.assertNotEqual(process.wait(10), 0)
        self.assertIn("desktop user", process.stderr.read())
        self.assertEqual(self.events(), [])

    def test_the_demo_starts_no_service(self):
        for args in ("--demo",), ("--demo", "--full"):
            self.assertEqual(self.start(*args).wait(10), 0)
        self.assertEqual(self.events(), ["window --demo", "window --demo --full"])
        self.assertEqual(self.start("--full").wait(10), 2)


if __name__ == "__main__":
    unittest.main()
