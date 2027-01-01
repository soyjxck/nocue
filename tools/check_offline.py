# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the CLI, companion and editor suites in isolation, without a live service."""
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def suites():
    # Each Python project has its own import roots and some use the same module names.
    python = sys.executable, "-B"
    for suite in ("control", "community", "companions", "slipstream", "firmware_report"):
        yield *python, f"tools/test_{suite}.py"
    yield *python, "-m", "unittest", "integrations.firmware.test_fwupdtool"
    for folder in ("platinum", "keyboard", "home-assistant/tests", "migration", "smart-lights", "stream-deck/test"):
        yield *python, "-m", "unittest", "discover", "-s", f"integrations/{folder}"

    # Keep discovery within the editor directories. Never traverse build or dependency trees.
    editors = (
        "crates/app/src/integrations", "crates/app/src/integrations/studio",
        "integrations/audio", "integrations/community", "integrations/displays",
        "integrations/fan-control", "integrations/keyboard", "integrations/platinum",
        "integrations/psu", "integrations/slipstream", "integrations/stream-deck/test",
    )
    tests = []
    for folder in editors:
        cases = sorted(
            p.relative_to(ROOT).as_posix() for p in (ROOT / folder).iterdir()
            if p.is_file() and (p.name == "test.cjs" or p.name.endswith((".test.js", ".test.cjs", ".test.mjs")))
        )
        if not cases:
            raise SystemExit(f"No JavaScript tests found in {folder}.")
        tests.extend(cases)
    yield "node", "--test", "--test-concurrency=2", *tests


def main():
    target = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
    suffix = ".exe" if os.name == "nt" else ""
    for binary in ("nocuectl", "fake-pc"):
        if not (target / "debug" / (binary + suffix)).is_file():
            raise SystemExit("First run cargo build --locked -p nocuectl -p fake-pc.")
    temp = (target / "offline-tests").resolve()
    temp.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, TEMP=str(temp), TMP=str(temp), TMPDIR=str(temp), PYTHONDONTWRITEBYTECODE="1")
    for command in suites():
        print("Running", *command[1:], flush=True)
        try:
            result = subprocess.run(command, cwd=ROOT, env=env)
        except FileNotFoundError:
            raise SystemExit(f"Cannot find {command[0]}. Install the test dependencies first.") from None
        if result.returncode:
            raise SystemExit(result.returncode)
    print("All offline integration and editor checks passed.")


if __name__ == "__main__":
    main()
