#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the packaged Linux service and fake PC. No hardware discovery or raw access."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

bin_dir = Path(sys.argv[1] if len(sys.argv) > 1 else "artifacts/linux").resolve()
env = dict(os.environ, NOCUE_PIPE=f"noCUE.Fake.Linux{os.getpid()}")


def query(key, fake=False):
    args = [bin_dir / "nocuectl", "--json"]
    if fake:
        args.append("--simulated")
    return json.loads(subprocess.check_output([*args, key], env=env, timeout=10))


def stop(process):
    process.terminate()
    assert process.wait(15) == 0


def await_status(process, expected, seconds=12):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        assert process.poll() is None
        state = query("status", True)
        if state["cooling"] == expected:
            return state
        time.sleep(0.5)
    raise AssertionError(state)


with tempfile.TemporaryDirectory(dir=bin_dir.parent) as folder:
    env["XDG_STATE_HOME"] = folder
    service = [bin_dir / "nocue-service", "--no-hardware"]
    for iteration in range(2):
        process = subprocess.Popen(service, env=env)
        try:
            time.sleep(1)
            assert process.poll() is None, "Stop any running noCUE service before this test"
            assert query("devices")["devices"] == []
            empty = query("status")
            assert empty["channels"] == [] and empty["coolantC"] is None
            assert empty["cooling"] == "disconnected"
            if iteration == 0:
                duplicate = subprocess.run(service, env=env, timeout=6)
                assert duplicate.returncode != 0
                assert query("status") == empty
        finally:
            stop(process)
    print("Empty inventory, exclusive ownership, SIGTERM and restart passed", flush=True)
    pc = Path(folder) / "simulator"
    process = subprocess.Popen([bin_dir / "fake-pc", pc], env=env, stdin=subprocess.PIPE, text=True)
    try:
        time.sleep(2)
        assert len(await_status(process, "normal")["channels"]) == 7
        assert len(query("sensors", True)["sensors"]) >= 6
        for cmd, expected in [("pump off", "critical"), ("pump on", "normal"),
                              ("cooler out", "disconnected"), ("cooler in", "normal")]:
            print(cmd, file=process.stdin, flush=True)
            state = await_status(process, expected, 25)
            print(cmd, expected, flush=True)
            if cmd == "pump off":
                assert state["alerts"] and all(c["target"] == 100 for c in state["channels"])
            if cmd == "cooler out":
                assert not state["channels"]
        assert (pc / "screen.jpg").read_bytes().startswith(b"\xff\xd8")
    finally:
        stop(process)
    assert "Handed it back, and it has confirmed that" in (pc / "service.log").read_text()
    print("LCD output and confirmed simulated handback passed")
