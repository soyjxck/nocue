# SPDX-License-Identifier: GPL-3.0-or-later
"""Read one iCUE cereal XML export. No paths or commands in the XML are followed."""

import re
import xml.etree.ElementTree as ET
from collections import Counter

from actions import assignment, suggested_button
from backup import MIB, option, require

MAX_EXPORT = 16 * MIB
MAX_ITEMS = 2048
SOFTWARE_LIGHTS = {
    "AggregatedLightingsProperty", "AdvancedLightingsProperty", "BasicLightingsProperty", "LightingLinkProperty",
}
RAINBOW = ["#FF0000", "#FFFF00", "#00FF00", "#00FFFF", "#0000FF", "#FF00FF"]
PALETTE_EFFECTS = {
    "ColorShift": "colorCycle", "ColorCycle": "colorCycle", "ColorPulse": "breathing",
    "Breathing": "breathing", "ColorWave": "colorWave", "Rain": "rain", "Visor": "visor",
    "Marquee": "marquee", "Spinner": "spinner", "Heartbeat": "heartbeat",
    "Spiral": "spiral", "Arc": "arc", "Sequential": "wipe", "Stack": "stack",
    "RotaryStack": "stack", "PingPong": "pingPong", "Infinity": "figureEight", "Gate": "gate",
    "ColorWarp": "randomColors", "WaterColor": "watercolor", "Blink": "breathing", "Ripple": "ripple",
    "SingleColorVisor": "visor", "SingleColorPulse": "breathing",
}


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


def _field(node, tag, default=None):
    require(node is not None, "Missing data.")
    values = node.findall(tag)
    require(len(values) <= 1 and (not values or not len(values[0])), f"Ambiguous {tag} field.")
    return (values[0].text or "") if values else default


def _types(root):
    # cereal declares a type once with the high bit set. Subsequent objects carry only the low ID.
    names = {}
    for obj in root.iter():
        if obj.find("polymorphic_id") is None and obj.find("polymorphic_name") is None:
            continue
        name = _field(obj, "polymorphic_name")
        number = _field(obj, "polymorphic_id", "")
        if name:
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


def _palette(info, basic, simple, notes):
    if basic and simple == "Static":
        return [_field(info, "selectedColor", "")]
    values = [_field(v, "color", "") for v in info.findall("base/transitions/*")]
    if not values:
        values = [v.text or "" for v in info.findall("colorArray/*")]
    if not values and simple == "WaterColor":
        notes.append("The background is lost. Random mode uses a noCUE rainbow palette.")
        if _field(info, "isRandom") == "true":
            return RAINBOW
        for tag in ("colors/first", "colors/second"):
            raw = _field(info, tag, "")
            require(re.fullmatch("[0-9]{1,8}", raw) and int(raw) <= 0xffffff, "Invalid packed RGB colour.")
            values.append(f"#{int(raw):06X}")
    if not values and simple == "Blink":
        values = [_field(info, tag, "") for tag in ("color1", "color2")]
        notes.append("Blink becomes a softer breathing effect.")
    if not values and simple in ("SingleColorPulse", "SingleColorVisor"):
        notes.append("Monochrome lighting has no saved RGB value. White is used.")
        return ["#FFFFFF"]
    if not values and basic:
        pair = info.find("alternatingColors")
        if pair is not None and info.findtext("color") == "2":
            values = [_field(pair, "first", ""), _field(pair, "second", "")]
        notes.append("Only a saved palette is used. Random colours and effect-specific parameters are lost.")
    if not values:
        single = _field(info, "selectedColor" if basic else "color", "")
        if single:
            values = [single]
    require(1 <= len(values) <= 256, "Missing or excessive colour transitions.")
    return values


def _light_cache(root):
    # Only unique cereal object definitions can be a reference target. Keep converted
    # metadata, never XML subtrees that many references could expand repeatedly.
    ids = Counter(int(node.text) for node in root.iterfind(".//ptr_wrapper/id")
                  if re.fullmatch("[0-9]{1,10}", node.text or ""))
    return {n & 0x7fffffff: None for n, count in ids.items() if 0x80000000 < n <= 0xffffffff and count == 1}


def _read_light(obj, kind, cache, *, layer):
    wrappers = obj.findall("ptr_wrapper")
    require(len(wrappers) == 1, "Missing or ambiguous lighting object.")
    wrapper = wrappers[0]
    require(_field(wrapper, "valid", "1") in ("1", "true"), "Invalid lighting object.")
    raw = _field(wrapper, "id")
    require(raw is None or re.fullmatch("[0-9]{1,10}", raw), "Invalid lighting reference.")
    number = int(raw) if raw is not None else None
    data = wrapper.findall("data")
    name = kind(obj)
    if not data:
        saved = cache.get(number)
        require(len(wrapper) == 1 and saved and saved[:2] == (layer, name)
                and all(c.tag in ("polymorphic_id", "polymorphic_name", "ptr_wrapper", "cereal_class_version") for c in obj),
                "Unknown, ambiguous or mismatched lighting reference.")
        item = saved[2]
        return {**item, "notes": [*item["notes"], "Reused a previously read software lighting object."]}
    require(len(data) == 1 and (number is None or 0x80000000 < number <= 0xffffffff),
            "Ambiguous lighting object data.")
    item = {"type": name, "notes": []}
    if layer:
        item["name"] = _label(data[0].findtext("base/name"))
        item["effect"] = _layer(data[0], kind, item, cache)
    else:
        item["effect"] = _effect(data[0], name, False, item["notes"])
    if number is not None and (number & 0x7fffffff) in cache:
        cache[number & 0x7fffffff] = (layer, name, item)
    return item


def _layer(data, kind, item, cache):
    base = data.find("base")
    require(base is not None and _field(base, "enabled") == "true", "Disabled or incomplete layer.")
    require(len(data.findall("base")) == len(base.findall("executionHints")) == 1
            and _field(base, "executionHints/startWithProfile") == "true"
            and all(_field(base, f"executionHints/{k}", "false") == "false"
                    for k in ("startOnKeyPress", "stopOnKeyPress", "stopOnKeyRelease"))
            and _field(base, "executionHints/stopAfterTimes", "-1") == "-1"
            and _field(base, "executionHints/playOption", "Standard") == "Standard",
            "Triggered or limited lighting layer.")
    notes = item["notes"]
    leds = base.findall("keys/*")
    if leds or base.findtext("option") != "AllLeds":
        item["led_count"] = len(leds)
        item["first_leds"] = [_label(led.text) for led in leds[:12]]
        notes.append("The LED mask is lost. This effect covers the entire selected target.")
    if item["type"] == "BasicLightingLayer":
        effect = _field(data, "effect", "")
        params = [p.find("value") for p in data.findall("params/*") if _field(p, "key") == effect]
        require(len(params) == 1, "Missing or ambiguous basic lighting parameters.")
        item["type"] = _label(effect)
        return _effect(params[0], effect, True, notes)
    require(item["type"] == "AdvancedLightingLayer", "Unknown layer type.")
    effects = data.findall("lighting")
    require(len(effects) == 1, "Missing or ambiguous effect.")
    result = _read_light(effects[0], kind, cache, layer=False)
    item["type"] = result["type"]
    notes.extend(result["notes"])
    return result["effect"]


def _effect(info, effect, basic, notes):
    require(info is not None, "Missing lighting effect.")
    opacity = _field(info, "opacity", "255")
    brightness = _field(info, ".//brightness", "10")
    require(re.fullmatch("[0-9]{1,3}", opacity) and int(opacity) <= 255
            and re.fullmatch("[0-9]{1,2}", brightness) and int(brightness) <= 10,
            "Unknown opacity or brightness.")
    simple = (effect.removeprefix("Basic").removeprefix("Dram") if basic else effect.removesuffix("Lighting"))
    target = PALETTE_EFFECTS.get(simple)
    if effect in ("StaticLighting", "SolidLighting", "GradientLighting", "WaveLighting", "BasicStatic") or target:
        values = _palette(info, basic, simple, notes)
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
        if len(palette) == 1 and target in (None, "colorWave", "colorCycle"):
            if effect == "WaveLighting" or target == "colorWave":
                raise ValueError("Single-colour travelling wave.")
            return {"kind": "static", "colors": palette}
        target = target or ("colorWave" if effect == "WaveLighting" else "colorCycle")
    else:
        target = {
            "RainbowLighting": "colorCycle", "BasicRainbow": "colorCycle", "DramRainbow": "colorCycle",
            "RainbowChannelLighting": "relay", "BasicRainbowChannel": "relay",
            "RainbowWaveLighting": "rainbowWave", "BasicRainbowWave": "rainbowWave",
            "SpiralRainbowLighting": "spiral", "BasicSpiralRainbow": "spiral",
        }.get(effect)
        require(target, "Unsupported lighting effect.")
        if opacity != "255" or brightness != "10":
            # The built-in rainbow wave generates hues at full intensity and ignores its palette.
            if target == "rainbowWave":
                target = "colorWave"
            palette = [_rgb(color, int(opacity), int(brightness)) for color in RAINBOW]
            notes.append("Opacity and brightness are flattened against black in a six-colour rainbow.")
        else:
            palette = RAINBOW if target in ("spiral", "colorCycle", "relay") else ["#FFFFFF"]
    notes.append("Animation, timing and direction use a noCUE approximation.")
    speed = {"1": 25, "2": 50, "3": 75}.get(info.findtext("speed"), 50)
    return {"kind": target, "colors": palette, "speed": speed, "reverse": info.findtext("clockwise") == "false"}


def _groups(node, context):
    # Keep the source device family and channel visible, including for several identically named layers.
    if node.tag == "default_actions":
        return
    if node.tag in ("actions", "layers"):
        yield node, context
        return
    key = node.find("key")
    if key is not None:
        title = key.findtext("hidCaps") or key.findtext("capability") or key.findtext("modelId") or key.text
        extra = [_label(title), _label(key.findtext("deviceLightingType"))]
        context = [*context, *(s for s in extra if s and s != "Default")][-5:]
    for child in node:
        yield from _groups(child, context)


def _mouse_modes(root):
    for mode in root.findall("value0/dpiModes/*"):
        nodes = mode.findall("value/ptr_wrapper/data")
        yield _label(mode.findtext("key")), nodes[0] if len(nodes) == 1 else None
    # Older software exports store the two mode records inline, often as empty placeholders.
    for tag in ("dpiMode", "dpiModeAdditional"):
        for mode in root.findall(f"value0/{tag}"):
            if mode.find("settings/*") is not None:
                yield tag, mode


def _dpi_modes(root, add):
    for model, data in _mouse_modes(root):
        context = ["Mouse", model, _label(data.findtext("name")) if data is not None else ""]
        settings = data.findall("settings/*") if data is not None and len(data.findall("settings")) == 1 else []
        if data is None or not settings:
            add("O", context, "DPI mode")["skipped"] = "Missing or shared DPI settings."
            continue
        counts = Counter(s.findtext("key", "") for s in settings)
        enabled = set()
        disabled = set()
        separate = False
        for stage in settings:
            key = stage.findtext("key", "")
            entry = add("O", context, "DPI stage")
            entry["name"] = _label(key)
            try:
                require(counts[key] == 1 and _field(stage, "key") == key
                        and (key == "SniperDpi" or re.fullmatch("Dpi[1-5]", key)), "Unknown or duplicate DPI stage.")
                payloads = stage.findall("value/ptr_wrapper/data")
                require(len(payloads) == 1, "Missing or shared DPI stage.")
                payload = payloads[0]
                active = _field(payload, "enabled")
                if active == "false":
                    disabled.add(key)
                require(active == "true", "Disabled or incomplete DPI stage.")
                independent = _field(payload, "independent", "false")
                require(independent in ("true", "false"), "Invalid independent DPI switch.")
                x, y = _field(payload, "dpiX", ""), _field(payload, "dpiY", "")
                require(all(re.fullmatch("[0-9]{1,5}", n) and 100 <= int(n) <= 33000 for n in (x, y)),
                        "Expected DPI between 100 and 33000.")
                require(independent == "true" or x == y, "Conflicting linked DPI axes.")
                slot = "0" if key == "SniperDpi" else key[-1]
                current = "dpi.sniper" if slot == "0" else f"dpi.{slot}"
                require(slot != "0" or x == y, "Separate sniper axes are unsupported.")
                entry["values"] = {target: option(target, {"number": int(x)})
                                   for target in (current, f"dpi{slot}")}
                entry["notes"].append("Indicator colours are omitted. Map the stage count separately when available.")
                if independent == "true" and slot != "0":
                    separate = True
                    entry["notes"].append("Horizontal DPI only. Map vertical DPI and the separate-axis switch if supported.")
                    vertical = add("O", context, "Vertical DPI")
                    vertical.update(name=key, values={f"dpi.y.{slot}": {"number": int(y)}})
                enabled.add(key)
            except ValueError as exc:
                entry["skipped"] = str(exc)
        if separate:
            add("O", context, "Separate axes")["values"] = {"dpi.separate": {"switch": True}}
        if data.find("defaultIndex") is not None:
            default = add("O", context, "Default DPI stage")
            key = data.findtext("defaultIndex")
            if len(data.findall("defaultIndex")) != 1 or key not in enabled or key == "SniperDpi":
                default["skipped"] = "Missing, disabled or unsupported default DPI stage."
            else:
                default["values"] = {"dpi.step": {"choice": key[-1]}, "stage": {"number": int(key[-1])}}
                default["notes"].append("This selects a stage in the scene. Map its DPI separately.")
        stages = [f"Dpi{i}" for i in range(1, 6)]
        # A prefix count cannot express gaps. Absent or damaged stages need not be disabled.
        if set(counts) - {"SniperDpi"} == set(stages) and set(stages) <= enabled | disabled:
            count = add("O", context, "Enabled DPI steps")
            active = [s for s in stages if s in enabled]
            if active and active == stages[:len(active)]:
                count["values"] = {"dpi.count": {"number": len(active)}}
                count["notes"].append("This changes how many steps the DPI button cycles through.")
            else:
                count["skipped"] = "Enabled DPI steps must start at step 1 with no gaps."


def cereal(raw):
    """Parse either kind of iCUE file with the same bounds and XML policy."""
    require(len(raw) <= MAX_EXPORT, "Choose an XML export up to 16 MiB.")
    try:
        text = raw.decode("utf-8-sig")
        require("\0" not in text and "<!DOCTYPE" not in text and "<!ENTITY" not in text,
                "Choose UTF-8 XML without DTDs or entities.")
        root = ET.fromstring(text, parser=ET.XMLParser(target=_BoundedTree()))
    except (ET.ParseError, UnicodeError) as exc:
        raise ValueError("Choose a valid UTF-8 iCUE XML file.") from exc
    require(root.tag == "cereal" and len(root) == 1 and root[0].tag == "value0", "Expected an iCUE cereal file.")
    return root


def inspect_export(raw):
    root = cereal(raw)
    profiles = root.findall("./value0/profile")
    require(len(profiles) == 1, "Expected a single exported iCUE profile.")
    profile = profiles[0]
    require(all(_field(node, "isHardware", "false") == "false" for node in (root[0], profile)),
            "Choose a software profile.")
    name = _label(_field(profile, "name"))
    require(name and len(profile.findall("properties")) == 1, "Missing profile name or properties.")
    kind = _types(root)
    shared_lights = _light_cache(root)
    skipped = Counter()
    for value in root[0]:
        if value.tag not in ("cereal_class_version", "profile", "dpiModes", "dpiMode", "dpiModeAdditional", "isHardware") and (
                len(value) or _label(value.text)):
            skipped[value.tag] += 1
    for value in profile:
        if value.tag not in ("properties", "cereal_class_version", "name", "exporterVersion", "id", "hash", "isHardware"):
            if len(value) or _label(value.text):
                skipped[value.tag] += 1
    items = {}
    counts = Counter()

    def add(prefix, context, kind_name):
        require(len(items) < MAX_ITEMS, "More than 2048 layers, assignments and options.")
        counts[prefix] += 1
        entry = {"source": context, "type": kind_name, "notes": []}
        items[f"{prefix}{counts[prefix]}"] = entry
        return entry

    _dpi_modes(root, add)
    for category in profile.findall("properties/*"):
        family = _label(category.findtext("key")) or "Unknown"
        if category.find("value/properties") is None:
            skipped["Unrecognized property group"] += 1
        for prop in category.findall("value/properties/*"):
            prop_type = kind(prop).removesuffix("::Proxy")
            if prop_type == "AngleSnappingProperty" and family == "Mouse":
                entry = add("O", [family], prop_type)
                try:
                    switch = _field(prop, "ptr_wrapper/data/enabled")
                    require(switch in ("true", "false"), "Unknown angle snapping switch.")
                    entry["values"] = {"snap": {"switch": switch == "true"}}
                    entry["notes"].append("Only the switch transfers. The snapping strength is lost.")
                except ValueError as exc:
                    entry["skipped"] = str(exc)
                continue
            if prop_type not in SOFTWARE_LIGHTS | {"ActionsProperty"}:
                skipped[prop_type] += 1
                continue
            if not any(g.tag in ("actions", "layers", "default_actions") for g in prop.iter()):
                skipped[f"{prop_type} without layers or actions"] += 1
            skipped["factory assignments"] += sum(len(g) for g in prop.iter("default_actions"))
            for group, context in _groups(prop, [family]):
                keys = group.tag == "actions"
                if keys != (prop_type == "ActionsProperty"):
                    skipped[group.tag] += len(group)
                    continue
                for obj in group:
                    target = obj.find("first") if keys else obj
                    entry = add("K" if keys else "L", context, kind(target))
                    if target is not None:
                        entry["name"] = _label(target.findtext("ptr_wrapper/data/base/name"))
                    try:
                        if keys:
                            entry["button"] = _label(obj.findtext("second/key") or obj.findtext("second/first"))
                            require(entry["button"], "Missing trigger button.")
                            entry["job"], entry["playback"] = assignment(obj, kind)
                            hint = suggested_button(entry["button"])
                            if hint:
                                entry["suggested_button"] = hint
                        else:
                            entry.update(_read_light(obj, kind, shared_lights, layer=True))
                    except ValueError as exc:
                        entry["skipped"] = str(exc)
    if not items:
        skipped["No supported property layout found"] += 1
    return {"profile": name, "exporter": _label(profile.findtext("exporterVersion")),
            "items": items, "other_fields_skipped": dict(+skipped)}
