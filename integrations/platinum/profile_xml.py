# SPDX-License-Identifier: GPL-3.0-or-later
"""Inspect the two iCUE model envelopes without launching or executing anything.

Format facts from davidedg/corsair-protocol formats/cape/profile-zip.md
(CC BY-SA 4.0) and davidedg/ckb-next-ddg tools/k95p-hwslot-tool
(GPL-2.0, local cache field names and versions only).
"""
import re
import xml.etree.ElementTree as ET
import zlib

from draft import MAX_INPUT, MAX_STEPS, binding, check, draft, label, layer


class BoundedTree(ET.TreeBuilder):
    def __init__(self):
        super().__init__()
        self.nodes = self.depth = 0

    def start(self, tag, attrs):
        self.nodes += 1
        self.depth += 1
        check(self.nodes <= 180000 and self.depth <= 80, "XML is too complex.")
        return super().start(tag, attrs)

    def end(self, tag):
        self.depth -= 1
        return super().end(tag)

    def doctype(self, *args):
        raise ValueError("XML declarations of document types are disabled.")


def unpack(raw):
    """PROFILE.ZIP uses Qt qCompress framing. There is no archive to extract."""
    check(4 < len(raw) <= MAX_INPUT, "Bad PROFILE.ZIP size.")
    size = int.from_bytes(raw[:4], "big")
    check(0 < size <= MAX_INPUT, "Bad uncompressed size.")
    stream = zlib.decompressobj()
    try:
        xml = stream.decompress(raw[4:], size + 1)
    except zlib.error as exc:
        raise ValueError("Damaged PROFILE.ZIP stream.") from exc
    check(stream.eof and not stream.unused_data and len(xml) == size,
          "Truncated PROFILE.ZIP, trailing data or size mismatch.")
    return xml


def single(matches, what):
    check(len(matches) == 1, f"Expected one {what}.")
    return matches[0]


def node(parent, path):
    return single(parent.findall(path), path)


def text(parent, path, *, default=None):
    found = parent.findall(path)
    if not found and default is not None:
        return default
    value = single(found, path)
    check(not len(value), f"Expected text in {path}.")
    return value.text or ""


def number(value, maximum=0xffffffff):
    check(re.fullmatch(r"[0-9]{1,10}", value) and int(value) <= maximum, "Invalid number.")
    return int(value)


def boolean(value):
    check(value in ("true", "false"), "Expected true or false.")
    return value == "true"


def types(root):
    definitions = {}
    names = {}
    for obj in root.iter():
        if obj.find("polymorphic_id") is None:
            continue
        code = number(text(obj, "polymorphic_id"))
        index = code & 0x7fffffff
        if code & 0x80000000:
            check(index not in definitions, "Duplicate class identifier.")
            definitions[index] = label(text(obj, "polymorphic_name"))
        else:
            check(obj.find("polymorphic_name") is None, "Unexpected class name.")
        names[obj] = definitions.get(index)
    return names


def local_profile(profile, names):
    """Use the hardware groups only. Keep empty software proxies out of the draft."""
    groups = {}
    for group in node(profile, "properties"):
        family = text(group, "key")
        if family not in ("Keyboard", "Profile"):
            continue
        for obj in node(group, "value/properties"):
            groups.setdefault((family, names.get(obj)), []).append(obj)

    def data(kind, family="Keyboard"):
        return node(single(groups.get((family, kind), []), kind), "ptr_wrapper/data")

    meta = data("HardwareMetaProperty", "Profile")
    slot = number(text(meta, "slotIndex"), 2) + 1
    doc = draft("iCUE cache", text(profile, "name") or "Untitled", slot)
    group = single(node(data("AggregatedLightingsProperty::Proxy"), "properties"), "lighting group")
    key = node(group, "key")
    check(text(key, "hidCaps") == "StandardRgb" and text(key, "deviceLightingType") == "Default",
          "Expected standard keyboard lighting.")
    model = node(key, "modelId")
    if len(model):
        check(text(model, "usbVid") == "6940" and text(model, "usbPid") == "6957",
              "This copy belongs to a different keyboard.")
    else:
        check(not (model.text or "").strip(), "Unsupported keyboard model field.")
        doc["notes"].append("The copy lacks a USB model. Check that it came from a K95 RGB Platinum.")
    channel = single(node(group, "value/ptr_wrapper/data/channelProperties"), "channel")
    check(text(channel, "key") == "0", "Expected lighting channel 0.")
    lights = node(single(node(channel, "value"), "lighting object"), "ptr_wrapper/data")
    hardware = single(node(data("HardwareActionsProperty::Proxy"), "properties"), "hardware action group")
    check(text(hardware, "key/types") == "0" and text(hardware, "key/identifier") == "",
          "Unknown hardware action group.")
    actions = node(hardware, "value/ptr_wrapper/data")
    settings = {}
    for prop in ("WinlockProperty", "ProfileIndicatorProperty"):
        if ("Keyboard", prop) in groups:
            settings[prop] = data(prop)
    for prop in ("BrightnessIndicatorProperty", "WinlockIndicatorProperty"):
        if ("Keyboard", prop + "::Proxy") in groups:
            options = node(data(prop + "::Proxy"), "properties")
            choice = single([entry for entry in options if text(entry, "key") == "false"], prop)
            settings[prop] = node(choice, "value/ptr_wrapper/data")
    return doc, lights, actions, settings


def colour(value):
    match = re.fullmatch(r"(rgb|rgba)\(([0-9. eE+\-]{1,100})\)", value)
    check(match, "Unsupported colour.")
    components = [float(x) for x in match[2].split()]
    check(len(components) == len(match[1]) and all(0 <= x <= 1 for x in components),
          "Colour outside the supported range.")
    return "#" + "".join(f"{int(c * 255 + 0.5):02X}" for c in components).ljust(8, "F")


def settings(doc, fields):
    if "WinlockProperty" in fields:
        flags = ("disableWinKey", "disableAltTab", "disableAltF4", "disableShiftTab", "disableEncryption")
        doc["winLock"] = sum(1 << i for i, tag in enumerate(flags)
                             if boolean(text(fields["WinlockProperty"], tag)))
    for prop, tag, name, default in (
        ("Brightness", "indicatorColor", "Brightness", None),
        ("Profile", "profileIndicatorColor", "Profile", "#FF0000"),
        ("Winlock", "enabledIndicatorColor", "Locked", "#00FFFF"),
        ("Winlock", "disabledIndicatorColor", "Unlocked", "#FF0000"),
    ):
        parent = fields.get(prop + "IndicatorProperty")
        if parent is None:
            continue
        if default is None:
            value = colour(text(parent, tag))[:7]
        else:
            optional = node(parent, tag)
            value = default if boolean(text(optional, "nullopt")) else colour(text(optional, "data"))[:7]
        doc["indicators"][name] = value


EFFECT_NAMES = {
    "Static": "Static", "Solid": "Solid", "Gradient": "Gradient", "Wave": "Wave",
    "Ripple": "Ripple", "ColorPulse": "Pulse", "ColorWave": "Colour wave", "ColorShift": "Shift",
    "SpiralRainbow": "Spiral rainbow", "RainbowWave": "Rainbow wave", "Type": "Type",
    "Rain": "Rain", "Visor": "Visor",
}


def lighting(doc, lights, names):
    for item in node(lights, "base/layers"):
        base = node(item, "ptr_wrapper/data/base")
        animation = node(item, "ptr_wrapper/data/lighting")
        kind = names.get(animation)
        check(kind and kind.endswith("Lighting") and kind[:-8] in EFFECT_NAMES, "Unknown layer type.")
        effect = EFFECT_NAMES[kind[:-8]]
        data = node(animation, "ptr_wrapper/data")
        if effect == "Type" and number(text(data, "typeLightingBehavior"), 1):
            effect = "Type ripple"
        option = text(base, "option")
        check(option in ("ConcreteLeds", "AllLeds"), "Unknown LED selection.")
        selection = "All LEDs"
        if option == "ConcreteLeds":
            # iCUE's lighting identifiers G3, G6 ... G18 mean physical G1, G2 ... G6.
            aliases = {f"G{3 * n}": f"G{n}" for n in range(1, 7)}
            keys = []
            for entry in node(base, "keys"):
                check(not len(entry), "Unknown LED identifier.")
                key = label(entry.text, 80)
                check(not re.fullmatch("G[0-9]+", key) or key in aliases, "Unknown Platinum G-key LED.")
                keys.append(aliases.get(key, key))
            check(len(keys) == len(set(keys)), "Duplicate lighting key.")
            selection = " ".join(keys) or "No LEDs"
        if effect == "Static" or effect in ("Gradient", "Solid", "Ripple", "Wave"):
            node(data, "base/transitions")
        colors = [colour(text(point, "color")) for point in data.findall("base/transitions/*")]
        if effect == "Static":
            check(len(colors) == 1, "Expected a static colour.")
            colors[0] = colors[0][:7] + f"{number(text(data, 'opacity'), 255):02X}"
        elif boolean(text(data, "random", default="false")):
            colors = []
            doc["notes"].append("This preset uses random colours. Saved alternatives are omitted.")
        elif not colors and data.find("colors") is not None:
            for component in node(data, "colors"):
                if component.tag == "cereal_class_version":
                    continue
                argb = number(component.text or "")
                colors.append(f"#{argb & 0xffffff:06X}{argb >> 24:02X}")
            check(len(colors) == 2, "Expected a preset colour pair.")
        layer(doc, text(base, "name"), effect, boolean(text(base, "enabled")), selection, colors)


def macro(data, names):
    events = node(data, "events")
    check(len(events) <= MAX_STEPS, "A macro exceeds 4096 events.")
    result = []
    for event in events:
        kind = names.get(event)
        detail = node(event, "ptr_wrapper/data")
        if kind == "KeyboardMacroActionEvent":
            verbs = {"KeyPress": "Down", "KeyRelease": "Up", "KeyStroke": "Tap"}
            sub = text(detail, "sub")
            keys = node(detail, "keys")
            check(sub in verbs and 1 <= len(keys) <= 32, "Unknown keyboard event.")
            result.append(verbs[sub] + " " + "+".join(label(k.text, 80) for k in keys))
        elif kind == "DelayMacroActionEvent":
            if boolean(text(detail, "useRandom")):
                low = number(text(detail, "delayMin"))
                high = number(text(detail, "delayMax"))
                check(low <= high, "Reversed random delay.")
                result.append(f"{low}–{high}ms")
            else:
                result.append(f"{number(text(detail, 'delay'))}ms")
        else:
            raise ValueError("Unknown macro event.")
    return result


def assignments(doc, actions, names):
    items = node(actions, "base/actions")
    for item in items:
        obj = node(item, "first")
        data = node(obj, "ptr_wrapper/data")
        key = text(item, "second/key")
        check(text(item, "second/layer") == "StandardLayer" and text(item, "second/event") == "Click"
              and text(item, "second/distance") == "0", "Unknown hardware binding.")
        check(not data.findall("base/attachedActions/*"), "Attached actions are unsupported.")
        kind = names.get(obj)
        mode = text(data, "base/executionHints/execHint", default="Unspecified")
        if kind == "KeyRemapAction":
            keys = node(data, "keyStroke")
            if len(keys):
                kind, steps = "Combination", ["+".join(label(k.text, 80) for k in keys)]
            else:
                kind, steps = "Remap", [text(data, "keyName")]
        elif kind == "MacroAction":
            kind, steps = "Macro", macro(data, names)
        elif kind == "MediaAction":
            kind, steps = "Media", [text(data, "action")]
        elif kind == "TextAction":
            kind, steps = "Text", ["Text omitted for privacy"]
        else:
            raise ValueError("Unknown action in the hardware profile.")
        binding(doc, key, kind, text(data, "base/name"), mode, steps)


def inspect_xml(raw, slot=None, *, compressed=False):
    check(len(raw) <= MAX_INPUT, "Profile exceeds 16 MiB.")
    decoded = (unpack(raw) if compressed else raw).decode("utf-8-sig")
    check("\0" not in decoded and "<!DOCTYPE" not in decoded and "<!ENTITY" not in decoded,
          "Use plain UTF-8 XML without document types or entities.")
    try:
        root = ET.fromstring(decoded, parser=ET.XMLParser(target=BoundedTree()))
    except ET.ParseError as exc:
        raise ValueError("Malformed profile XML.") from exc
    check(root.tag == "cereal" and len(root) == 1, "Expected one hardware profile.")
    profile = node(root, "profile")
    version = text(profile, "cereal_class_version")
    names = types(root)
    if version == "506" and not compressed:
        doc, lights, actions, fields = local_profile(profile, names)
        check(slot is None or doc["slot"] == slot, "The selected slot differs from the cache.")
    else:
        check(version == "203" and text(profile, "isAdvancedMode") == "true",
              "Expected a Platinum advanced hardware profile (203) or local copy (506).")
        doc = draft("Slot model", "Untitled", slot)
        doc["notes"].append("The model has no slot name or USB identity. Verify its source.")
        lights = node(profile, "LightingsProperty/ptr_wrapper/data")
        actions = node(profile, "ActionsProperty/ptr_wrapper/data")
        fields = {prop: node(profile, prop + "/ptr_wrapper/data") for prop in (
            "WinlockProperty", "BrightnessIndicatorProperty", "WinlockIndicatorProperty",
            "ProfileIndicatorProperty") if profile.find(prop) is not None}
    settings(doc, fields)
    lighting(doc, lights, names)
    assignments(doc, actions, names)
    doc["notes"].append("Model preview. Text payloads, animation timing and advanced playback options are omitted.")
    return doc
