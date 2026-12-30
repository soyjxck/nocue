# SPDX-License-Identifier: GPL-3.0-or-later
"""Reads the numbers that the tests compare the tables of this crate with: make.py <clone of OpenLinkHub>

Writes keyboards.txt and mice.txt beside itself. Only numbers come out: which keys and lights there are, the byte that each key gets in the key
map, registers and ranges. No names, texts or colours of the reference. Positions are not taken from there, because several of its maps have
arrows, number pads and side lights in the wrong place.
"""
import json
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent

# The driver, its keyboard map, and by how much its light numbers are shifted (it writes the colours four bytes too late on some models).
KEYBOARDS = {
    "k100": ("k100", 0), "k100airWU": ("k100air", 0), "k55core": ("k55core", 0), "k55coretkl": ("k55coretkl", 0), "k55pro": ("k55pro", 0),
    "k55proXT": ("k55proXT", 4), "k57rgbWU": ("k57rgb", 0), "k60rgbpro": ("k60rgbpro", 4), "k60rgbprolp": ("k60rgbprolp", 4),
    "k65plusWU": ("k65plus", 0), "k65pm": ("k65pm", 0), "k65rm": ("k65rm", 0), "k70core": ("k70core", 0), "k70coretkl": ("k70coretkl", 0),
    "k70coretklWU": ("k70coretklW", 0), "k70max": ("k70max", 0), "k70pmWU": ("k70pm", 0), "k70protkl": ("k70protkl", 0),
    "k70pro": ("k70pro", 0), "k70rgbtklcs": ("k70rgbtklcs", 0), "k95platinumXT": ("k95platinumXT", 4), "makr75WU": ("makr75", 0),
    "clipperpromini60": ("clipperpromini60", 0), "galleon100sd": ("galleon100sd", 0), "vanguard96": ("vanguard96", 0),
    "vanguard96pro": ("vanguard96", 0), "vanguard96WU": ("vanguard96W", 0), "vanguard99airWU": ("vanguard99air", 0),
}
# By cable, or behind a receiver if there is no other.
MICE = """darkcorergbproWU darkcorergbproseWU darkstarWU harpoonWU harpoonV2WU ironclawWU ironclawSEWU katarpro katarproxt katarproW m55 m55W
m55rgbpro m65rgbultra m65rgbultraWU m75 m75AirWU m75WU nightsabreWU nightswordv2WU sabreprocs sabrergbpro sabrergbproWU sabrev3proWU scimitar
scimitarSEWU scimitarWU""".split()


class Driver:
    def __init__(self, clone, name):
        self.text = (clone / "src/devices" / name / f"{name}.go").read_text(encoding="utf-8")

    def function(self, name):
        found = re.search(rf"^func (?:\([^)]*\) )?{name}\(.*?^\}}", self.text, re.S | re.M)
        return found.group(0) if found else ""

    def constant(self, name):
        found = re.search(rf"^\t{name}\s*=\s*([0-9a-fx]+)$", self.text, re.M)
        return int(found.group(1), 0) if found else None

    def bytes(self, name):
        """Every sequence of bytes in a constant, which may be a map over several lines."""
        found = re.search(rf"^\t{name}\s*=\s*(.*?)(?=^\t\w+\s*=|^\))", self.text, re.S | re.M)
        return [[int(b, 0) for b in s.split(",")] for s in re.findall(r"\{((?:\s*0x[0-9a-f]{2},?)+)\}", found.group(1))] if found else []

    def choices(self, name):
        """The keys of a map of texts in the description of the device."""
        found = re.search(rf"^\t\t{name}:\s*map\[int\]string\{{(.*?)^\t\t\}}", self.text, re.S | re.M)
        return sorted(int(k) for k in re.findall(r"^\s*(\d+):", found.group(1), re.M)) if found else []


def products(clone):
    """Which ids belong to which driver, and on which interface it talks to them."""
    out = {}
    text = (clone / "src/devices/devices.go").read_text(encoding="utf-8")
    for number, interface, driver in re.findall(r"^\s*(\d+):\s*\{(\d+),[^\n]*?(\w+)\.Init, nil\}", text, re.M):
        out.setdefault(driver, []).append((int(number), int(interface)))
    # One that is only known behind a receiver has the interface of the receiver.
    text = (clone / "src/devices/slipstream/slipstream.go").read_text(encoding="utf-8")
    for number, driver in re.findall(r"^\t\tcase (\d+):[^\n]*\n\t\t\t\{\n\t\t\t\tdev := (\w+)\.Init\(", text, re.M):
        out.setdefault(driver, []).append((int(number), 1))
    return out


def whose(ids):
    interfaces = {interface for _, interface in ids}
    assert len(interfaces) == 1, ids
    return ["ids=" + ",".join(f"{number:04x}" for number, _ in sorted(ids)), f"interface={interfaces.pop()}"]


def hexes(numbers):
    return "".join(f"{n:02x}" for n in numbers)


def keyboard(clone, name, ids):
    """The key map that the reference sends to a US keyboard on which nobody has changed anything, and its lights."""
    driver, (file, shift) = Driver(clone, name), KEYBOARDS[name]
    board = json.loads((clone / "database/keyboard" / f"{file}.json").read_text(encoding="utf-8"))
    setup = driver.function("setupKeyAssignment")
    length = driver.constant("KeyAssignment") or driver.constant("keyAssignmentLength") or board["keyAssignmentLength"]
    fill = int(re.search(r"buf\[i\] = (0x0[01])", setup).group(1), 0)
    one_more = "byte(key.KeyData[1] + 1)" in setup
    is_single = "val = 0x01" in setup
    planes = driver.bytes("cmdActivateLed")[0][2] == 1
    keys, lights = [fill] * length, set()
    for row in board["row"].values():
        for key in row["keys"].values():
            data = key.get("keyData") or []
            for light in key.get("packetIndex") or []:
                lights.add(light + shift if planes else light // 3)
            if not data or (is_single and key.get("onlyColor")) or data[0] >= length:
                continue
            if is_single:
                keys[data[0]] = 1 if key.get("default") else 0
            elif one_more:
                keys[data[0]] = data[1] + (1 if key.get("default") else 0)
            else:
                keys[data[0]] = data[1] if key.get("default") else data[1] - 1
    size = driver.constant("colorPacketLength")
    colors, keymap = driver.bytes("cmdActivateLed")[0], driver.bytes("cmdOpenEndpoint")[0]
    return " ".join([
        name, *whose(ids), f"file={colors[2]:02x}", f"handles={colors[1]}{keymap[1]}", f"bytes={size}",
        f"rates={hexes(r for r in driver.choices('PollingRates') if r)}", f"battery={int(bool(driver.bytes('cmdBatteryLevel')))}",
        "level=" + ",".join(hexes(b) for b in driver.bytes("cmdBrightness") if b[0] == 1), f"dial={int('ControlDial' in driver.function('backendListener'))}",
        f"map={hexes(keys)}", f"lights={hexes(sorted(lights))}"])


def mouse(clone, name, ids):
    driver = Driver(clone, name)
    listed = driver.function("loadKeyAssignments").split("var keyAssignment = map[int]inputmanager.KeyAssignment{")[-1]
    buttons = {}
    for number, body in re.findall(r"^\s*(\d+):\s*\{(.*?)^\t+\},", listed, re.S | re.M):
        if "IsTilt:" not in body:
            buttons[int(number)] = 1 if re.search(r"Default:\s*true", body) else 0
    lights = re.search(r"^\t\tLEDChannels:\s*(\d+)", driver.text, re.M).group(1)
    registers = [b[1] for b in driver.bytes("cmdSetDpi") if len(b) > 1] or [r for b in driver.bytes("modeDpi") for r in b]
    if not registers:
        # Two of them write the number of the register together with the value.
        toggle = driver.function("toggleDPI")
        registers = [0x20] if "buf[0] = 0x20" in toggle else [0x21, 0x22]
    has = lambda command: int(bool(driver.bytes(command)))
    return " ".join([
        name, *whose(ids), f"lights={lights}", f"dpi={hexes(registers)}",
        f"range={driver.constant('minDpiValue')}-{driver.constant('maxDpiValue')}", f"rates={hexes(r for r in driver.choices('PollingRates') if r)}",
        f"lift={hexes(driver.choices('LiftHeights'))}", f"angle={has('cmdAngleSnapping')}", f"response={has('cmdButtonOptimization')}",
        f"left={has('cmdLeftHandMode')}", f"sleep={has('cmdSleep')}", f"surface={has('cmdSurfaceSelection')}", f"sync={has('cmdMotionSync')}",
        f"battery={has('cmdBatteryLevel')}", f"login={has('cmdLogin')}", f"map={hexes(buttons[k] for k in sorted(buttons))}"])


def main():
    clone = pathlib.Path(sys.argv[1])
    ids = products(clone)
    note = "# Made by make.py from OpenLinkHub, GPL-3.0-or-later. Do not edit.\n"
    for file, make, names in (("keyboards.txt", keyboard, KEYBOARDS), ("mice.txt", mouse, MICE)):
        lines = [make(clone, name, ids.get(name, [])) for name in sorted(names)]
        (HERE / file).write_text(note + "\n".join(lines) + "\n", encoding="utf-8", newline="\n")
        print(file, len(lines))


if __name__ == "__main__":
    main()
