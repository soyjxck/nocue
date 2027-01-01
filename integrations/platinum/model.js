// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const Platinum = (() => {
    const limit = 2 * 1024 * 1024;
    const custom = ["Static", "Solid", "Gradient", "Ripple", "Wave"];
    const effects = [...custom, "Shift", "Pulse", "Spiral rainbow", "Rainbow wave", "Colour wave",
        "Visor", "Rain", "Type", "Type ripple"];
    const kinds = ["Remap", "Combination", "Macro", "Media", "Text"];
    const buttons = ["Profile", "Brightness", "Locked", "Unlocked"];

    function check(ok, message) {
        if (!ok) throw new Error(message);
    }
    function fields(value, names, optional = false) {
        check(value && typeof value === "object" && !Array.isArray(value)
            && (optional || Object.keys(value).length === names.length)
            && Object.keys(value).every(k => names.includes(k)), "Unexpected or missing draft fields.");
    }
    function label(value, max = 160, optional = false) {
        check(typeof value === "string" && [...value].length <= max && (optional || value.trim())
            && !/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069\ud800-\udfff]/u.test(value),
        "Check names, keys and mode labels for empty or invalid text.");
    }
    function validate(doc) {
        fields(doc, ["format", "version", "pid", "name", "slot", "source", "winLock", "indicators", "layers", "bindings", "notes"]);
        check(doc.format === "noCUE K95 Platinum draft" && doc.version === 1 && doc.pid === "1B2D"
            && ["Sample", "iCUE cache", "Slot files", "Slot model"].includes(doc.source)
            && [null, 1, 2, 3].includes(doc.slot), "Choose a K95 RGB Platinum 1B2D draft.");
        label(doc.name);
        check(doc.winLock === null || (Number.isInteger(doc.winLock) && doc.winLock >= 0 && doc.winLock <= 31),
            "Unknown Win Lock flags.");
        fields(doc.indicators, buttons, true);
        for (const color of Object.values(doc.indicators)) {
            check(typeof color === "string" && /^#[a-f0-9]{6}$/i.test(color), "Bad indicator colour.");
        }
        check(Array.isArray(doc.notes) && doc.notes.length <= 10, "Too many notes.");
        for (const note of doc.notes) label(note, 512);
        check(Array.isArray(doc.layers) && doc.layers.length <= 5, "Use up to five layers.");
        for (const item of doc.layers) {
            fields(item, ["name", "enabled", "effect", "selection", "colors"]);
            label(item.name, 160, true);
            label(item.selection, 4096);
            check(typeof item.enabled === "boolean" && effects.includes(item.effect)
                && (doc.layers.length === 1 || custom.includes(item.effect)), "Use a single preset or up to five custom layers.");
            check(Array.isArray(item.colors) && item.colors.length <= 256
                && item.colors.every(c => typeof c === "string" && /^#[a-f0-9]{8}$/i.test(c)), "Bad RGBA colour list.");
        }
        check(Array.isArray(doc.bindings) && doc.bindings.length <= 160, "Too many assignments.");
        const used = new Set();
        for (const item of doc.bindings) {
            fields(item, ["key", "kind", "name", "steps", "mode"]);
            label(item.key, 80, true);
            label(item.name, 160, true);
            label(item.mode);
            check(kinds.includes(item.kind), "Unknown assignment type.");
            check(!item.key || !used.has(item.key), "Use each key only once.");
            used.add(item.key);
            check(typeof item.steps === "string" && [...item.steps].length <= 131072
                && item.steps.split("\n").length <= 4096, "Shorten the sequence.");
            for (const line of item.steps.split("\n")) label(line, 1024, true);
        }
        return doc;
    }

    function bounded(raw) {
        check(new TextEncoder().encode(raw).length <= limit, "Choose a draft up to 2 MiB.");
        return raw;
    }
    function read(raw) {
        const doc = JSON.parse(bounded(raw));
        // JSON.parse discards earlier values on repeated fields, including escaped names.
        const stack = [];
        for (const [token] of raw.matchAll(/"(?:\\.|[^"\\])*"\s*:?|[{}]/g)) {
            if (token === "{") {
                check(stack.length < 4, "Unexpected nesting.");
                stack.push(new Set());
            } else if (token === "}") stack.pop();
            else if (token.endsWith(":")) {
                const name = JSON.parse(token.slice(0, -1));
                check(!stack.at(-1).has(name), "Repeated draft field.");
                stack.at(-1).add(name);
            }
        }
        return validate(doc);
    }
    function write(doc) {
        return bounded(JSON.stringify(validate(doc), null, 2) + "\n");
    }

    // Export only an expressly chosen one-pass note, never a keyboard map or a live assignment.
    function note(doc, index) {
        validate(doc);
        const item = doc.bindings[index];
        check(item && ["Macro", "Combination", "Remap"].includes(item.kind) && /^G[1-6]$/.test(item.key),
            "Choose a G1–G6 macro, combination or remap.");
        check(doc.name.trim().length <= 64, "Shorten the profile name to 64 characters first.");
        const held = new Set();
        let delay = 0, hasAction = false;
        function key(value) {
            check(/^(?:[A-Z0-9]|F(?:[1-9]|1\d|2[0-4])|[LR]?(?:Ctrl|Shift)|Tab|Space|Backspace|Esc|Home|PageUp|PageDown|End|Left|Right|Down|Up|Insert|Delete)$/.test(value),
                "The note accepts letters, digits, F1–F24, Ctrl, Shift and common navigation keys.");
            return value.replace(/^L(Ctrl|Shift)$/, "$1");
        }
        const sequence = item.steps.trim().split("\n").map(step => {
            const pause = /^(\d{1,5})ms$/.exec(step);
            if (pause) {
                delay += Number(pause[1]);
                check(+pause[1] <= 60000 && delay <= 300000, "Use up to one minute per pause and five minutes total.");
                return step;
            }
            hasAction = true;
            const edge = /^(Down|Up) (.+)$/.exec(step);
            if (edge) {
                const name = key(edge[2]);
                if (edge[1] === "Down") {
                    check(!held.has(name) && held.size < 8, "Check the order of presses and releases.");
                    held.add(name);
                } else check(held.delete(name), "Release only a held key.");
                return edge[1] + " " + name;
            }
            const chord = step.replace(/^Tap /, "").split("+").map(key);
            check(new Set([...held, ...chord]).size === held.size + chord.length && held.size + chord.length <= 8,
                "Use up to eight distinct keys at once.");
            return chord.join("+");
        });
        const macro = "once: " + sequence.join(", ");
        check(hasAction && !held.size && sequence.length <= 256 && macro.length <= 4096,
            "Use a complete sequence of up to 256 steps and 4096 characters. Release held keys.");
        return {format: "noCUE.keyboard/1", profiles: [{name: doc.name.trim(), model: "Other",
            profile: {keys: [], shortcuts: []}, macros: [{button: item.key, sequence: macro}]}]};
    }

    function sample() {
        return {format: "noCUE K95 Platinum draft", version: 1, pid: "1B2D", source: "Sample",
            slot: 2, name: "Night desk", winLock: 3,
            indicators: {Profile: "#7CE6CC", Brightness: "#FFFFFF", Locked: "#FFC478", Unlocked: "#EC6977"},
            layers: [
                {name: "Navigation", effect: "Static", enabled: true, selection: "W A S D", colors: ["#FFA967FF"]},
                {name: "Light bar", effect: "Wave", enabled: true, selection: "Bar1 Bar2 Bar3 Bar4 Bar5",
                    colors: ["#64E8CCFF", "#58B4FFFF", "#B49AFFFF"]},
                {name: "Background", effect: "Static", enabled: true, selection: "All LEDs", colors: ["#283B67EE"]}
            ],
            bindings: [
                {key: "G1", kind: "Macro", name: "Two taps", mode: "OnPress", steps: "Down A\n90ms\nUp A\n250ms\nTap B"},
                {key: "G2", kind: "Remap", name: "Next page", mode: "Direct", steps: "PageDown"}
            ],
            notes: ["This sample uses invented settings. No keyboard is connected by this page."]};
    }
    return {limit, read, write, sample, note, custom};
})();
if (typeof module === "object") module.exports = Platinum;
