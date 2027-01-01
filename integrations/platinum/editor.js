// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

(() => {
    const $ = id => document.getElementById(id);
    const make = tag => document.createElement(tag);
    let doc, initial, layer, binding, color, request = 0;
    let dirty = false;

    function status(message, error = false) {
        $("status").textContent = message;
        $("status").classList.toggle("warning", error);
    }
    function edited() {
        dirty = true;
        $("reset").disabled = false;
        status("Draft changed. Download a copy to keep your edits.");
    }
    function choose(rows, current, list, click) {
        const lights = list === "layers";
        $(list).replaceChildren();
        if (!rows.length) {
            const hint = make("small");
            hint.textContent = lights ? "No layers in this draft." : "No assignments in this draft.";
            $(list).append(hint);
        }
        rows.forEach((row, index) => {
            const button = make("button");
            button.setAttribute("aria-pressed", String(index === current));
            const lead = make(lights ? "i" : "b");
            if (lights) lead.style.backgroundColor = row.colors[0] || "transparent";
            else lead.textContent = row.key || "Unassigned";
            const name = make("span");
            name.textContent = row.name || "Untitled";
            const type = make("small");
            type.textContent = lights ? (row.enabled ? "" : "Off · ") + row.effect : row.kind;
            button.append(lead, name, type);
            button.onclick = () => {
                click(index);
                $(list).children[index].focus();
            };
            $(list).append(button);
        });
    }
    function layerList() {
        choose(doc.layers, layer, "layers", index => {
            layer = index;
            showLayer();
        });
    }
    function bindingList() {
        choose(doc.bindings, binding, "bindings", index => {
            binding = index;
            showBinding();
        });
    }

    function showColors() {
        const colors = doc.layers[layer].colors;
        $("palette").replaceChildren();
        $("paint").hidden = colors.length === 0;
        if (!colors.length) {
            const hint = make("small");
            hint.textContent = "No fixed palette in this layer.";
            $("palette").append(hint);
            return;
        }
        colors.forEach((value, index) => {
            const button = make("button");
            button.style.backgroundColor = value;
            button.title = "Colour " + (index + 1) + " · " + value;
            button.setAttribute("aria-label", button.title);
            button.setAttribute("aria-pressed", String(index === color));
            button.onclick = () => {
                color = index;
                showColors();
                $("palette").children[index].focus();
            };
            $("palette").append(button);
        });
        const value = colors[color];
        $("color").value = value.slice(0, 7);
        $("opacity").value = String(parseInt(value.slice(7), 16));
        $("hex").textContent = value;
    }
    function showLayer() {
        layerList();
        $("newLayer").disabled = doc.layers.length >= 5 || doc.layers.some(l => !Platinum.custom.includes(l.effect));
        const row = doc.layers[layer];
        $("lightEdit").hidden = !row;
        if (!row) return;
        $("layerName").value = row.name;
        $("enabled").checked = row.enabled;
        $("selection").value = row.selection;
        $("up").disabled = layer === 0;
        $("down").disabled = layer === doc.layers.length - 1;
        color = 0;
        showColors();
    }
    function showBinding() {
        bindingList();
        const row = doc.bindings[binding];
        $("newMacro").disabled = doc.bindings.length >= 160;
        $("keyEdit").hidden = !row;
        if (!row) return;
        $("key").value = row.key;
        $("bindingName").value = row.name;
        $("mode").value = row.mode;
        $("steps").value = row.steps;
    }
    function showSettings() {
        $("indicators").replaceChildren();
        for (const [title, value] of Object.entries(doc.indicators)) {
            const label = make("label");
            label.textContent = title;
            const picker = make("input");
            picker.type = "color";
            picker.value = value;
            picker.oninput = () => {
                doc.indicators[title] = picker.value.toUpperCase();
                edited();
            };
            label.append(picker);
            $("indicators").append(label);
        }
        $("flags").replaceChildren();
        if (doc.winLock === null) {
            $("flags").textContent = "No Win Lock settings supplied.";
            return;
        }
        ["Win", "Alt+Tab", "Alt+F4", "Shift+Tab"].forEach((name, i) => {
            const label = make("label");
            label.className = "check";
            const box = make("input");
            box.type = "checkbox";
            box.checked = Boolean(doc.winLock & (1 << i));
            box.onchange = () => {
                doc.winLock = box.checked ? doc.winLock | (1 << i) : doc.winLock & ~(1 << i);
                edited();
            };
            label.append(box, "Block " + name);
            $("flags").append(label);
        });
    }
    function load(next) {
        if (dirty && !confirm("Discard changes in this tab?")) return;
        request++;
        initial = Platinum.write(next);
        doc = next;
        dirty = false;
        layer = binding = 0;
        $("name").value = doc.name;
        $("slot").value = doc.slot === null ? "" : String(doc.slot);
        $("source").textContent = doc.source;
        $("notes").replaceChildren();
        for (const note of doc.notes) {
            const p = make("p");
            p.textContent = note;
            $("notes").append(p);
        }
        $("reset").disabled = true;
        showSettings();
        showLayer();
        showBinding();
        status("Draft loaded. Review the lighting and assignments below.");
    }

    $("name").oninput = () => { doc.name = $("name").value; edited(); };
    $("slot").onchange = () => { doc.slot = Number($("slot").value) || null; edited(); };
    $("layerName").oninput = () => { doc.layers[layer].name = $("layerName").value; edited(); layerList(); };
    $("selection").oninput = () => { doc.layers[layer].selection = $("selection").value; edited(); };
    $("enabled").onchange = () => { doc.layers[layer].enabled = $("enabled").checked; edited(); layerList(); };
    $("color").oninput = $("opacity").oninput = () => {
        const alpha = Number($("opacity").value).toString(16).padStart(2, "0");
        doc.layers[layer].colors[color] = ($("color").value + alpha).toUpperCase();
        edited();
        showColors();
        layerList();
    };
    for (const [id, delta] of [["up", -1], ["down", 1]]) {
        $(id).onclick = () => {
            const rows = doc.layers;
            [rows[layer], rows[layer + delta]] = [rows[layer + delta], rows[layer]];
            layer += delta;
            edited();
            showLayer();
        };
    }
    $("newLayer").onclick = () => {
        doc.layers.unshift({name: "New layer", effect: "Static", enabled: true, selection: "All LEDs", colors: ["#7CE6CCFF"]});
        layer = 0;
        edited();
        showLayer();
        $("layerName").select();
    };
    $("removeLight").onclick = () => {
        doc.layers.splice(layer, 1);
        layer = Math.max(layer - 1, 0);
        edited();
        showLayer();
    };
    for (const [id, field] of [["bindingName", "name"], ["key", "key"], ["steps", "steps"], ["mode", "mode"]]) {
        $(id).oninput = () => {
            doc.bindings[binding][field] = $(id).value;
            if (field === "key" || field === "name") bindingList();
            edited();
        };
    }
    $("newMacro").onclick = () => {
        const key = ["G1", "G2", "G3", "G4", "G5", "G6"].find(k => !doc.bindings.some(row => row.key === k));
        doc.bindings.unshift({key: key || "", name: "New macro", kind: "Macro", mode: "OnPress", steps: ""});
        binding = 0;
        edited();
        showBinding();
        $("steps").focus();
    };
    $("removeBinding").onclick = () => {
        doc.bindings.splice(binding, 1);
        binding = Math.max(binding - 1, 0);
        edited();
        showBinding();
    };

    function download(name, contents) {
        const link = make("a");
        link.download = name;
        link.href = URL.createObjectURL(new Blob([contents], {type: "application/json"}));
        link.click();
        setTimeout(() => URL.revokeObjectURL(link.href), 30000);
    }
    $("open").onclick = () => $("file").click();
    $("file").onchange = async () => {
        const file = $("file").files[0];
        $("file").value = "";
        if (!file) return;
        const id = ++request;
        try {
            if (file.size > Platinum.limit) throw new Error("Choose a JSON draft up to 2 MiB.");
            const raw = new TextDecoder("utf-8", {fatal: true}).decode(await file.arrayBuffer());
            if (id === request) load(Platinum.read(raw));
        } catch (error) {
            if (id === request) status(error instanceof SyntaxError ? "Invalid JSON. Use inspect_slot.py to make a draft." : error.message, true);
        }
    };
    $("reset").onclick = () => load(Platinum.read(initial));
    $("sample").onclick = () => load(Platinum.sample());
    $("save").onclick = () => {
        try {
            download("platinum-draft.json", Platinum.write(doc));
            status("Draft download requested. Keep the original slot files for recovery.");
        } catch (error) { status(error.message, true); }
    };
    $("note").onclick = () => {
        try {
            const library = Platinum.note(doc, binding);
            download("platinum-note.json", JSON.stringify(library, null, 2) + "\n");
            status("Import the one-pass note in Keyboard profiles. No key has been assigned.");
        } catch (error) { status(error.message, true); }
    };
    load(Platinum.sample());
})();
