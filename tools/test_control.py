# SPDX-License-Identifier: GPL-3.0-or-later
"""End-to-end CLI and MCP tests with the debug-only simulator pipe."""
import csv
import json
import os
from pathlib import Path
from queue import Queue
import re
import subprocess as sp
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from integrations.firmware import check

DEBUG = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug"
CTL, FAKE_PC = (DEBUG / (name + (".exe" if os.name == "nt" else "")) for name in ("nocuectl", "fake-pc"))
ARGS = [CTL, "--json", "--simulated"]
PIPE = "noCUE.Fake." + uuid4().hex
ENV = dict(os.environ, NOCUE_PIPE=PIPE)


def lines(stream):
    q = Queue()

    def read():
        for line in stream:
            q.put(line.rstrip())
        q.put(None)

    Thread(target=read, daemon=True).start()
    return lambda: q.get(timeout=15)


def send(process, text):
    print(text, file=process.stdin, flush=True)


def pairing_guides(read):
    with (ROOT / "crates/known/devices.csv").open(encoding="utf-8-sig", newline="") as source:
        cables = {r["pid"]: r for r in csv.DictReader(source)
                  if r["vid"] == "1B1C" and r["connection"] == "USB cable"}
    reviewed = set()
    for pid, row in cables.items():
        guide = read("pairing", pids=[pid.lower()])["pairing"]
        device, = guide["devices"]
        assert guide["source"] == "offline" and device["pid"] == pid
        if guide["action"] == "hold":
            assert device["model"] is None
            continue
        reviewed.add(pid)
        assert (device["model"], device["kind"]) == (row["name"], row["kind"]), guide
        assert device["multipoint"] == (pid in check.MULTI_KIND)
        if pid in check.MULTI_KIND or pid in check.RF_KEYS or pid in check.HUB_MICE:
            assert guide["action"] == check.pairing([pid])[0]
        assert ("start the watch" in " ".join(guide["steps"])) == (pid in check.RF_KEYS), pid
        if pid in check.RF_KEYS:
            assert "free of noCUE" not in " ".join(guide["steps"]), pid
        bt = read("pairing", pids=[pid], mode="bluetooth")["pairing"]
        assert bt["action"] == ("pair-bluetooth-guide" if device["bluetooth"] else "hold")
    assert len(reviewed) == 36 and set(check.MULTI_KIND).union(check.RF_KEYS, check.HUB_MICE) <= reviewed
    for mode, pids, expected in [
        ("receiver", ["2B02"], "pair-keyboard-guide"),
        ("receiver", ["1B6E", "1B98", "0A69"], "pair-multipoint-guide"),
        ("bluetooth", ["2B0F"], "pair-bluetooth-guide"),
        ("receiver", ["2B43"], "pair-utility-guide"),
        ("receiver", ["1BA6"], "hold"),
        ("receiver", ["1B98", "1B5E"], "hold"),
        ("bluetooth", ["1B6E", "1B98"], "hold"),
    ]:
        args = [CTL, "--demo", "--json", "pairing", mode, *pids]
        cli = json.loads(sp.check_output(args, env=ENV, timeout=15))
        assert cli == read("pairing", mode=mode, pids=pids)
        assert cli["pairing"]["action"] == expected
    print("Checked offline guides against cable IDs, the Python reference and CLI output")


def pairing_watch(pc, read):
    """Advance the fake receiver only when the actual watcher has reached each phase."""
    def public(text):
        assert "WATCH_PRIVATE" not in text and "radio.new." not in text, "Private pairing data in output"
        return text

    def wait_slot(expected):
        deadline = time.monotonic() + 15
        while True:
            view = read("pairing")["pairing"]
            public(json.dumps(view))
            receivers = view["receivers"]
            if len(receivers) == 1:
                receiver, = receivers
                slots = receiver["slots"]
                if receiver["listReadable"] and receiver["receiverConnected"]:
                    if expected is None and receiver["paired"] is False and not slots:
                        return
                    if expected is not None and len(slots) == 1:
                        slot, = slots
                        assert slot["pid"] == "2B02" and slot["slot"] == 1
                        if (slot["association"], slot["connected"]) == expected:
                            return
            assert time.monotonic() < deadline, view
            time.sleep(0.2)

    def refuse(args, reason):
        result = sp.run(args, env=ENV, capture_output=True, encoding="utf-8", timeout=15)
        assert result.returncode == 1 and not public(result.stdout), "Watch unexpectedly succeeded"
        assert reason in public(result.stderr), result.stderr

    assert read("pairing")["pairing"]["receivers"] == [], "Receiver must be opt-in"
    command = ["pairing", "watch", "2B02"]
    refuse([CTL, "--demo", "--json", *command], "requires a live service")
    send(pc, "receiver empty")
    wait_slot(None)
    with sp.Popen([*ARGS, *command], stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.PIPE,
                  encoding="utf-8", env=ENV) as watch:
        feedback = lines(watch.stderr)

        def wait_for(message):
            for _ in range(8):
                line = feedback()
                assert line is not None, f"Watch exited before {message}"
                if message in public(line):
                    return
            raise AssertionError(f"Watch never reported {message}")

        try:
            wait_for("Watching for a new pairing")
            send(pc, "receiver observed")
            wait_for("New keyboard observed")
            wait_slot(("observed", True))
            assert watch.poll() is None, "An observation alone cannot confirm a pairing"
            send(pc, "receiver confirmed")
            assert watch.wait(timeout=15) == 0
            assert json.loads(public(watch.stdout.read())) == {"pairing": {
                "source": "watch", "pid": "2B02", "model": "K70 CORE TKL WIRELESS",
                "slot": 1, "association": "confirmed", "connected": True,
            }}
            while (line := feedback()) is not None:
                public(line)
        finally:
            if watch.poll() is None:
                watch.kill()
                watch.wait(timeout=5)
    wait_slot(("confirmed", True))
    send(pc, "receiver asleep")
    wait_slot(("confirmed", False))
    send(pc, "receiver existing")
    wait_slot((None, True))
    refuse([*ARGS, *command], "already exists")
    send(pc, "receiver out")
    print("Fresh receiver pairing verified through the debug pipe, existing link and demo refused")


def exercise(pc, mcp):
    output = lines(mcp.stdout)
    seq = 0

    def call(method, **params):
        nonlocal seq
        seq += 1
        send(mcp, json.dumps(dict(jsonrpc="2.0", method=method, id=seq, params=params)))
        message = json.loads(output())
        assert message["id"] == seq, message
        return message

    def read(name, **arguments):
        result = call("tools/call", name="nocue_" + name, arguments=arguments)["result"]
        assert not result["isError"], result
        assert json.loads(result["content"][0]["text"]) == result["structuredContent"]
        return result["structuredContent"]

    version = "2025-11-25"
    init = call("initialize", protocolVersion=version, capabilities={}, clientInfo=dict(name="test", version="1"))
    assert init["result"]["protocolVersion"] == version
    send(mcp, json.dumps(dict(jsonrpc="2.0", method="notifications/initialized")))
    tools = call("tools/list")["result"]["tools"]
    assert len(tools) == 16 and all(t["annotations"]["readOnlyHint"] for t in tools)
    assert call("tools/call", name="nocue_set_brightness", arguments={"percent": 25})["error"]["code"] == -32602
    assert call("tools/call", name="nocue_set_lcd", arguments={"enabled": False})["error"]["code"] == -32602
    assert call("tools/call", name="nocue_pair")["error"]["code"] == -32602
    for invalid in [{"mode": "receiver"}, {"pids": []}, {"pids": ["2B02"], "apply": True}, {"pids": ["+123"]}]:
        assert call("tools/call", name="nocue_pairing", arguments=invalid)["result"]["isError"]
    print("Read-only session, sixteen tools, changes refused")
    groups = read("groups")
    assert isinstance(groups["groups"], list) and "deviceId" not in json.dumps(groups)
    assert all(g["spinning"] <= g["configured"] == len(g["fans"]) for g in groups["groups"])
    status = read("status")
    assert status["coolantC"] and any(c["rpm"] for c in status["channels"]), status
    assert read("sensors")["sensors"]
    devices = read("devices")
    assert "deviceId" not in json.dumps(devices)
    firmware = json.loads(sp.check_output([*ARGS, "firmware"], env=ENV, timeout=15))
    assert devices["firmwareCheck"] == firmware
    assert read("firmware") == firmware
    lookup = json.loads(sp.check_output([*ARGS, "firmware", "1BAC", "1.6.26"], env=ENV, timeout=15))
    assert read("firmware", pid="1BAC", version="1.6.26") == lookup
    assert lookup["updateAvailable"] is None
    assert call("tools/call", name="nocue_firmware", arguments={"pid": "1BAC", "pause": True})["result"]["isError"]
    assert firmware["paused"] is False and firmware["beforePause"] is None
    assert call("tools/call", name="nocue_flash_firmware")["error"]["code"] == -32602
    pairing = json.loads(sp.check_output([*ARGS, "pairing"], env=ENV, timeout=15))
    assert pairing == read("pairing") and pairing["pairing"]["source"] == "snapshot"
    assert isinstance(pairing["pairing"]["receivers"], list)
    pairing_guides(read)
    pairing_watch(pc, read)
    print("Received telemetry for", len(status["channels"]), "channels")

    changed = sp.check_output([*ARGS, "set", "brightness", "65"], env=ENV, timeout=15)
    assert json.loads(changed)["accepted"]
    assert read("controls")["controls"]["brightness"] == 65
    assert any(p["selected"] for p in read("profiles")["profiles"])
    assert "criticalCoolantC" in read("settings")["settings"]
    assert "media" not in json.dumps(read("lcd"))
    for key, value, field, expected in [
        ("lcd-brightness", "62", "brightness", 62),
        ("lcd-face", "clock", "face", "clock"),
        ("lcd-rotation", "90", "rotation", 90),
    ]:
        assert json.loads(sp.check_output([*ARGS, "set", key, value], env=ENV, timeout=15))["accepted"]
        assert read("lcd")["lcd"][field] == expected
    zones = read("zones")["zones"]
    assert zones and all(re.fullmatch("z[0-9a-f]{16}", zone["id"]) for zone in zones)
    zone_id = zones[0]["id"]
    for change, expected in [(["set", "zone", zone_id, "gradient"], "gradient"), (["clear-zone", zone_id], None)]:
        assert json.loads(sp.check_output([*ARGS, *change], env=ENV, timeout=15))["accepted"]
        assert next(z for z in read("zones")["zones"] if z["id"] == zone_id)["effect"] == expected
    print("CLI adjustment visible in MCP")
    send(pc, "pump off")
    deadline = time.monotonic() + 23
    while True:
        time.sleep(1)
        state = read("diagnose")
        if state["alerts"] and state["cooling"].lower() in ("critical", "failsafe"):
            break
        assert time.monotonic() < deadline, state
    send(pc, "pump on")
    assert any(s["samples"] >= 2 for s in read("history")["history"].values())
    print("Simulated pump stop detected and temperature history collected")
    send(pc, "quit")
    pc.wait(timeout=10)
    assert call("tools/call", name="nocue_status")["result"]["isError"]
    assert call("tools/call", name="nocue_pairing")["result"]["isError"]
    assert read("pairing", pids=["2B02"])["pairing"]["action"] == "pair-keyboard-guide"
    print("Disconnected service refused stale readings")


def main():
    if not __debug__:
        raise RuntimeError("Assertions must be enabled")
    # The read-only Fan Control adapter is a separate implementation of the pipe.
    rust = (ROOT / "crates/ipc/src/wire.rs").read_text(encoding="utf-8")
    adapter = (ROOT / "integrations/fan-control/src/Wire.cs").read_text(encoding="utf-8")
    version = int(re.search(r"pub const VERSION: u16 = (\d+);", rust).group(1))
    hello = re.search(r'byte\[\] Hello = "([^\n"]+)"u8', adapter).group(1)
    assert hello.encode("ascii").decode("unicode_escape").encode("utf-8") == b"noCUE\0" + version.to_bytes(2, "little")
    rejected = sp.run([*ARGS, "status"], env=dict(ENV, NOCUE_PIPE="invalid"), capture_output=True, timeout=10)
    assert rejected.returncode and b"isolated" in rejected.stderr, "Build the current debug nocuectl first"
    opts = dict(stdin=sp.PIPE, stdout=sp.PIPE, encoding="utf-8", env=ENV)
    with TemporaryDirectory(dir=DEBUG) as folder:
        with sp.Popen([FAKE_PC, folder, "90"], **opts) as pc:
            try:
                # The host prints its console shutdown warning before starting IPC.
                output = lines(pc.stdout)
                for _ in range(5):
                    hello = output()
                    if hello in (None, PIPE):
                        break
                assert hello == PIPE, hello
                with sp.Popen([*ARGS, "mcp"], **opts) as mcp:
                    try:
                        exercise(pc, mcp)
                    finally:
                        mcp.stdin.close()
                        mcp.wait(timeout=10)
                assert mcp.returncode == 0
            finally:
                if pc.poll() is None:
                    send(pc, "quit")
                    pc.wait(timeout=10)


if __name__ == "__main__":
    main()
