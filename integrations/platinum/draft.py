# SPDX-License-Identifier: GPL-3.0-or-later
"""An inert review document. No firmware image or playback commands."""
import re

MAX_INPUT = 16 * 1024 * 1024
MAX_DRAFT = 2 * 1024 * 1024
MAX_STEPS = 4096
EFFECTS = ("Shift", "Pulse", "Spiral rainbow", "Rainbow wave", "Colour wave",
           "Visor", "Rain", "Static", "Type", "Type ripple", "Solid", "Gradient",
           "Ripple", "Wave")
CUSTOM = ("Static", "Solid", "Gradient", "Ripple", "Wave")


def check(condition, message):
    if not condition:
        raise ValueError(message)


def label(text, limit=160, *, empty=False):
    check(isinstance(text, str) and len(text) <= limit and (empty or text.strip())
          and not re.search(r"[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]", text),
          "A name or key is missing, too long or contains control characters.")
    return text


def draft(source, name, slot):
    check(slot in (None, 1, 2, 3), "Choose slot 1, 2 or 3.")
    return dict(format="noCUE K95 Platinum draft", version=1, pid="1B2D",
                source=source, name=label(name), slot=slot, indicators={},
                winLock=None, layers=[], bindings=[], notes=[])


def layer(doc, name, effect, enabled, selection, colors):
    layers = doc["layers"]
    check(len(layers) < 5 and effect in EFFECTS, "Unexpected lighting type or layer count.")
    check(not layers or effect in CUSTOM and layers[0]["effect"] in CUSTOM,
          "Keep a preset on its own.")
    check(len(colors) <= 256 and len(selection) <= 4096, "Lighting data exceeds the preview limit.")
    layers.append(dict(name=label(name, empty=True), effect=effect, enabled=enabled,
                       selection=label(selection, 4096), colors=colors))


def binding(doc, key, kind, name, mode, steps):
    entries = doc["bindings"]
    check(len(entries) < 160 and len(steps) <= MAX_STEPS, "Too many assignments or events.")
    check(not key or not any(row["key"] == key for row in entries), "Duplicate key assignment.")
    sequence = "\n".join(label(step, 1024) for step in steps)
    check(len(sequence) <= 131072, "Sequence exceeds the preview limit.")
    entries.append(dict(key=label(key, 80, empty=True), kind=kind, name=label(name, empty=True),
                        mode=label(mode), steps=sequence))
