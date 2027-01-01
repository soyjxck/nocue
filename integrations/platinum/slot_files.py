# SPDX-License-Identifier: GPL-3.0-or-later
"""Read a copy of one K95 RGB Platinum slot, with no device or USB access.

Protocol facts from davidedg/corsair-protocol formats/cape (CC BY-SA 4.0).
The binary files describe what runs, independently of the editable XML model.
"""
import re

from draft import EFFECTS, MAX_STEPS, binding, check, draft, layer

# Firmware key indices differ from both USB usages and lighting cells.
KEYS = """
Esc F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11
Grave 1 2 3 4 5 6 7 8 9 0 Minus
Tab Q W E R T Y U I O P OpenBracket
CapsLock A S D F G H J K L Semicolon Quote
LShift ISOBackslash Z X C V B N M Comma Period Slash
LCtrl LWin LAlt Hanja Space Hangul Katakana RAlt RWin Menu Profile Brightness
F12 PrintScreen ScrollLock Pause Insert Home PageUp CloseBracket Backslash Hash Enter Ro
Equals Yen Backspace Delete End PageDown RShift RCtrl Up Left Down Right
WinLock Mute Stop Previous Play Next NumLock NumDivide NumMultiply NumMinus NumPlus NumEnter
Num7 Num8 Num9 - Num4 Num5 Num6 Num1 Num2 Num3 Num0 NumDot
G1 G2 G3 G4 G5 G6 G7 G8 G9 G10 VolumeUp VolumeDown
MR M1 M2 M3 G11 G12 G13 G14 G15 G16 G17 G18 Muhenkan Henkan Fn
""".split()
# Lighting uses an eight-row matrix. The right edge has its own wiring.
CELLS = {8 * (i % 12) + i // 12: KEYS[i] for i in range(96)
         if i not in {63, 65, 66, 70, 71, 80, 83, 85}}
for start, first, count in ((104, 97, 5), (100, 102, 6), (97, 108, 3), (129, 112, 2),
                            (101, 114, 6), (98, 120, 6)):
    CELLS.update({start + i * 8: KEYS[first + i] for i in range(count)})
BAR = (144, 145, 146, 158, 160, 147, 148, 149, 150, 151, 152, 153, 154, 155, 159, 162, 161, 156, 157)
CELLS.update({cell: f"Bar{n}" for n, cell in enumerate(BAR, 1)})


def key(index, mouse=False):
    if mouse and 200 <= index <= 204:
        return f"Mouse{index - 199}"
    check(index < len(KEYS) and KEYS[index] != "-", "Unknown key index.")
    return KEYS[index]


def little(data):
    return int.from_bytes(data, "little")


def rgba(data):
    return "#" + data.hex().upper()


def events(data):
    kinds = {0: "Macro", 1: "Combination", 3: "Text"}
    check(len(data) >= 8 and data[0] == 77 and data[1] in kinds and not any(data[5:8]),
          "Unknown macro header.")
    count = int.from_bytes(data[2:5], "big")
    check(count <= MAX_STEPS, "A macro exceeds 4096 events.")
    result, pos = [], 8
    for _ in range(count):
        check(pos + 2 <= len(data), "Truncated event.")
        op, value = data[pos:pos+2]
        pos += 2
        if op in (0, 0x20):
            result.append(("Down " if op else "Up ") + key(value))
        elif 0x80 <= op < 0xa0:
            result.append(f"{(op - 128) * 256 + value}ms")
        else:
            check(op in (0xc0, 0xe0) and pos + 2 <= len(data), "Unknown or truncated event.")
            delay = int.from_bytes(data[pos-1:pos+2], "big")
            pos += 2
            if op == 0xe0:
                low, high = divmod(delay, 4096)
                check(low <= high, "Reversed random delay.")
                result.append(f"{low}–{high}ms")
            else:
                result.append(f"{delay}ms")
    check(pos == len(data), "Unexpected bytes after macro.")
    if data[1] == 3:
        return "Text", ["Text omitted for privacy"]
    return kinds[data[1]], result


def records(data, tag, width):
    check(len(data) >= 4 and data[0] == tag and little(data[2:4]) <= 160 and
          len(data) == 4 + width * little(data[2:4]), "Bad assignment table or count.")
    for offset in range(4, len(data), width):
        yield data[offset:offset+width]


def assignments(doc, take):
    remaps = take("PROFILE.MAP")
    for row in records(remaps, 65, 3):
        check(row[2] == 128, "Unknown remap flags.")
        binding(doc, key(row[0]), "Remap", "", "Direct", [key(row[1], mouse=True)])
    check(remaps[1] == 0, "Unknown remap version.")
    actions = take("PROFILE.DAT")
    modes = {1: "Run", 3: "While pressed", 4: "Toggle", 132: "Repeating toggle"}
    for row in records(actions, 80, 16):
        check(re.fullmatch(b"M[0-9A-Fa-f]{3}", row[1:5]), "Bad macro reference.")
        filename = row[1:5].decode("ascii").upper()
        data = take(filename)
        check(little(row[5:8]) == len(data), f"Wrong size for {filename}.")
        repeats = little(row[10:12])
        check(row[8] in (0, 17) and row[9] in modes and not any(row[12:])
              and (repeats == 0) == (row[9] == 132), "Unknown action flags.")
        check(not (row[8] == 17 and row[9] == 3), "Conflicting press and release settings.")
        mode = modes[row[9]]
        if row[9] != 3:
            mode += " on release" if row[8] else " on press"
        kind, steps = events(data)
        binding(doc, key(row[0]), kind, filename, mode + (f" × {repeats}" if repeats > 1 else ""), steps)
    check(actions[1] <= 31, "Unknown Win Lock flags.")
    doc["winLock"] = actions[1]


def lighting(doc, take):
    count = take("LGHTCNT.CNT")
    check(len(count) == 4 and little(count) <= 5, "Unexpected lighting layer count.")
    # The editor and the XML both list the uppermost layer first.
    for index in reversed(range(little(count))):
        prefix = f"LGHT_{index:02}."
        data = take(prefix + "D")
        check(data and data[0] < len(EFFECTS), "Unknown lighting effect.")
        effect = EFFECTS[data[0]]
        selection = "All LEDs"
        if data[0] >= 10 or data[0] == 7:
            cells = take(prefix + "K")
            check(4 <= len(cells) <= 139 and little(cells[:4]) == len(cells) - 4
                  and len(set(cells[4:])) == len(cells) - 4 and all(c in CELLS for c in cells[4:]),
                  "Unknown or repeated ISO lighting cell.")
            selection = " ".join(CELLS[c] for c in cells[4:]) or "No LEDs"
            if data[0] == 7:
                check(data == b"\x07" + bytes(17) + b"\x01" + bytes(18), "Bad static descriptor.")
                palette = take(prefix + "R")
                check(len(palette) == 1024, "Bad static palette size.")
                # Colours are packed in selection order, never indexed by cell number.
                palette = palette[:4 * (len(cells) - 4)]
                colors = [rgba(palette[i:i+4]) for i in range(0, len(palette), 4)]
                if len(set(colors)) == 1:
                    colors = colors[:1]
            else:
                check(len(data) == 553 and not any(data[25:37]) and little(data[37:41]) == 128,
                      "Bad animation descriptor.")
                colors = [rgba(data[i:i+4]) for i in range(41, 553, 4)]
        else:
            check(len(data) == 13 and data[2] in (0, 1, 3), "Bad preset descriptor.")
            colors = [rgba(data[5:9]), rgba(data[9:])] if data[2] == 3 else []
        layer(doc, f"Layer {index + 1}", effect, True, selection, colors)


def inspect_files(files, slot):
    remaining = dict(files)

    def take(name):
        check(name in remaining, f"Missing or repeated slot file {name}.")
        return remaining.pop(name)

    info = take("PROFILE.I")
    check(len(info) == 268 and info[:2] == b"I\0", "Expected a Platinum PROFILE.I file.")
    end = next((n for n in range(22, 252, 2) if info[n:n+2] == b"\0\0"), 252)
    # A full-width iCUE name may have been truncated halfway through a surrogate pair.
    if end == 252 and 0xd800 <= little(info[250:252]) <= 0xdbff:
        end -= 2
    doc = draft("Slot files", info[22:end].decode("utf-16-le") or "Untitled", slot)
    doc["indicators"] = {name: rgba(info[i:i+3]) for name, i in (
        ("Profile", 253), ("Brightness", 256), ("Locked", 259), ("Unlocked", 262))}
    assignments(doc, take)
    lighting(doc, take)
    check(not remaining, "Unreferenced files in this slot. Check the selected copy.")
    doc["notes"].append("ISO positions. Only enabled layers appear here. Animation curves show sampled colours.")
    return doc
