# SPDX-License-Identifier: GPL-3.0-or-later
"""Convert a small, explicit subset of software assignments to nocue_hands data."""

import re

from backup import require

# Physical USB keyboard usages. No shell keys, Enter, OS modifiers, Alt or mouse events.
USAGES = {letter: i for i, letter in enumerate("ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890", 4)}
USAGES.update({f"F{i}": (57 if i <= 12 else 91) + i for i in range(1, 25)})
USAGES.update({
    "Escape": 41, "Tab": 43, "Space": 44, "MinusAndUnderscore": 45, "EqualsAndPlus": 46,
    "Home": 74, "PageUp": 75, "End": 77, "PageDown": 78, "RightArrow": 79, "LeftArrow": 80,
    "DownArrow": 81, "UpArrow": 82, "LeftCtrl": 224, "LeftShift": 225, "RightCtrl": 228, "RightShift": 229,
})


def _fields(node, allowed):
    require(node is not None, "Missing action details.")
    tags = [c.tag for c in node]
    require(len(tags) == len(set(tags)) and set(tags) <= {*allowed.split(), "cereal_class_version"},
            "Unknown or duplicate action fields.")


def _values(node):
    require(node is not None and all(child.tag == f"value{i}" for i, child in enumerate(node)),
            "Missing or out-of-order action items.")
    return node


def _keys(node):
    keys = [item.text for item in _values(node)]
    require(all(not len(item) for item in node), "Unknown key encoding.")
    require(1 <= len(keys) <= 8 and len(set(keys)) == len(keys), "Invalid key combination.")
    require(all(name in USAGES for name in keys), "Key outside the supported keyboard subset.")
    return keys


def _press(name):
    return {"key": USAGES[name]}


def _macro(data, kind):
    _fields(data, "base terminationMethod highPriority events")
    require(data.findtext("highPriority", "false") == "false", "High-priority macro.")
    events = _values(data.find("events"))
    require(1 <= len(events) <= 256, "Expected 1 to 256 macro events.")
    held = set()
    steps, preview = [], []
    total = 0
    for event in events:
        _fields(event, "polymorphic_id polymorphic_name ptr_wrapper")
        _fields(event.find("ptr_wrapper"), "id data")
        payload = event.find("ptr_wrapper/data")
        event_type = kind(event)
        if event_type == "DelayMacroActionEvent":
            _fields(payload, "base useRandom delay")
            ms = payload.findtext("delay", "")
            require(payload.findtext("useRandom") == "false" and re.fullmatch("[0-9]{1,5}", ms),
                    "Random or invalid delay.")
            total += int(ms)
            require(int(ms) <= 60000 and total <= 300000, "Delay exceeds noCUE's limits.")
            steps.append({"pause": int(ms)})
            preview.append(f"wait {ms} ms")
        elif event_type == "KeyboardMacroActionEvent":
            _fields(payload, "base keys sub")
            sub = payload.findtext("sub")
            require(sub in ("KeyPress", "KeyRelease"), "Unknown keyboard event.")
            names = _keys(payload.find("keys"))
            require(len(names) == 1, "Expected one physical key per event.")
            name = names[0]
            if sub == "KeyPress":
                require(name not in held and len(held) < 8, "Repeated press or too many held keys.")
                held.add(name)
                action = "down"
            else:
                require(name in held, "Release without a press.")
                held.remove(name)
                action = "up"
            steps.append({action: _press(name)})
            preview.append(f"{action} {name}")
        else:
            raise ValueError("Unknown or non-keyboard macro event.")
    require(not held and any("down" in step for step in steps), "Unreleased key or empty macro.")
    return {"macro": {"steps": steps, "play": "once"}}, preview


def assignment(pair, kind):
    """Refuse the whole assignment if even one event has no equivalent."""
    _fields(pair, "first second")
    trigger = pair.find("second")
    if trigger is not None and trigger.find("key") is not None:
        _fields(trigger, "key layer event distance")
        require(trigger.findtext("event") == "Click" and trigger.findtext("layer") == "StandardLayer"
                and trigger.findtext("distance", "0") == "0", "Only standard button clicks can be mapped.")
    else:
        _fields(trigger, "first second")
        require(trigger.findtext("first") and trigger.findtext("second") == "Click", "Unknown trigger.")

    first = pair.find("first")
    action = kind(first)
    require(action in ("KeyRemapAction", "MacroAction"), "Unsupported action type.")
    _fields(first, "polymorphic_id polymorphic_name ptr_wrapper")
    _fields(first.find("ptr_wrapper"), "id data")
    data = first.find("ptr_wrapper/data")
    base = first.find("ptr_wrapper/data/base")
    _fields(base, "name id repeatOptions executionHints actionLighting actionSoundPath attachedActions")
    repeat = base.find("repeatOptions")
    _fields(repeat, "repeatCount repeatMode delay delayMode randomDelayFrom randomDelayTo")
    require(repeat.findtext("repeatMode") == "NoRepeat" and repeat.findtext("repeatCount") == "1"
            and repeat.findtext("delay", "0") == "0" and repeat.findtext("delayMode", "Constant") == "Constant",
            "Repeated, random or delayed action.")
    hints = base.find("executionHints")
    _fields(hints, "terminateOnSecondExec restartOnSecondExec execHint retainOriginalKeyOutput")
    expected = "OnPress" if action == "MacroAction" else "OnBoth"
    require(hints.findtext("execHint") == expected and hints.findtext("retainOriginalKeyOutput") == "false"
            and hints.findtext("terminateOnSecondExec", "false") == "false",
            "Unsupported trigger, toggle or retained key output.")
    require(base.findtext("actionLighting", "") in ("", "{00000000-0000-0000-0000-000000000000}")
            and not base.findtext("actionSoundPath") and base.find("attachedActions/*") is None
            and not base.findtext("attachedActions", "").strip(), "Linked action, sound or lighting.")
    if action == "MacroAction":
        return _macro(data, kind)

    _fields(data, "base keyName keyStroke holdingKeyEnabled holdingKeyType holdingKeyOnPressInterval "
                  "programPath sniperSwitchMode remapGroup")
    require(data.findtext("holdingKeyEnabled") == "false" and not data.findtext("programPath"),
            "Held, repeated or program-specific remap.")
    name = data.findtext("keyName")
    if name:
        require(name in USAGES and data.find("keyStroke/*") is None, "Unsupported or ambiguous remap.")
        names = [name]
    else:
        names = _keys(data.find("keyStroke"))
    job = {"press": _press(names[0])} if len(names) == 1 else {"combination": list(map(_press, names))}
    return job, ["hold " + "+".join(names) + " until release"]
