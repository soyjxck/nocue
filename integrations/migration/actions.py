# SPDX-License-Identifier: GPL-3.0-or-later
"""Translate and review the allowed subset of noCUE keyboard and media jobs."""

import re

from backup import require

# Physical USB keyboard usages. No shell keys, Enter, OS modifiers, Alt or mouse events.
USAGES = {letter: i for i, letter in enumerate("ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890", 4)}
USAGES.update({f"F{i}": (57 if i <= 12 else 91) + i for i in range(1, 25)})
USAGES.update({
    "Escape": 41, "Backspace": 42, "Tab": 43, "Space": 44, "MinusAndUnderscore": 45, "EqualsAndPlus": 46,
    "BracketLeft": 47, "BracketRight": 48, "Backslash": 49, "SemicolonAndColon": 51,
    "ApostropheAndDoubleQuote": 52, "GraveAccentAndTilde": 53,
    "CommaAndLessThan": 54, "PeriodAndBiggerThan": 55, "SlashAndQuestionMark": 56,
    "CapsLock": 57, "ScrollLock": 71, "PauseBreak": 72, "Insert": 73, "NumLock": 83,
    "KeypadSlash": 84, "KeypadAsterisk": 85, "KeypadMinus": 86, "KeypadPlus": 87, "KeypadPeriodAndDelete": 99,
    "Home": 74, "PageUp": 75, "End": 77, "PageDown": 78, "RightArrow": 79, "LeftArrow": 80,
    "DownArrow": 81, "UpArrow": 82, "LeftCtrl": 224, "LeftShift": 225, "RightCtrl": 228, "RightShift": 229,
})
USAGES.update({f"Keypad{i}": (88 + i if i else 98) for i in range(10)})
NAMES = {code: name for name, code in USAGES.items()}
MEDIA = {
    "VolumeUp": "volumeUp", "VolumeDown": "volumeDown", "Mute": "mute", "PlayPause": "playPause",
    "NextTrack": "nextTrack", "PreviousTrack": "previousTrack", "StopMedia": "stopMedia",
}

# Only extra controls exposed by the drivers, never a typing key or the primary mouse button.
BUTTON = re.compile(
    r"g(?:[1-9]|1[0-8])|m[1-3r]|s[1-6]|side(?:[1-9]|1[0-2])|fn\+(?:f[1-9]|f1[0-2]|left|right|up|down|l|m|n|x|period|slash)"
    r"|(?:dial|wheel)\.(?:left|right|press)|(?:left\.|right\.)?(?:back|forward)|middle|extra|stream\.deck"
    r"|sniper|(?:dpi|profile)(?:\.(?:up|down))?|volume\.(?:up|down)|mute|stop|play|next|previous"
    r"|brightness|lock|game|record|logo|beside\.dial|ai|eq\.press"
)


def suggested_button(trigger):
    # Hints only. iCUE may also name an ordinary typing key here.
    candidate = trigger.lower()
    if re.fullmatch(r"mouseg[0-9]{1,2}", candidate):
        candidate = "side" + candidate[6:]
    return candidate if BUTTON.fullmatch(candidate) else None


def _key_name(press):
    if isinstance(press, str) and press in MEDIA.values():
        return press
    require(isinstance(press, dict) and set(press) == {"key"} and type(press["key"]) is int
            and press["key"] in NAMES, "Key outside the supported subset.")
    return NAMES[press["key"]]


def _combination(presses):
    require(isinstance(presses, list) and 1 <= len(presses) <= 8, "Invalid key combination.")
    names = [_key_name(p) for p in presses]
    require(len(names) == len(set(names)), "Repeated key in combination.")
    return "+".join(names)


def playback(job):
    """Validate the actual stored job, never a description supplied in a file."""
    if job == "nothing":
        return ["suppress this button"]
    if job == "usual":
        return ["use the original button function"]
    require(isinstance(job, dict) and len(job) == 1, "Invalid assignment.")
    action, value = next(iter(job.items()))
    if action == "open":
        raise ValueError("Opening a program, file or URL is unsupported.")
    if action == "text":
        raise ValueError("Typing text is unsupported.")
    if action in ("press", "combination"):
        names = _key_name(value) if action == "press" else _combination(value)
        return [f"hold {names} until release"]
    require(action == "macro" and isinstance(value, dict) and set(value) == {"steps", "play"}
            and value["play"] == "once", "Only single-play keyboard and media jobs can be moved.")
    steps = value["steps"]
    require(isinstance(steps, list) and 1 <= len(steps) <= 256, "Expected 1 to 256 macro events.")
    held, preview = set(), []
    total = 0
    for step in steps:
        require(isinstance(step, dict) and len(step) == 1, "Invalid macro step.")
        action, value = next(iter(step.items()))
        if action == "pause":
            require(type(value) is int and 0 <= value <= 60000 and total + value <= 300000,
                    "Delay exceeds noCUE's limits.")
            total += value
            preview.append(f"wait {value} ms")
            continue
        require(action in ("down", "up", "press", "combination"), "Unsupported macro step.")
        name = _combination(value) if action == "combination" else _key_name(value)
        if action == "down":
            require(name not in held and len(held) < 8, "Repeated press or too many held keys.")
            held.add(name)
        elif action == "up":
            require(name in held, "Release without a press.")
            held.remove(name)
        else:
            keys = name.split("+")
            require(len(keys) + len(held) <= 8 and held.isdisjoint(keys), "Overlapping or excessive keys.")
        preview.append(f"{action} {name}")
    require(not held and any("pause" not in step for step in steps), "Unreleased key or empty macro.")
    return preview


def _fields(node, allowed):
    require(node is not None, "Missing action details.")
    tags = [c.tag for c in node]
    require(len(tags) == len(set(tags)) and set(tags) <= {*allowed.split(), "cereal_class_version"},
            "Unknown or duplicate action fields.")
    nested = {"first", "second", "ptr_wrapper", "data", "base", "repeatOptions", "executionHints",
              "events", "keyStroke", "keys"}
    require(all(not len(c) or c.tag in nested for c in node), "Unexpected nested action field.")


def _values(node):
    require(node is not None and all(child.tag == f"value{i}" for i, child in enumerate(node)),
            "Missing or out-of-order action items.")
    return node


def _keys(node):
    keys = [item.text for item in _values(node)]
    require(all(not len(item) for item in node), "Unknown key encoding.")
    require(1 <= len(keys) <= 8 and len(set(keys)) == len(keys), "Invalid key combination.")
    require(all(name in USAGES or name in MEDIA for name in keys), "Key outside the supported keyboard subset.")
    return keys


def _press(name):
    return MEDIA[name] if name in MEDIA else {"key": USAGES[name]}


def _macro(data, kind):
    _fields(data, "base terminationMethod highPriority events")
    require(data.findtext("highPriority", "false") == "false"
            and data.findtext("terminationMethod", "Interrupt") == "Interrupt", "Unsupported macro execution mode.")
    events = _values(data.find("events"))
    require(1 <= len(events) <= 256, "Expected 1 to 256 macro events.")
    steps = []
    for event in events:
        _fields(event, "polymorphic_id polymorphic_name ptr_wrapper")
        _fields(event.find("ptr_wrapper"), "id data")
        payload = event.find("ptr_wrapper/data")
        if payload is not None and payload.find("base") is not None:
            _fields(payload.find("base"), "")
        event_type = kind(event)
        if event_type == "DelayMacroActionEvent":
            _fields(payload, "base useRandom delay")
            ms = payload.findtext("delay", "")
            require(payload.findtext("useRandom") == "false" and re.fullmatch("[0-9]{1,5}", ms),
                    "Random or invalid delay.")
            steps.append({"pause": int(ms)})
        elif event_type == "KeyboardMacroActionEvent":
            _fields(payload, "base keys sub")
            sub = payload.findtext("sub")
            require(sub in ("KeyPress", "KeyRelease"), "Unknown keyboard event.")
            names = _keys(payload.find("keys"))
            require(len(names) == 1, "Expected one physical key per event.")
            name = names[0]
            action = "down" if sub == "KeyPress" else "up"
            steps.append({action: _press(name)})
        else:
            raise ValueError("Unknown or non-keyboard macro event.")
    job = {"macro": {"steps": steps, "play": "once"}}
    return job, playback(job)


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
    if action in ("LaunchAction", "LaunchProgramAction", "LaunchApplicationAction"):
        raise ValueError("Opening a program, file or URL is unsupported.")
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
        require((name in USAGES or name in MEDIA) and data.find("keyStroke/*") is None
                and not data.findtext("keyStroke", "").strip(), "Unsupported or ambiguous remap.")
        names = [name]
    else:
        names = _keys(data.find("keyStroke"))
    job = {"press": _press(names[0])} if len(names) == 1 else {"combination": list(map(_press, names))}
    return job, playback(job)
