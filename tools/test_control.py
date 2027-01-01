# SPDX-License-Identifier: GPL-3.0-or-later
"""End-to-end CLI and MCP tests with the debug-only simulator pipe."""
import json
import os
from pathlib import Path
from queue import Queue
import re
import subprocess as sp
from tempfile import TemporaryDirectory
from threading import Thread
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
DEBUG = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug"
ARGS = [DEBUG / "nocuectl.exe", "--json", "--simulated"]
PIPE = "noCUE.Fake." + uuid4().hex
ENV = dict(os.environ, NOCUE_PIPE=PIPE)


def lines(process):
    q = Queue()

    def read():
        for line in process.stdout:
            q.put(line.rstrip())
        q.put(None)

    Thread(target=read, daemon=True).start()
    return lambda: q.get(timeout=15)


def send(process, text):
    print(text, file=process.stdin, flush=True)


def exercise(pc, mcp):
    output = lines(mcp)
    seq = 0

    def call(method, **params):
        nonlocal seq
        seq += 1
        send(mcp, json.dumps(dict(jsonrpc="2.0", method=method, id=seq, params=params)))
        message = json.loads(output())
        assert message["id"] == seq, message
        return message

    def read(name):
        result = call("tools/call", name="nocue_" + name)["result"]
        assert not result["isError"], result
        assert json.loads(result["content"][0]["text"]) == result["structuredContent"]
        return result["structuredContent"]

    version = "2025-11-25"
    init = call("initialize", protocolVersion=version, capabilities={}, clientInfo=dict(name="test", version="1"))
    assert init["result"]["protocolVersion"] == version
    send(mcp, json.dumps(dict(jsonrpc="2.0", method="notifications/initialized")))
    tools = call("tools/list")["result"]["tools"]
    assert len(tools) == 9 and all(t["annotations"]["readOnlyHint"] for t in tools)
    assert call("tools/call", name="nocue_set_brightness", arguments={"percent": 25})["error"]["code"] == -32602
    print("Read-only session, nine tools, change refused")
    status = read("status")
    assert status["coolantC"] and any(c["rpm"] for c in status["channels"]), status
    assert read("sensors")["sensors"]
    devices = read("devices")
    assert "deviceId" not in json.dumps(devices)
    firmware = json.loads(sp.check_output([*ARGS, "firmware"], env=ENV, timeout=15))
    assert devices["firmwareCheck"] == firmware
    assert firmware["paused"] is False and firmware["beforePause"] is None
    assert call("tools/call", name="nocue_flash_firmware")["error"]["code"] == -32602
    print("Received telemetry for", len(status["channels"]), "channels")

    changed = sp.check_output([*ARGS, "set", "brightness", "65"], env=ENV, timeout=15)
    assert json.loads(changed)["accepted"]
    assert read("controls")["controls"]["brightness"] == 65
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
        with sp.Popen([DEBUG / "fake-pc.exe", folder, "90"], **opts) as pc:
            try:
                # The host prints its console shutdown warning before starting IPC.
                output = lines(pc)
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
