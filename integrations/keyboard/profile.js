// SPDX-License-Identifier: GPL-3.0-or-later
// PowerToys KeyboardManagerProfile schema and key names (Microsoft, MIT)
// https://github.com/microsoft/PowerToys/blob/main/doc/dsc/profile-resource.md
// Classic scripts allow opening the editor directly from disk.
"use strict";

const KeyboardProfiles = (() => {
    const maxBytes = 1024 * 1024;
    const format = "noCUE.keyboard/1";
    const models = ["Other", "K100 RGB", "K70 MAX", "K70 CORE", "K70 PRO TKL", "VANGUARD 96", "VANGUARD PRO 96"];
    const letters = [..."ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"];
    const functions = Array.from({length: 24}, (_, i) => "F" + (i + 1));
    const modifiers = ["Ctrl", "Alt", "Shift", "Win"];
    const names = [
        ...letters, ...functions, ...modifiers.flatMap(k => [k, "L" + k, "R" + k]),
        ..."Esc Tab CapsLock Space Enter Backspace Insert Delete Home End PgUp PgDn Up Down Left Right".split(" "),
        ..."PrintScreen ScrollLock Pause NumLock Apps Break Clear Sleep".split(" "),
        ...[..."0123456789"].map(d => "NumPad" + d),
        ..."Multiply Add Separator Subtract Decimal Divide Enter Home End PgUp PgDn Insert Delete Up Down Left Right Slash"
            .split(" ").map(k => "NumPad" + k),
        ..."Semicolon Equals Comma Minus Period Slash Backquote LBracket Backslash RBracket Quote OEM102".split(" "),
        ..."VolumeMute VolumeDown VolumeUp MediaNext MediaPrev MediaStop MediaPlayPause".split(" "),
        ..."BrowserBack BrowserForward BrowserRefresh BrowserStop BrowserSearch BrowserFavorites BrowserHome".split(" "),
        ..."LaunchMail LaunchMediaSelect LaunchApp1 LaunchApp2".split(" "),
    ];
    const lookup = keys => new Map(keys.map(k => [k.toLowerCase(), k]));
    const powerKeys = lookup(names);
    // Match the desktop editor in crates/app/src/keys.rs, including its different page key names.
    const macroKeys = lookup([...letters, ...functions, ...modifiers,
        ..."Enter Esc Backspace Tab Space Insert Home PageUp Delete End PageDown Right Left Down Up".split(" ")]);

    function check(ok, message) {
        if (!ok) throw new Error(message);
    }

    function fields(value, allowed) {
        check(value && typeof value === "object" && !Array.isArray(value), "Expected a JSON object.");
        check(Object.keys(value).every(k => allowed.includes(k)),
            "Unsupported fields. Use a noCUE keyboard library or a PowerToys DSC profile without program or URL actions.");
    }

    function label(value) {
        check(typeof value === "string" && value.trim() && value.length <= 64 && !/[\x00-\x1f\x7f]/.test(value),
            "Use a name of 1 to 64 characters.");
        return value.trim();
    }

    function key(value, table) {
        const result = table.get(value.trim().toLowerCase());
        check(result, table === powerKeys
            ? "Choose a key from the list. Use + for shortcuts and a comma before a second trigger key."
            : "Unknown macro key. Use letters, digits, F1–F24, navigation keys or Ctrl, Shift, Alt and Win.");
        return result;
    }

    function family(k) {
        return modifiers.find(m => k === m || k === "L" + m || k === "R" + m);
    }

    function shortcut(value, trigger) {
        check(typeof value === "string" && value.length <= 128, "Enter a key or a short combination.");
        if (!trigger && value.trim().toLowerCase() === "disable") return "Disable";
        const [first, second, extra] = value.split(",");
        const parts = first.split("+").map(k => key(k, powerKeys));
        const action = parts.pop();
        if (!parts.length && second === undefined) return action;
        const mods = parts.map(family);
        check(mods.length && mods.every(Boolean) && !family(action) && new Set(mods).size === mods.length,
            "Start with distinct modifiers and end with one action key. Try Ctrl+Shift+S.");
        const reserved = (mods.length === 1 && mods.includes("Win") && action === "L") ||
            (mods.length === 2 && mods.includes("Ctrl") && mods.includes("Alt") && action === "Delete");
        check(!reserved, "Windows reserves Win+L and Ctrl+Alt+Delete.");
        parts.sort((a, b) => modifiers.indexOf(family(a)) - modifiers.indexOf(family(b)));
        const result = [...parts, action].join("+");
        if (second === undefined) return result;
        check(trigger && extra === undefined, "Only a trigger can have a second key after a comma.");
        const chord = key(second, powerKeys);
        check(!family(chord), "End a chord with a non-modifier key.");
        return result + ", " + chord;
    }

    function rule(input) {
        fields(input, ["from", "to", "toText", "targetApp", "exactMatch"]);
        const from = shortcut(input.from, true);
        const output = {from};
        check(Object.hasOwn(input, "to") !== Object.hasOwn(input, "toText"), "Choose just one output per mapping.");
        if (Object.hasOwn(input, "to")) {
            output.to = shortcut(input.to, false);
            check(output.to !== from, "Pick a different output key.");
        } else {
            const text = input.toText;
            check(typeof text === "string" && text.length && text.length <= 4096 && !text.includes("\0"),
                "Enter 1 to 4096 characters of plain text without nulls.");
            output.toText = text;
        }
        if (Object.hasOwn(input, "targetApp")) {
            const app = input.targetApp;
            check(from.includes("+") && typeof app === "string" && app.length <= 255 &&
                /^[^<>:"/\\|?*\x00-\x1f]+$/.test(app) && app.trim() === app && !app.endsWith("."),
                "Use a process name such as notepad.exe on a shortcut. Leave it blank for all apps.");
            output.targetApp = app;
        }
        if (Object.hasOwn(input, "exactMatch")) {
            check(from.includes("+") && typeof input.exactMatch === "boolean", "Exact match applies only to shortcuts.");
            output.exactMatch = input.exactMatch;
        }
        return output;
    }

    // A generic modifier covers both sides. Reject ambiguous triggers in the same app.
    function variants(from) {
        let results = [""];
        for (const key of from.split("+")) {
            const keys = modifiers.includes(key) ? ["L" + key, "R" + key] : [key];
            results = results.flatMap(prefix => keys.map(k => prefix + "+" + k));
        }
        return results;
    }

    function mapping(rows) {
        check(rows.length <= 512, "Use up to 512 remaps per profile.");
        const result = {keys: [], shortcuts: []};
        const seen = new Set();
        for (const input of rows) {
            const item = rule(input);
            const app = (item.targetApp || "").toLowerCase().replace(/\.exe$/, "");
            for (const variant of variants(item.from)) {
                const id = app + "\0" + variant;
                check(!seen.has(id), item.from + " is already mapped in this scope. Edit or remove the existing rule.");
                seen.add(id);
            }
            (item.from.includes("+") ? result.shortcuts : result.keys).push(item);
        }
        return result;
    }

    function readMap(input) {
        fields(input, ["keys", "shortcuts"]);
        const {keys = [], shortcuts = []} = input;
        check(Array.isArray(keys) && Array.isArray(shortcuts), "Expected lists of keys and shortcuts.");
        const map = mapping([...keys, ...shortcuts]);
        check(keys.every(row => !row.from.includes("+")) && shortcuts.every(row => row.from.includes("+")),
            "Keep single keys in keys and combinations in shortcuts.");
        return map;
    }

    function sequence(value) {
        check(typeof value === "string" && new TextEncoder().encode(value).length <= 4096, "Use up to 4096 bytes per macro.");
        const steps = value.split(",");
        check(steps.length <= 256, "Use up to 256 steps.");
        let presses = 0, delay = 0;
        const normalized = steps.map(part => {
            const pause = /^(\d+)\s*ms$/i.exec(part.trim());
            if (pause) {
                const ms = Number(pause[1]);
                delay += ms;
                check(ms <= 60000 && delay <= 300000, "Use at most a minute per pause and five minutes in all.");
                return ms + "ms";
            }
            const keys = part.split("+").map(k => key(k, macroKeys));
            check(keys.length <= 8 && keys.length === new Set(keys).size, "Use up to eight distinct keys at once.");
            presses++;
            return keys.join("+");
        }).join(", ");
        check(presses, "Add at least one key to the macro.");
        check(normalized.length <= 4096, "Shorten the formatted macro to 4096 characters.");
        return normalized;
    }

    function validate(input) {
        fields(input, ["name", "model", "profile", "macros"]);
        const name = label(input.name);
        const {model, macros} = input;
        check(models.includes(model), "Choose a listed keyboard model or Other.");
        check(Array.isArray(macros) && macros.length <= 128, "Use up to 128 macros per profile.");
        const buttons = new Set();
        const checked = macros.map(item => {
            fields(item, ["button", "sequence"]);
            const button = label(item.button);
            const id = button.toLowerCase();
            check(!buttons.has(id), "This button already has a macro. Edit it instead.");
            buttons.add(id);
            return {button, sequence: sequence(item.sequence)};
        });
        return {name, model, profile: readMap(input.profile), macros: checked};
    }

    function blank(name) {
        return validate({name, model: "Other", profile: {}, macros: []});
    }

    function library(profiles) {
        check(Array.isArray(profiles) && profiles.length && profiles.length <= 32, "Use 1 to 32 profiles in a library.");
        const checked = profiles.map(validate);
        check(new Set(checked.map(p => p.name.toLowerCase())).size === checked.length, "Choose a unique profile name.");
        const result = {format, profiles: checked};
        check(new TextEncoder().encode(JSON.stringify(result, null, 2)).length <= maxBytes, "Keep the library under 1 MiB.");
        return result;
    }

    // JSON.parse keeps only the last occurrence of a field. A repeated "keys"
    // could silently drop an entire part of a map on the next DSC replacement.
    function uniqueFields(text) {
        const stack = [];
        for (const [token] of text.matchAll(/"(?:\\.|[^"\\])*"\s*:?|[{}]/g)) {
            if (token === "{") {
                check(stack.length < 8, "The profile contains too many nested objects.");
                stack.push(new Set());
            } else if (token === "}") {
                stack.pop();
            } else if (token.endsWith(":")) {
                const name = JSON.parse(token.slice(0, -1));
                const seen = stack.at(-1);
                check(!seen.has(name), "Repeated JSON field. Check the file before importing.");
                seen.add(name);
            }
        }
    }

    function read(text) {
        check(new TextEncoder().encode(text).length <= maxBytes, "Choose a JSON file up to 1 MiB.");
        let doc;
        try {
            doc = JSON.parse(text.replace(/^\uFEFF/, ""));
        } catch {
            throw new Error("Could not read the file. Choose UTF-8 JSON.");
        }
        uniqueFields(text);
        if (doc?.format === format) {
            fields(doc, ["format", "profiles"]);
            return library(doc.profiles).profiles;
        }
        fields(doc, ["profile"]);
        return [validate({...blank("PowerToys"), profile: doc.profile})];
    }

    function exportDSC(item) {
        const profile = readMap(item.profile);
        check(profile.keys.length || profile.shortcuts.length, "Add a remap first. An empty DSC profile clears all remaps.");
        return {profile};
    }

    return {names, models, maxBytes, rule, mapping, sequence, blank, library, read, exportDSC};
})();

if (typeof module !== "undefined") module.exports = KeyboardProfiles;
