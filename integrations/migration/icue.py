# SPDX-License-Identifier: GPL-3.0-or-later
"""Read one iCUE cereal XML export. No paths or commands in the XML are followed."""

import re
import xml.etree.ElementTree as ET
from collections import Counter

from actions import assignment
from backup import MIB, require

MAX_EXPORT = 16 * MIB
MAX_ITEMS = 2048
SOFTWARE_LIGHTS = {
    "AggregatedLightingsProperty", "AdvancedLightingsProperty", "BasicLightingsProperty", "LightingLinkProperty",
}
RAINBOW = ["#FF0000", "#FFFF00", "#00FF00", "#00FFFF", "#0000FF", "#FF00FF"]


class _BoundedTree(ET.TreeBuilder):
    count = depth = 0

    def start(self, tag, attrs):
        self.count += 1
        self.depth += 1
        require(self.count <= 250000 and self.depth <= 96 and len(tag) <= 128 and len(attrs) <= 16,
                "Profile XML is too large or deeply nested.")
        return super().start(tag, attrs)

    def end(self, tag):
        self.depth -= 1
        return super().end(tag)

    def doctype(self, *args):
        raise ValueError("XML document types are not supported.")


def _label(text):
    return (text or "").strip()[:100]


def _types(root):
    # cereal declares a type once with the high bit set. Subsequent objects carry only the low ID.
    names = {}
    for obj in root.iter():
        name = obj.findtext("polymorphic_name")
        if name:
            number = obj.findtext("polymorphic_id", "")
            require(len(name) <= 128 and re.fullmatch("[0-9]{1,10}", number), "Invalid cereal type.")
            require(0 < int(number) <= 0xffffffff, "Invalid cereal type number.")
            index = int(number) & 0x7fffffff
            require(names.setdefault(index, name) == name, "Conflicting cereal types.")

    def kind(obj):
        if obj is None:
            return "Unknown"
        value = obj.findtext("polymorphic_id", "")
        if not re.fullmatch("[0-9]{1,10}", value):
            return "Unknown"
        if not 0 < int(value) <= 0xffffffff:
            return "Unknown"
        return names.get(int(value) & 0x7fffffff, "Unknown")

    return kind


def _rgb(value, opacity, brightness):
    if re.fullmatch("#(?:[0-9a-fA-F]{2})?[0-9a-fA-F]{6}", value):
        rgb = bytes.fromhex(value[1:])
        alpha = rgb[0] / 255 if len(rgb) == 4 else 1
        channels = rgb[-3:]
    else:
        # Newer iCUE 5 builds use normalized floats, including fractional alpha.
        match = re.fullmatch(r"(rgba?)\(([0-9eE.+ \t-]{5,100})\)", value)
        require(match, "Unknown colour encoding.")
        numbers = match[2].split()
        require(len(numbers) == len(match[1]), "Invalid RGB values.")
        try:
            parts = [float(n) for n in numbers]
        except ValueError as exc:
            raise ValueError("Invalid RGB values.") from exc
        require(all(0 <= n <= 1 for n in parts), "Invalid RGB values.")
        channels = [255 * n for n in parts[:3]]
        alpha = parts[3] if len(parts) == 4 else 1
    factor = alpha * opacity / 255 * brightness / 10
    return "#" + "".join(f"{int(n * factor + 0.5):02X}" for n in channels)


def _effect(layer, kind, item):
    data = layer.find("ptr_wrapper/data")
    require(data is not None, "Missing or shared lighting layer.")
    base = data.find("base")
    require(base is not None and base.findtext("enabled") == "true", "Disabled or incomplete layer.")
    require(base.findtext("executionHints/startWithProfile") == "true"
            and all(base.findtext(f"executionHints/{k}", "false") == "false"
                    for k in ("startOnKeyPress", "stopOnKeyPress", "stopOnKeyRelease"))
            and base.findtext("executionHints/stopAfterTimes", "-1") == "-1"
            and base.findtext("executionHints/playOption", "Standard") == "Standard",
            "Triggered or limited lighting layer.")
    notes = item["notes"]
    leds = base.findall("keys/*")
    if leds or base.findtext("option") != "AllLeds":
        item["led_count"] = len(leds)
        item["first_leds"] = [_label(led.text) for led in leds[:12]]
        notes.append("The LED mask is lost. This effect covers the entire selected target.")
    if kind(layer) == "BasicLightingLayer":
        effect = data.findtext("effect")
        info = next((p.find("value") for p in data.findall("params/*") if p.findtext("key") == effect), None)
    else:
        require(kind(layer) == "AdvancedLightingLayer", "Unknown layer type.")
        effect = kind(data.find("lighting"))
        info = data.find("lighting/ptr_wrapper/data")
    item["type"] = _label(effect)
    require(info is not None, "Missing or shared lighting effect.")
    opacity = info.findtext("opacity", "255")
    brightness = info.findtext(".//brightness", "10")
    require(re.fullmatch("[0-9]{1,3}", opacity) and int(opacity) <= 255
            and re.fullmatch("[0-9]{1,2}", brightness) and int(brightness) <= 10,
            "Unknown opacity or brightness.")
    if effect in ("StaticLighting", "SolidLighting", "GradientLighting", "WaveLighting", "BasicStatic"):
        if effect == "BasicStatic":
            values = [info.findtext("selectedColor", "")]
        else:
            values = [v.findtext("color", "") for v in info.findall("base/transitions/*")]
        require(1 <= len(values) <= 256, "Missing or excessive colour transitions.")
        palette = []
        for raw in values:
            color = _rgb(raw, int(opacity), int(brightness))
            if not palette or color != palette[-1]:
                palette.append(color)
        if len(palette) > 2 and palette[0] == palette[-1]:
            palette.pop()
        require(len(palette) <= 8, "More than eight colours.")
        if opacity != "255" or brightness != "10" or any(
                v.startswith("rgba(") or (len(v) == 9 and v[1:3].lower() != "ff") for v in values):
            notes.append("Opacity and brightness are flattened against black.")
        if len(palette) == 1:
            if effect == "WaveLighting":
                raise ValueError("Single-colour travelling wave.")
            return {"kind": "static", "colors": palette}
        target = "colorWave" if effect == "WaveLighting" else "colorCycle"
    else:
        target = {
            "RainbowLighting": "colorCycle", "BasicRainbow": "colorCycle",
            "RainbowWaveLighting": "rainbowWave", "BasicRainbowWave": "rainbowWave",
            "SpiralRainbowLighting": "spiral", "BasicSpiralRainbow": "spiral",
        }.get(effect)
        require(target, "Unsupported lighting effect.")
        require(opacity == "255" and brightness == "10", "Dimmed rainbow effect.")
        palette = RAINBOW if target == "spiral" else ["#FFFFFF"]
    notes.append("Animation, timing and direction use a noCUE approximation.")
    speed = {"1": 25, "2": 50, "3": 75}.get(info.findtext("speed"), 50)
    return {"kind": target, "colors": palette, "speed": speed, "reverse": info.findtext("clockwise") == "false"}


def _groups(node, context):
    # Keep the source device family and channel visible, including for several identically named layers.
    if node.tag in ("actions", "layers"):
        yield node, context
        return
    key = node.find("key")
    if key is not None:
        title = key.findtext("hidCaps") or key.findtext("capability") or key.text
        extra = [_label(title), _label(key.findtext("deviceLightingType"))]
        context = [*context, *(s for s in extra if s and s != "Default")][-5:]
    for child in node:
        yield from _groups(child, context)


def inspect_export(raw):
    require(len(raw) <= MAX_EXPORT, "Choose an XML export up to 16 MiB.")
    try:
        text = raw.decode("utf-8-sig")
        require("\0" not in text and "<!DOCTYPE" not in text and "<!ENTITY" not in text,
                "Choose UTF-8 XML without DTDs or entities.")
        root = ET.fromstring(text, parser=ET.XMLParser(target=_BoundedTree()))
    except (ET.ParseError, UnicodeError) as exc:
        raise ValueError("Choose a valid UTF-8 XML .cueprofile export.") from exc
    profiles = root.findall("./value0/profile")
    require(root.tag == "cereal" and len(root) == 1 and len(profiles) == 1, "Expected a single exported iCUE profile.")
    profile = profiles[0]
    require(profile.findtext("isHardware", "false") == "false", "Choose a software profile.")
    name = _label(profile.findtext("name"))
    require(name and profile.find("properties") is not None, "Missing profile name or properties.")
    kind = _types(root)
    skipped = Counter()
    for value in root[0]:
        if value.tag not in ("cereal_class_version", "profile") and (len(value) or _label(value.text)):
            skipped[value.tag] += 1
    for value in profile:
        if value.tag not in ("properties", "cereal_class_version", "name", "exporterVersion", "id", "hash"):
            if len(value) or _label(value.text):
                skipped[value.tag] += 1
    items = {}
    counts = Counter()
    for category in profile.findall("properties/*"):
        family = _label(category.findtext("key")) or "Unknown"
        for prop in category.findall("value/properties/*"):
            prop_type = kind(prop).removesuffix("::Proxy")
            if prop_type not in SOFTWARE_LIGHTS | {"ActionsProperty"}:
                skipped[prop_type] += 1
                continue
            skipped["factory assignments"] += sum(len(g) for g in prop.iter("default_actions"))
            for group, context in _groups(prop, [family]):
                keys = group.tag == "actions"
                if keys != (prop_type == "ActionsProperty"):
                    skipped[group.tag] += len(group)
                    continue
                for obj in group:
                    require(len(items) < MAX_ITEMS, "More than 2048 layers and assignments.")
                    prefix = "K" if keys else "L"
                    counts[prefix] += 1
                    entry = {"source": context, "notes": []}
                    items[f"{prefix}{counts[prefix]}"] = entry
                    target = obj.find("first") if keys else obj
                    entry["type"] = kind(target)
                    if target is not None:
                        entry["name"] = _label(target.findtext("ptr_wrapper/data/base/name"))
                    try:
                        if keys:
                            entry["button"] = _label(obj.findtext("second/key") or obj.findtext("second/first"))
                            require(entry["button"], "Missing trigger button.")
                            entry["job"], entry["playback"] = assignment(obj, kind)
                        else:
                            entry["effect"] = _effect(obj, kind, entry)
                    except ValueError as exc:
                        entry["skipped"] = str(exc)
    if not items:
        skipped["No supported property layout found"] += 1
    return {"profile": name, "exporter": _label(profile.findtext("exporterVersion")),
            "items": items, "other_fields_skipped": dict(+skipped)}
