#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the packaged Linux service and fake PC. No hardware discovery or raw access."""
import json
import math
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

bin_dir = Path(sys.argv[1] if len(sys.argv) > 1 else "artifacts/linux").resolve()
env = dict(os.environ, NOCUE_PIPE=f"noCUE.Fake.Linux{os.getpid()}")


def numeric_readings(sensors):
    values = (sensor.get("value") for sensor in sensors)
    return sum(type(value) in (int, float) and math.isfinite(value) for value in values)


def query(key, fake=False):
    args = [bin_dir / "nocuectl", "--json"]
    if fake:
        args.append("--simulated")
    return json.loads(subprocess.run([*args, key], env=env, timeout=10, check=True, capture_output=True).stdout)


def stop(process, sign=signal.SIGTERM):
    process.send_signal(sign)
    assert process.wait(15) == (-sign if sign == signal.SIGKILL else 0), (sign, process.returncode)


def await_status(process, expected, fake=True, seconds=25):
    seen, end = None, time.monotonic() + seconds
    while time.monotonic() < end:
        assert process.poll() is None, "Stop any running noCUE service before this test"
        try:
            seen = query("status", fake)
            if seen["cooling"] == expected:
                return seen
        except subprocess.CalledProcessError as error:
            # It isn't listening yet.
            seen = error.stderr
        time.sleep(0.2)
    raise AssertionError(f"Expected {expected}, got {seen}")


def smoke(folder):
    env["XDG_STATE_HOME"] = folder
    env["XDG_CONFIG_HOME"] = folder
    headless = dict(env)
    for name in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        headless.pop(name, None)
    window = subprocess.run([bin_dir / "nocue-app", "--demo"], env=headless, capture_output=True, text=True, timeout=10)
    assert window.returncode == 1 and "Wayland or X11" in window.stderr and "panicked" not in window.stderr, window
    service = [bin_dir / "nocue-service", "--no-hardware"]
    # Ctrl+C, a closed terminal, and at last a crash, which must not stand in the way of the next start.
    for ending in signal.SIGTERM, signal.SIGINT, signal.SIGHUP, signal.SIGKILL, signal.SIGTERM:
        process = subprocess.Popen(service, env=env)
        try:
            empty = await_status(process, "disconnected", fake=False)
            assert empty["channels"] == [] and empty["coolantC"] is None
            assert query("devices")["devices"] == []
            duplicate = subprocess.run(service, env=env, timeout=10, capture_output=True, text=True)
            assert duplicate.returncode != 0 and "Another noCUE is running already." in duplicate.stderr, duplicate
            assert query("status") == empty
            stop(process, ending)
        finally:
            process.kill()
            process.wait()
        print(f"Empty inventory, exclusive ownership and {ending.name} passed", flush=True)
    assert (Path(folder) / "nocue").stat().st_mode & 0o777 == 0o700
    pc = Path(folder) / "simulator"
    process = subprocess.Popen([bin_dir / "fake-pc", pc], env=env, stdin=subprocess.PIPE, text=True)
    try:
        assert len(await_status(process, "normal")["channels"]) == 7
        readings = numeric_readings(query("sensors", True)["sensors"])
        assert readings >= 6, f"Expected at least six numeric sensor readings, got {readings}"
        for cmd, expected in [("pump off", "critical"), ("pump on", "normal"),
                              ("cooler out", "disconnected"), ("cooler in", "normal")]:
            print(cmd, file=process.stdin, flush=True)
            state = await_status(process, expected)
            print(cmd, expected, flush=True)
            if cmd == "pump off":
                assert state["alerts"] and all(c["target"] == 100 for c in state["channels"])
            if cmd == "cooler out":
                assert not state["channels"]
        assert (pc / "screen.jpg").read_bytes().startswith(b"\xff\xd8")
        stop(process)
    finally:
        process.kill()
        process.wait()
    assert "Handed it back, and it has confirmed that" in (pc / "service.log").read_text()
    print("LCD output and confirmed simulated handback passed")


if __name__ == "__main__":
    # With nohup in front of this test, the service would rightly go on when its terminal closes.
    signal.signal(signal.SIGHUP, signal.SIG_DFL)
    notices = (bin_dir / "licenses.txt").read_text(encoding="utf-8")
    assert all(name in notices for name in ("gpui_platform_linux ", "rustix ", "Host Grotesk", "SIL OPEN FONT LICENSE",
                                            "Zed Industries", "Mohammad Amara"))
    assert (bin_dir / "nocue.desktop").is_file() and (bin_dir / "nocue.svg").is_file()
    assert not (bin_dir / "nocue").samefile(bin_dir / "nocue-app")
    with tempfile.TemporaryDirectory(dir=bin_dir.parent) as folder:
        smoke(folder)
