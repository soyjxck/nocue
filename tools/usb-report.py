# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the service's USB product lists to an existing OpenLinkHub checkout, without device access."""
import argparse
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REPORT = ROOT / "docs" / "USB.md"


def command(*args, cwd=ROOT):
    return subprocess.check_output(args, cwd=cwd, text=True, encoding="utf-8")


def nocue():
    output = command("cargo", "test", "--locked", "-p", "nocue-service", "usb_registration_report",
                     "--", "--nocapture", "--test-threads=1")
    roles = dict(re.findall(r"USB ([\dA-F]{4}) ([a-z,]+)", output))
    scuf = set(re.findall(r"SCUF 2E95 ([\dA-F]{4}) meter", output))
    source = (ROOT / "crates/known/src/lib.rs").read_text(encoding="utf-8")
    names = {pid.upper(): name for pid, name in re.findall(r'\(0x([\da-f]{4}), "([^"]+)"', source)}
    if not roles or not roles.keys() <= names.keys():
        raise ValueError("Missing USB registrations or device names")
    return roles, names, scuf


def openlinkhub(repo):
    registry = "src/devices/devices.go"
    reference = "docs/supported-devices.md"
    revision = command("git", "rev-parse", "HEAD", cwd=repo).strip()
    # Compare the two files from the same commit, even on a dirty checkout.
    source = command("git", "show", f"{revision}:{registry}", cwd=repo)
    block = source.split("var deviceRegisterMap = map[uint16]Product{", 1)[1].split("\n}", 1)[0]
    devices = {}
    for line in block.splitlines():
        if not line.strip() or line.lstrip().startswith("//"):
            continue
        match = re.match(r'^\s*(\d+):\s*\{[^"]*"([^"]+)"', line)
        if not match:
            raise ValueError(f"Check OpenLinkHub registration manually: {line!r}")
        number, name = match.groups()
        if int(number) and "SCUF" not in name.upper():
            devices[f"{int(number):04X}"] = name
    page = command("git", "show", f"{revision}:{reference}", cwd=repo)
    listed = {pid.upper(): row.split("|")[1].strip() for row in page.splitlines()
              if row.startswith("| ") and "SCUF" not in row.upper()
              for pid in re.findall(r"\b[\da-fA-F]{4}\b", row.split("|")[2])}
    if not devices or not listed:
        raise ValueError("Could not parse the OpenLinkHub USB IDs")
    return revision, devices, listed


def report(repo):
    roles, names, scuf = nocue()
    revision, registered, listed = openlinkhub(repo)
    base = f"https://github.com/jurkovic-nikola/OpenLinkHub/blob/{revision}"
    lines = [
        "# Corsair USB product IDs", "",
        "[Compatibility guide](COMPATIBILITY.md) · [OpenLinkHub feature comparison](OPENLINKHUB.md)", "",
        f"noCUE names **{len(names)}** product IDs and registers **{len(roles)}** of them. "
        f"**{len(roles.keys() & registered.keys())} of {len(registered)}** Corsair IDs in "
        f"[OpenLinkHub’s registry]({base}/src/devices/devices.go#L756) also occur in noCUE’s driver lists. "
        f"The last column flags differences with [OpenLinkHub’s published list]({base}/docs/supported-devices.md).",
        "",
        "Search for the four digits after `PID_` in a Windows hardware ID with `VID_1B1C`. "
        "A single device can have different IDs for its cable, receiver and radio connection. "
        "A dash means there is no direct USB registration in that list. Some devices connect only through a hub or receiver.",
        "",
        "Driver registrations describe possible roles. A meter can be a battery, a sensor or a receiver. "
        "Keys are the extra buttons reported by the driver. The interface, firmware, paired device and safety checks "
        "can limit or prevent control. No entry certifies a successful test on hardware.",
        "",
        "| PID | Product | noCUE driver or restriction | OpenLinkHub |",
        "| --- | --- | --- | --- |",
    ]
    exceptions = {"0C2D": "Control refused", "0C14": "Control refused", "0A88": "USB version and mic button activity",
                  "1B8E": "Optional dashboard and touch", "0C04": "Selected coolers, readings only",
                  "1D0D": "Local dashboard preset only", "1C00": "AXi serial meter", "1C02": "AX1500i serial meter",
                  "1C11": "AX1600i WinUSB meter"}
    for pid in ("0C02", "0C03", "0C07", "0C08", "0C09", "0C0A", "0C12", "0C13", "0C15"):
        if "cooler" in roles.get(pid, "").split(","):
            exceptions[pid] = "Asetek WinUSB cooler (opt-in)"
        else:
            exceptions[pid] = "Asetek WinUSB meter"
    headsets = (ROOT / "crates/headset/src/model.rs").read_text(encoding="utf-8")
    passive = {pid.upper() for pid in re.findall(r'\bconsumer\(0x([\da-f]{4}),', headsets)}
    if not passive or any(roles.get(pid) != "meter" for pid in passive):
        raise ValueError("Review input-only headset registrations")
    for pid in passive:
        exceptions[pid] = "USB version and button activity with a matching HID collection"
    for pid in sorted(names.keys() | registered.keys() | listed.keys()):
        name = names.get(pid) or registered.get(pid) or listed[pid]
        ours = roles.get(pid, "—").replace(",", ", ")
        if pid in roles:
            ours = exceptions.get(pid, ours)
        other = ("Registered" if pid in listed else "Registry only") if pid in registered else (
            "Docs only" if pid in listed else "—")
        lines.append(f"| `{pid}` | {name} | {ours} | {other} |")
    if scuf:
        lines.extend(["", "## SCUF", "", "Vendor `2E95` has a separate driver for battery, charging and opt-in controller settings on "
                      + ", ".join(f"`{pid}`" for pid in sorted(scuf)) + ". These IDs are outside the Corsair counts."])
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path, help="Path to a local Git checkout of OpenLinkHub")
    parser.add_argument("--write", action="store_true", help="Update docs/USB.md instead of checking it")
    args = parser.parse_args()
    result = report(args.checkout)
    if args.write:
        REPORT.write_text(result, encoding="utf-8", newline="\n")
    elif result != REPORT.read_text(encoding="utf-8"):
        raise SystemExit("USB IDs changed. Review the registrations and regenerate docs/USB.md with --write.")
