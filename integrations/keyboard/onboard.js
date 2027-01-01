// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

(() => {
    const $ = id => document.getElementById(id);
    const {isDraft, isPacked, redK70, validName} = LegacyLighting;
    const models = new Map([
        ["1B17", "K65 RGB"], ["1B37", "K65 LUX RGB"], ["1B39", "K65 RGB RAPIDFIRE"],
        ["1B13", "K70 RGB"], ["1B33", "K70 LUX RGB"], ["1B38", "K70 RGB RAPIDFIRE"],
        ["1B11", "K95 RGB"], ["1B4F", "K68 RGB"], ["1B20", "STRAFE RGB"],
        ["1B40", "K63 (wired red)"], ["1B3F", "K68 (red)"],
        ["1B15", "STRAFE (red, first version)"], ["1B44", "STRAFE (red)"],
        ["1B2E", "M65 PRO RGB"], ["1B1E", "SCIMITAR RGB"], ["1B12", "M65 RGB"],
        ["1B14", "SABRE RGB OPTICAL (first version)"], ["1B19", "SABRE RGB LASER"],
        ["1B2F", "SABRE RGB"], ["1B32", "SABRE RGB OPTICAL"],
    ]);
    const isColor = text => typeof text === "string" && /^#[A-F0-9]{6}$/.test(text);
    const isDigest = text => typeof text === "string" && /^[a-f0-9]{64}$/.test(text);
    const red = new Set(["1B40", "1B3F", "1B15", "1B44"]);
    const mouseSpecs = new Map([
        ["1B2E", [2, 12000, "0306"]], ["1B1E", [4, 12000, "0304"]], ["1B12", [2, 8200, "0302"]],
        ["1B14", [3, 6400, "0302"]], ["1B19", [3, 8200, "0302"]],
        ["1B2F", [3, 10000, "0304"]], ["1B32", [3, 6400, "0304"]]
    ]);
    const mouseZones = new Map([...mouseSpecs].map(([pid, [count]]) => [pid, count]));
    const maxDpi = pid => mouseSpecs.get(pid)[1];
    const isMono = data => red.has(data?.pid) || redK70.has(data?.pid);
    const visible = (data, value) => isMono(data) ? value.slice(0, 3) + "0000" : value;
    const describe = (data, color) => isMono(data) ? "Red " + redLevel(color) : color;
    const redHex = n => "#" + n.toString(16).padStart(2, "0").toUpperCase() + "0000";
    const redLevel = color => parseInt(color.slice(1, 3), 16);
    const monochrome = color => redHex(Math.max(...color.slice(1).match(/../g).map(hex => parseInt(hex, 16))));
    const stageNames = ["Sniper", "DPI1", "DPI2", "DPI3", "DPI4", "DPI5"];
    const settingNames = {default: "Default DPI", lift: "Lift distance", snap: "Angle snapping"};
    const liftLevels = ["", "1 · Low", "2 · Medium low", "3 · Medium", "4 · Medium high", "5 · High"];
    const settingLabel = (key, n) => key === "default" ? stageNames[n] : key === "lift" ? liftLevels[n] : (n ? "On" : "Off");
    const enabled = (mouse, i) => Boolean(mouse.mask & (1 << i));
    const editable = (data, name) => !stageNames.includes(name) || Boolean(data.mouse && enabled(data.mouse, stageNames.indexOf(name)));
    const validDpi = (pid, n) => Number.isInteger(n) && n >= 100 && n <= maxDpi(pid);
    const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
    let source, buttons, state, undo, copying, inputs, pending = 0;

    function validMouse(data) {
        const mouse = data.mouse, zones = mouseZones.get(data.pid);
        const extended = data.format === "nocue/onboard/3";
        if (data.layout !== 1 || !mouse || Object.keys(mouse).length !== (extended ? 6 : 5) ||
            (extended && ![0, 5].includes(mouse.snapByte)) ||
            !Number.isInteger(mouse.mask) || mouse.mask < 1 || mouse.mask > 63 ||
            !Number.isInteger(mouse.default) || mouse.default < 0 || mouse.default > 5 ||
            !enabled(mouse, mouse.default) || !Number.isInteger(mouse.lift) || mouse.lift < 1 ||
            mouse.lift > 5 || ![0, 1].includes(mouse.snap) || !Array.isArray(mouse.stages) ||
            mouse.stages.length !== 6) return false;
        const expected = [Array.from({length: zones}, (_, i) => ["Zone" + (i + 1), i]),
            stageNames.map((name, i) => [name, zones + i])];
        return same(expected, data.rows) && mouse.stages.every((pair, i) => Array.isArray(pair) && pair.length === 2 &&
            (pair.every(n => validDpi(data.pid, n)) || (!enabled(mouse, i) && same(pair, [0, 0]))));
    }

    function validate(data) {
        if (isDraft(data)) return LegacyLighting.read(data, JSON.parse($("keyboardData").textContent).rows);
        const invalid = new Error("Open a noCUE lighting draft or a slot backup created by onboard.py.");
        const legacy = data?.format === "nocue/onboard/1", zones = mouseZones.get(data?.pid);
        const extended = data?.format === "nocue/onboard/3" && zones;
        const minimum = ["1B4F", "1B3F", "1B40", "1B44"].includes(data?.pid) ? "0100" : "0120";
        const revision = zones ? mouseSpecs.get(data.pid)[2] : (data?.pid === "1B4F" ? "0324" : "0308");
        if ((!legacy && !extended && data?.format !== "nocue/onboard/2") || !models.has(data.pid) ||
            (legacy && (zones || red.has(data.pid) || ["1B4F", "1B20"].includes(data.pid))) ||
            (zones && !extended && !["1B2E", "1B1E"].includes(data.pid)) ||
            Object.keys(data).length !== (legacy ? 9 : zones ? 11 : 10) ||
            (!legacy && (!validName(data.names?.profile) || !validName(data.names?.slot) ||
                Object.keys(data.names).length !== 2)) ||
            (zones && !validMouse(data)) ||
            !Number.isInteger(data.slot) || data.slot < 1 || data.slot > (data.pid === "1B11" ? 3 : 1) ||
            !Number.isInteger(data.layout) || data.layout < 0 || data.layout > 4 ||
            typeof data.firmware !== "string" || !/^[0-9]{4}$/.test(data.firmware) ||
            data.firmware < minimum || (data.firmware >= "0300" && data.firmware !== revision) ||
            !isDigest(data.device) || !isDigest(data.profile) ||
            !Array.isArray(data.colors) || data.colors.length !== (zones ? zones + 6 : 144) || !data.colors.every(isColor) ||
            !Array.isArray(data.rows) || data.rows.length < 1 || data.rows.length > 10) throw invalid;
        const names = new Set(), addresses = new Set();
        for (const line of data.rows) {
            if (!Array.isArray(line) || !line.length || line.length > 18) throw invalid;
            for (const key of line) {
                if (!Array.isArray(key) || key.length !== 2) throw invalid;
                const [name, i] = key;
                if (typeof name !== "string" || !/^[A-Za-z0-9.,*/+=\[\]\-]{1,9}$/.test(name) ||
                    names.has(name) || !Number.isInteger(i) || i < 0 || i >= data.colors.length || addresses.has(i)) throw invalid;
                names.add(name);
                addresses.add(i);
            }
        }
        // The CLI independently reconstructs the complete address table and compares it with the keyboard.
        return data;
    }

    function status(message, warning = false) {
        $("status").textContent = message;
        $("status").classList.toggle("warning", warning);
    }

    function ink(hex) {
        const [r, g, b] = hex.slice(1).match(/../g).map(pair => parseInt(pair, 16) / 255)
            .map(n => n < .04045 ? n / 12.92 : ((n + .055) / 1.055) ** 2.4);
        return r * .2126 + g * .7152 + b * .0722 > .179 ? "#000" : "#FFF";
    }

    function changes() {
        const edit = {
            format: source.format.replace("/onboard/", "/paint/"), source,
            changes: Object.fromEntries(source.rows.flat().filter(([, i]) => state.colors[i] !== source.colors[i])
                .map(([name, i]) => [name, visible(source, state.colors[i])]))
        };
        if (state.names && !same(source.names, state.names)) {
            edit.names = Object.fromEntries(Object.entries(state.names).filter(([key, value]) => value !== source.names[key]));
        }
        if (state.stages && !same(source.mouse.stages, state.stages)) {
            edit.dpi = Object.fromEntries(stageNames.flatMap((key, i) =>
                same(source.mouse.stages[i], state.stages[i]) ? [] : [[key, state.stages[i]]]));
        }
        if (state.settings) {
            const changed = Object.entries(state.settings).filter(([key, value]) => value !== source.mouse[key]);
            if (changed.length) edit.settings = Object.fromEntries(changed);
        }
        return edit;
    }

    function refresh() {
        const lines = [];
        if (state.names) {
            for (const field of ["profile", "slot"]) {
                $(field + "Name").value = state.names[field];
                if (source.names[field] !== state.names[field]) {
                    const label = field === "slot" ? "Slot" : isDraft(source) ? "Profile" : "Profile (all slots)";
                    lines.push(label + '   "' + source.names[field] + '" → "' + state.names[field] + '"');
                }
            }
        }
        if (state.settings) {
            for (const [key, n] of Object.entries(state.settings)) {
                $(key).value = String(n);
                const old = source.mouse[key];
                if (n !== old) lines.push(settingNames[key] + "   " + settingLabel(key, old) + " → " + settingLabel(key, n));
            }
        }
        if (state.stages) {
            state.stages.forEach((pair, i) => {
                for (let axis = 0; axis < 2; axis++) inputs[i][axis].value = pair[axis];
                const previous = source.mouse.stages[i];
                if (!same(previous, pair)) lines.push(stageNames[i] + " X/Y   " + previous.join("/") + " → " + pair.join("/"));
            });
        }
        for (const [name, i] of source.rows.flat()) {
            const button = buttons.get(name), value = visible(source, state.colors[i]);
            const before = visible(source, source.colors[i]), different = before !== value;
            button.style.backgroundColor = value;
            button.style.color = ink(value);
            button.classList.toggle("changed", different);
            const old = describe(source, before), current = describe(source, value);
            button.title = name + " " + current + (different ? " (was " + old + ")" : "");
            button.setAttribute("aria-label", button.title);
            if (different) lines.push(name.padEnd(9) + old + " → " + current);
        }
        $("count").textContent = lines.length + (lines.length === 1 ? " change" : " changes");
        $("changes").textContent = lines.join("\n") || "No edits yet.";
        $("undo").disabled = undo.length === 0;
        $("reset").disabled = lines.length === 0;
        // Unchanged drafts can be downloaded too, including a freshly decoded frame.
        $("export").disabled = !isDraft(source) && !lines.length;
    }

    function change(next) {
        if (!same(state, next)) {
            undo.push(state);
            if (undo.length > 100) undo.shift();
            state = next;
            refresh();
            status(isDraft(source) ? "Download the draft to keep these changes." : "Edits stay in this tab until you export them.");
        }
    }

    function update(paint) {
        const colors = state.colors.slice();
        for (const [name, i] of source.rows.flat()) {
            const value = paint(name, i);
            if (editable(source, name) && isColor(value)) {
                const color = isMono(source) ? monochrome(value).slice(0, 3) + source.colors[i].slice(3) : value;
                colors[i] = isPacked(source) ? LegacyLighting.preview(color) : color;
            }
        }
        change({...state, colors});
    }

    const brush = () => isMono(source) ? redHex(Number($("brightness").value)) : ($("brush").value || "#7ce6cc").toUpperCase();
    const initial = () => ({
        colors: source.colors, names: source.names, stages: source.mouse?.stages,
        settings: source.format === "nocue/onboard/3"
            ? Object.fromEntries(Object.keys(settingNames).map(key => [key, source.mouse[key]])) : undefined
    });
    $("brightness").oninput = $("brush").oninput = () => {
        const color = brush(), actual = isPacked(source) ? LegacyLighting.preview(color) : color;
        $("draftSwatch").hidden = !isDraft(source);
        $("draftSwatch").style.backgroundColor = actual;
        const label = isMono(source) ? redLevel : value => value;
        $("hex").textContent = (actual === color ? "" : label(color) + " → ") + label(actual) +
            (isMono(source) ? " / 255" : "");
    };
    $("undo").onclick = () => { state = undo.pop(); refresh(); };
    $("reset").onclick = () => change(initial());
    $("fill").onclick = () => update(brush);
    $("wasd").onclick = () => update(name => ["W", "A", "S", "D"].includes(name) && brush());
    for (const field of ["profile", "slot"]) {
        const input = $(field + "Name");
        input.onchange = () => {
            if (!validName(input.value)) {
                refresh();
                return status("That name was discarded. Enter up to 15 printable UTF-16 units.", true);
            }
            change({...state, names: {...state.names, [field]: input.value}});
        };
    }

    function settingOptions(key, values) {
        const select = $(key);
        select.replaceChildren();
        for (const n of values) {
            const item = document.createElement("option");
            item.value = String(n);
            item.textContent = settingLabel(key, n);
            select.append(item);
        }
        select.disabled = values.length < 2;
        select.onchange = () => {
            const n = Number(select.value);
            if (!state.settings || select.disabled || !values.includes(n)) return refresh();
            change({...state, settings: {...state.settings, [key]: n}});
        };
    }

    function mouseEditor(mouse) {
        $("sensitivity").hidden = !mouse;
        $("layoutHelp").hidden = $("wasd").hidden = Boolean(mouse);
        $("stages").replaceChildren();
        $("mouseSettings").hidden = !state.settings;
        if (!mouse) return;
        const maximum = maxDpi(source.pid);
        $("dpiLimits").textContent = "Set horizontal (X) and vertical (Y) sensitivity between 100 and " +
            maximum.toLocaleString("en-US") + " DPI. Disabled stages stay unchanged.";
        if (state.settings) {
            settingOptions("default", mouse.default === 0 ? [0] : [1, 2, 3, 4, 5].filter(n => enabled(mouse, n)));
            settingOptions("lift", [1, 2, 3, 4, 5]);
            settingOptions("snap", [0, 1]);
            $("mouseInfo").textContent = mouse.default === 0
                ? "The saved Sniper default is read-only. Copy DPI transfers only X and Y values."
                : "Choose an enabled DPI stage as the default. Copy DPI transfers only X and Y values.";
        } else {
            $("mouseInfo").textContent = "Default " + stageNames[mouse.default] + " · Lift distance " + mouse.lift +
                " · Angle snapping " + (mouse.snap ? "on" : "off") + ". Read a fresh backup to edit these settings.";
        }
        inputs = mouse.stages.map((_, i) => {
            const group = document.createElement("fieldset");
            group.disabled = !enabled(mouse, i);
            const legend = document.createElement("legend");
            legend.textContent = stageNames[i] + (group.disabled ? " · Off" : "");
            group.append(legend);
            $("stages").append(group);
            return ["X", "Y"].map((name, axis) => {
                const label = document.createElement("label"), input = document.createElement("input");
                label.textContent = name;
                input.type = "number";
                input.min = "100";
                input.max = String(maximum);
                input.step = "1";
                input.onchange = () => {
                    const n = Number(input.value);
                    if (group.disabled || !validDpi(source.pid, n)) {
                        refresh();
                        return status("Value discarded. Use an integer between 100 and " + maximum + " DPI.", true);
                    }
                    const stages = state.stages.map(pair => pair.slice());
                    stages[i][axis] = n;
                    change({...state, stages});
                };
                label.append(input);
                group.append(label);
                return input;
            });
        });
    }

    function describeTarget(data) {
        const draft = isDraft(data);
        $("deviceHelp").hidden = draft;
        $("draftHelp").hidden = !draft;
        $("profileLabel").textContent = draft ? "Profile name" : "Profile name · shared by every slot";
        $("export").textContent = draft ? "Download draft" : "Export edits";
        $("copy").textContent = draft ? "Copy colours from backup or draft" : "Copy colours from another backup";
        if (draft) {
            $("draftModel").value = data.pid;
            $("draftLayout").value = data.layout;
            const name = redK70.get(data.pid) || models.get(data.pid);
            const mode = isPacked(data) ? (isMono(data) ? "8 red levels" : "512 colours") : "Slot 1 · Firmware 3.08";
            $("target").textContent = [name, data.pid, mode, data.layout, "Offline"].join(" · ");
            if (isPacked(data)) {
                $("draftHelp").textContent = isMono(data)
                    ? "The swatch previews one of eight red levels. Copying RGB uses the brightest channel."
                    : "Each channel has eight levels. The swatch shows the reduced colour. Paint a key or copy colours from a keyboard backup.";
            } else {
                $("draftHelp").textContent = "Set red brightness from 0 to 255. Copying RGB uses the brightest channel. Both names stay in the draft.";
            }
            status("Offline only. Reopen downloaded drafts here. They cannot be saved to a device.");
            return;
        }
        const demo = /^0+$/.test(data.device);
        $("target").textContent = models.get(data.pid) + " · Slot " + data.slot + " · " +
            (demo ? "Sample" : data.device.slice(0, 12));
        status(demo ? "Sample device. These edits are for offline review only." :
            "Loaded " + data.pid + " · Firmware " + data.firmware + " · Choose a brush colour.");
    }

    function open(data) {
        source = data;
        state = initial();
        $("labels").hidden = !source.names;
        mouseEditor(source.mouse);
        const mono = isMono(data);
        $("brush").hidden = $("brushLabel").hidden = mono;
        $("brightness").hidden = $("brightnessLabel").hidden = !mono;
        $("monoHelp").hidden = !mono || isDraft(data);
        if (mono && !$("brightness").value) $("brightness").value = "192";
        $("brush").oninput();
        undo = [];
        buttons = new Map();
        $("board").replaceChildren();
        describeTarget(data);
        for (const row of data.rows) {
            const line = document.createElement("div");
            for (const [name, i] of row) {
                const button = document.createElement("button");
                button.textContent = button.dataset.name = name;
                button.disabled = !editable(data, name);
                button.onclick = event => {
                    if (event.shiftKey) {
                        if (mono) $("brightness").value = String(redLevel(state.colors[i]));
                        else $("brush").value = state.colors[i];
                        $("brush").oninput();
                    } else update(key => name === key && brush());
                };
                line.append(button);
                buttons.set(name, button);
            }
            $("board").append(line);
        }
        $("editor").hidden = false;
        refresh();
    }

    function start(data) {
        if (source && !$("reset").disabled && !confirm("Discard these edits and start again?")) return;
        ++pending; // Discard a pending file read, including a colour or DPI transfer.
        copying = false;
        open(validate(data));
    }

    $("newDraft").onclick = () => start(LegacyLighting.create($("draftModel").value, $("draftLayout").value));

    // Use the same all-zero identity as the Python simulator. An export can
    // be reviewed offline but the save command cannot match it to a device.
    for (const kind of ["keyboard", "mouse"]) {
        $(kind + "Sample").onclick = () => {
            const data = JSON.parse($(kind + "Data").textContent);
            data.device = data.profile = "0".repeat(64);
            data.colors = Array(data.mouse ? mouseZones.get(data.pid) + 6 : 144).fill("#194853");
            start(data);
        };
    }
    $("open").onclick = () => { copying = false; $("file").click(); };
    $("copy").onclick = () => { copying = "colors"; $("file").click(); };
    $("copyDpi").onclick = () => { copying = "dpi"; $("file").click(); };
    $("file").onchange = async () => {
        const file = $("file").files[0], copy = copying, ticket = ++pending;
        $("file").value = "";
        if (!file) return;
        try {
            if (file.size > 32768) throw new Error("Choose a file up to 32 KiB.");
            const data = validate(parseUniqueJson(await file.text()));
            if (ticket !== pending) return;
            if (!copy) {
                if (!source || $("reset").disabled || confirm("Discard these edits and open another file?")) open(data);
                return;
            }
            if (isDraft(data) && !isDraft(source)) throw new Error("Draft colours can only be copied into another offline draft.");
            if (Boolean(source.mouse) !== Boolean(data.mouse)) throw new Error("Choose a backup of the same device type.");
            if (copy === "dpi") {
                const stages = state.stages.map((pair, i) => enabled(data.mouse, i) && enabled(source.mouse, i)
                    ? data.mouse.stages[i] : pair);
                if (stages.some((pair, i) => enabled(source.mouse, i) && !pair.every(n => validDpi(source.pid, n)))) {
                    throw new Error("No stages copied. The target supports up to " + maxDpi(source.pid) + " DPI.");
                }
                change({...state, stages});
                status("Copied X and Y on stages enabled by both mice. Colours and names are unchanged.");
                return;
            }
            const palette = new Map(data.rows.flat().filter(([name]) => editable(data, name) && editable(source, name))
                .map(([name, i]) => [name, visible(data, data.colors[i])]));
            const matched = [...buttons.keys()].filter(name => palette.has(name)).length;
            update(name => palette.get(name));
            status("Matched " + matched + " positions. Other colours are unchanged.");
        } catch (error) {
            if (ticket === pending) status("Could not load the file. " + error.message, true);
        }
    };

    $("export").onclick = () => {
        const draft = isDraft(source);
        const edit = draft ? LegacyLighting.write(source, state) : changes();
        const blob = new Blob([JSON.stringify(edit)], {type: "application/json"});
        const a = document.createElement("a");
        a.href = URL.createObjectURL(blob);
        a.download = draft ? "nocue-" + source.pid + "-draft.json" : "paint.json";
        a.click();
        setTimeout(() => URL.revokeObjectURL(a.href), 60000);
        if (draft) return status("Draft downloaded. Choose Open backup or draft to edit it again. Offline only.");
        status(/^0+$/.test(source.device) ? "Sample exported for offline review. It cannot be saved to a device." :
            "Review the downloaded edit with onboard.py before saving it to the device.");
    };
})();
