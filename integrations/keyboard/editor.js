// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

(() => {
    const api = KeyboardProfiles;
    const $ = id => document.getElementById(id);
    const node = (tag, text) => {
        const element = document.createElement(tag);
        element.textContent = text;
        return element;
    };
    const button = (text, click) => {
        const element = node("button", text);
        element.type = "button";
        element.onclick = click;
        return element;
    };
    const report = (message, error = false) => {
        $("status").textContent = message;
        $("status").classList.toggle("warning", error);
    };
    const attempt = fn => {
        try {
            fn();
        } catch (error) {
            report(error.message, true);
        }
    };

    let profiles = [api.blank("My keyboard")];
    let active = 0;
    let editing = -1, editingMacro = -1;
    const current = () => profiles[active];
    const rules = () => [...current().profile.keys, ...current().profile.shortcuts];
    const hasDraft = () => ["from", "to", "text", "app", "button", "sequence"].some(id => $(id).value);
    const discard = () => !hasDraft() || confirm("Discard the unfinished entries in the forms?");
    const requireSavedForms = () => {
        if (hasDraft()) throw new Error("Add or clear the unfinished entries before downloading.");
    };

    function render() {
        $("profile").replaceChildren(...profiles.map((p, i) => new Option(p.name, i)));
        $("profile").value = active;
        $("delete").disabled = profiles.length === 1;
        $("model").value = current().model;
        showGuide();
        const rows = rules();
        $("count").textContent = rows.length;
        $("export").disabled = !rows.length;
        $("review").hidden = !rows.length;
        $("json").textContent = rows.length ? JSON.stringify(api.exportDSC(current()), null, 2) : "";
        $("rules").replaceChildren();
        if (!rows.length) $("rules").append(node("li", "No remaps yet. Try swapping CapsLock and Esc."));
        rows.forEach((row, i) => {
            const li = node("li", "");
            const summary = node("div", "");
            summary.append(node("strong", row.from), " → ", node("span", row.to ?? JSON.stringify(row.toText)));
            if (row.targetApp || row.exactMatch) {
                summary.append(node("small", [row.targetApp, row.exactMatch && "Exact match"].filter(Boolean).join(" · ")));
            }
            li.append(summary, button("Edit", () => editRule(i)), button("Remove", () => {
                if (editing >= 0 && !confirm("Discard the remap being edited?")) return;
                if (editing >= 0) clearRule();
                update({profile: api.mapping(rows.filter((_, index) => index !== i))}, "Remap removed.");
            }));
            $("rules").append(li);
        });
        const mapped = new Set(current().profile.keys.map(r => r.from));
        for (const key of $("keys").querySelectorAll("button")) {
            const marked = mapped.has(key.title) ||
                (/^[LR](Ctrl|Alt|Shift|Win)$/.test(key.title) && mapped.has(key.title.slice(1)));
            key.classList.toggle("mapped", marked);
            key.setAttribute("aria-label", key.title + (marked ? ", remapped" : ""));
        }
        $("sequences").replaceChildren();
        current().macros.forEach((macro, i) => {
            const li = node("li", "");
            const summary = node("div", "");
            const code = node("code", macro.sequence);
            summary.append(node("strong", macro.button), code);
            li.append(summary, button("Copy", async event => {
                try {
                    await navigator.clipboard.writeText(macro.sequence);
                    event.target.textContent = "Copied";
                } catch {
                    const range = document.createRange();
                    range.selectNodeContents(code);
                    const selection = window.getSelection();
                    selection.removeAllRanges();
                    selection.addRange(range);
                    report("Sequence selected. Use Copy to put it on the clipboard.");
                }
            }), button("Edit", () => {
                if (($("button").value || $("sequence").value) && !confirm("Replace the unfinished macro?")) return;
                editingMacro = i;
                $("button").value = macro.button;
                $("sequence").value = macro.sequence;
                showMode();
                $("commitMacro").textContent = "Save macro";
                $("macroError").textContent = "";
                $("button").focus();
            }), button("Remove", () => {
                if (editingMacro >= 0 && !confirm("Discard the macro being edited?")) return;
                if (editingMacro >= 0) clearMacro();
                update({macros: current().macros.filter((_, index) => index !== i)}, "Macro removed.");
            }));
            $("sequences").append(li);
        });
    }

    // Validate the whole proposed library before replacing any of the user's work.
    function replace(next, index, message) {
        profiles = api.library(next).profiles;
        active = index;
        render();
        report(message);
    }

    function update(changes, message) {
        const next = profiles.slice();
        next[active] = {...current(), ...changes};
        replace(next, active, message);
    }

    function select(next, index) {
        replace(next, index, "Editing " + next[index].name + ". Save all profiles before closing this tab.");
        clearRule();
        clearMacro();
    }

    $("profile").onchange = () => {
        if (discard()) select(profiles, Number($("profile").value));
        else $("profile").value = active;
    };
    for (const action of ["new", "duplicate", "rename"]) {
        $(action).onclick = () => attempt(() => {
            if (action !== "rename" && !discard()) return;
            const name = prompt("Profile name", action === "new" ? "" : current().name + (action === "duplicate" ? " copy" : ""));
            if (name === null) return;
            if (action === "rename") return update({name}, "Profile renamed.");
            const item = action === "duplicate" ? {...current(), name} : api.blank(name);
            select([...profiles, item], profiles.length);
        });
    }
    $("delete").onclick = () => {
        if (profiles.length > 1 && confirm("Delete “" + current().name + "” and its drafts from this tab?")) {
            select(profiles.filter((_, i) => i !== active), 0);
        }
    };
    $("import").onclick = () => $("file").click();
    $("file").onchange = async () => {
        const file = $("file").files[0];
        if (!file) return;
        $("file").value = "";
        try {
            if (file.size > api.maxBytes) throw new Error("Choose a JSON file up to 1 MiB.");
            const text = new TextDecoder("utf-8", {fatal: true}).decode(await file.arrayBuffer());
            const incoming = api.read(text);
            if (!discard()) return;
            const isBlank = profiles.length === 1 && JSON.stringify(current()) === JSON.stringify(api.blank("My keyboard"));
            const next = isBlank ? [] : profiles.slice();
            const first = next.length;
            for (const item of incoming) {
                let name = item.name;
                for (let n = 2; next.some(p => p.name.toLowerCase() === name.toLowerCase()); n++) {
                    name = item.name.slice(0, 58) + " (" + n + ")";
                }
                next.push({...item, name});
            }
            select(next, first);
            const amount = incoming.length === 1 ? "one profile" : incoming.length + " profiles";
            report("Imported " + amount + ". Review the rules and macros before use.");
        } catch (error) {
            report("Import failed. " + error.message, true);
        }
    };

    function download(filename, data) {
        requireSavedForms();
        const blob = new Blob([JSON.stringify(data, null, 2)], {type: "application/json"});
        const link = document.createElement("a");
        link.download = filename;
        link.href = URL.createObjectURL(blob);
        link.click();
        setTimeout(() => URL.revokeObjectURL(link.href), 30000);
        report("Requested " + filename + ". Check your downloads before closing the tab.");
    }
    $("save").onclick = () => attempt(() => download("nocue-keyboards.json", api.library(profiles)));
    $("export").onclick = () => attempt(() => download("keyboard-profile.json", api.exportDSC(current())));

    function showFields() {
        const kind = $("action").value;
        $("keyField").hidden = $("to").disabled = kind === "text" || kind === "disable";
        $("textField").hidden = $("text").disabled = kind !== "text";
        $("scope").hidden = !$("from").value.includes("+");
        $("pickTo").disabled = $("to").disabled;
        if ($("to").disabled) $("pickFrom").checked = true;
    }

    function clearRule() {
        editing = -1;
        $("remap").reset();
        $("pickFrom").checked = true;
        $("ruleTitle").textContent = "Add a remap";
        $("commit").textContent = "Add remap";
        $("cancel").textContent = "Clear";
        $("ruleError").textContent = "";
        showFields();
    }

    function editRule(index) {
        if (($("from").value || $("to").value || $("text").value) && !confirm("Replace the unfinished remap?")) return;
        clearRule();
        editing = index;
        const item = rules()[index];
        $("from").value = item.from;
        $("action").value = item.toText ? "text" : item.to === "Disable" ? "disable" : "key";
        $("to").value = item.to === "Disable" ? "" : item.to || "";
        $("text").value = item.toText || "";
        $("app").value = item.targetApp || "";
        $("exact").checked = item.exactMatch || false;
        $("ruleTitle").textContent = "Edit remap";
        $("commit").textContent = "Save remap";
        $("cancel").textContent = "Cancel";
        showFields();
        $("from").focus();
    }

    $("cancel").onclick = clearRule;
    $("from").oninput = $("action").onchange = showFields;
    $("from").onfocus = () => { $("pickFrom").checked = true; };
    $("to").onfocus = () => { $("pickTo").checked = true; };
    $("remap").onsubmit = event => {
        event.preventDefault();
        try {
            const rows = rules();
            const kind = $("action").value;
            const item = {from: $("from").value};
            if (kind === "text") item.toText = $("text").value;
            else item.to = kind === "disable" ? "Disable" : $("to").value;
            if (!$("scope").hidden) {
                if ($("app").value.trim()) item.targetApp = $("app").value.trim();
                if ($("exact").checked) item.exactMatch = true;
            }
            if (editing < 0) rows.push(item);
            else rows[editing] = item;
            if (kind === "swap") {
                const checked = api.rule(item);
                if (checked.from.includes("+") || checked.to.includes("+") || checked.to === "Disable") {
                    throw new Error("Choose two single keys to swap.");
                }
                rows.push({from: checked.to, to: checked.from});
            }
            update({profile: api.mapping(rows)}, "Map updated. Review both directions of any swap.");
            clearRule();
        } catch (error) {
            $("ruleError").textContent = error.message;
        }
    };

    const modePrefix = /^\s*(once|hold|toggle|(\d+)x)\s*:\s*/i;
    function showMode() {
        const mode = modePrefix.exec($("sequence").value);
        $("play").value = mode?.[2] ? "count" : mode?.[1].toLowerCase() || "";
        if (mode?.[2]) $("passes").value = mode[2];
        $("countField").hidden = $("passes").disabled = $("play").value !== "count";
    }
    $("sequence").oninput = showMode;
    $("play").onchange = $("passes").oninput = () => {
        const mode = $("play").value;
        $("countField").hidden = $("passes").disabled = mode !== "count";
        if (mode === "count" && !/^\d+$/.test($("passes").value)) return;
        const prefix = mode === "count" ? $("passes").value + "x" : mode;
        const field = $("sequence");
        field.value = (prefix ? prefix + ": " : "") + field.value.replace(modePrefix, "");
    };

    // Use physical positions only. Never read event.key, text or the clipboard.
    const recordKeys = new Map([
        ...[..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].map(k => ["Key" + k, k]),
        ...[..."0123456789"].map(k => ["Digit" + k, k]),
        ...["Left", "Right", "Down", "Up"].map(k => ["Arrow" + k, k]),
        ...["Space", "Enter", "Backspace", "Insert", "Delete", "Home", "End", "PageUp", "PageDown",
            "Minus", "Backslash", "Semicolon", "Quote", "Comma", "Period", "Slash", "Backquote"].map(k => [k, k]),
        ["Equal", "Equals"], ["BracketLeft", "LBracket"], ["BracketRight", "RBracket"],
        ["ControlLeft", "Ctrl"], ["ControlRight", "RCtrl"], ["ShiftLeft", "Shift"], ["ShiftRight", "RShift"],
    ]);

    const pad = $("pad");
    let take = null;
    function endTake(message) {
        if (!take) return;
        clearInterval(take.timer);
        take.listeners.abort();
        take = null;
        pad.onkeydown = pad.onkeyup = pad.onmousemove = pad.onmouseleave = pad.onblur = null;
        pad.classList.toggle("live", false);
        $("stop").disabled = $("discard").disabled = true;
        $("start").disabled = $("motion").disabled = false;
        $("signal").textContent = "Recording off";
        $("elapsed").textContent = "";
        $("prompt").textContent = message;
    }

    function ready() {
        if (!take) return false;
        const rect = $("signal").getBoundingClientRect();
        if (document.visibilityState !== "visible" || !document.hasFocus() || document.activeElement !== pad ||
            $("macros").hidden || !rect.width || rect.top < 0 || rect.bottom > window.innerHeight ||
            rect.left < 0 || rect.right > window.innerWidth) {
            endTake("The recording pad lost focus or visibility. Take discarded.");
            return false;
        }
        const seconds = Math.floor((performance.now() - take.start) / 1000);
        if (seconds >= 30) {
            endTake("Time limit reached. Take discarded.");
            return false;
        }
        $("elapsed").textContent = (30 - seconds) + " s left · " + take.steps.length + " steps";
        return true;
    }

    function addStep(step, at) {
        if (!take) return;
        const pause = at - (take.last ?? at);
        if (pause > 0) take.steps.push(pause + "ms");
        take.steps.push(step);
        take.last = at;
        if (take.steps.length > 256 || take.steps.join(", ").length > 4096) {
            endTake("Take too long. Try fewer keys or less movement.");
        }
    }

    // Coalesce motion over 50 ms. Each visit to the pad has a fresh origin.
    function flushMove() {
        const point = take?.point;
        if (!point) return;
        const dx = point.x - point.startX, dy = point.y - point.startY;
        if (dx || dy) addStep("Move " + dx + " " + dy, point.at);
        point.startX = point.x;
        point.startY = point.y;
        point.since = point.at;
    }

    function move(event) {
        if (!event.isTrusted || !ready()) return;
        const x = Math.round(event.clientX), y = Math.round(event.clientY), at = Math.round(performance.now());
        const rect = pad.getBoundingClientRect();
        if (x < rect.left || x >= rect.right || y < rect.top || y >= rect.bottom) {
            flushMove();
            if (take) take.point = null;
            return;
        }
        take.point ??= {startX: x, startY: y, since: at};
        Object.assign(take.point, {x, y, at});
        if (at - take.point.since >= 50) flushMove();
    }

    function review() {
        if (!ready()) return;
        flushMove();
        if (!take) return;
        const at = Math.round(performance.now());
        for (const name of [...take.held].reverse()) addStep("Up " + name, at);
        if (!take) return;
        const steps = take.steps;
        endTake(steps.length ? "Review the draft before adding it to the library." : "No supported input. Your draft is unchanged.");
        if (!steps.length) return;
        try {
            $("sequence").value = api.sequence(steps.join(", "));
            showMode();
            $("macroError").textContent = "";
            $("sequence").focus();
        } catch (error) {
            $("macroError").textContent = error.message;
        }
    }

    function edge(event) {
        if (!event.isTrusted || !ready() || event.isComposing) return;
        if (event.code === "Escape") {
            event.preventDefault();
            review();
            return;
        }
        if (event.code === "Tab" || event.altKey || event.metaKey || /^(Alt|Meta)/.test(event.code)) {
            endTake("Left the pad or used a system shortcut. Take discarded.");
            return;
        }
        const name = recordKeys.get(event.code);
        if (!name) return;
        event.preventDefault();
        const down = event.type === "keydown";
        if (event.repeat || take.held.has(name) === down) return;
        flushMove();
        if (!take) return;
        if (down) take.held.add(name);
        else take.held.delete(name);
        addStep((down ? "Down " : "Up ") + name, Math.round(performance.now()));
    }

    $("start").onclick = event => {
        if (!event.isTrusted || take || $("macros").hidden || document.visibilityState !== "visible" || !document.hasFocus()) return;
        if ($("sequence").value && !confirm("Stopping this recording will replace the unfinished sequence. Continue?")) return;
        pad.focus();
        pad.scrollIntoView({block: "center"});
        const listeners = new AbortController();
        take = {listeners, start: performance.now(), held: new Set(), steps: [], timer: setInterval(ready, 200)};
        pad.classList.toggle("live", true);
        $("signal").textContent = "● Recording";
        $("prompt").textContent = "Esc to stop and review · Tab to discard";
        $("start").disabled = $("motion").disabled = true;
        $("stop").disabled = $("discard").disabled = false;
        if (!ready()) return;
        const cancel = () => endTake("Recording interrupted. Take discarded.");
        pad.onblur = cancel;
        window.addEventListener("blur", cancel, {signal: listeners.signal});
        window.addEventListener("pagehide", cancel, {signal: listeners.signal});
        document.addEventListener("visibilitychange", cancel, {signal: listeners.signal});
        pad.onkeydown = pad.onkeyup = edge;
        if ($("motion").checked) {
            pad.onmousemove = move;
            pad.onmouseleave = () => {
                if (!ready()) return;
                flushMove();
                if (take) take.point = null;
            };
        }
    };
    // Keep focus on the pad until the user has chosen how to finish.
    $("stop").onpointerdown = $("discard").onpointerdown = event => event.preventDefault();
    $("stop").onclick = review;
    $("discard").onclick = () => endTake("Take discarded.");

    function clearMacro() {
        endTake("Take discarded.");
        editingMacro = -1;
        $("macro").reset();
        showMode();
        $("commitMacro").textContent = "Add macro";
        $("macroError").textContent = "";
    }

    $("cancelMacro").onclick = clearMacro;
    $("macro").onsubmit = event => {
        event.preventDefault();
        try {
            const macros = current().macros.slice();
            macros[editingMacro < 0 ? macros.length : editingMacro] = {button: $("button").value, sequence: $("sequence").value};
            update({macros}, "Macro saved in this tab. Use Save all profiles to keep it.");
            clearMacro();
        } catch (error) {
            $("macroError").textContent = error.message;
        }
    };

    const vanguard = [
        "Use Fn+F2 to choose the profile. Hold Fn+M until the indicator pulses red.",
        "Enter the standard keys, then tap Fn+M. Check that the indicator flashes red.",
        "Press the destination key or Fn combination. An empty recording clears its existing assignment.",
        "For profile backups and key assignments, use Corsair Web Hub separately. Its files have a different format.",
    ];
    const guides = new Map([
        ["K100 RGB", [
            "Select the hardware profile. Choose Macro Record with the wheel button, then hold that button until the indicator lights.",
            "Choose a G-key, enter the keys, then press the same G-key to store the recording. Hold the wheel button to cancel.",
        ]],
        ["K70 MAX", [
            "Check that Tournament Mode is off. Use the profile switch to choose the intended profile.",
            "Hold Windows Lock for two seconds. When the indicator pulses white, enter the standard keys.",
            "Tap Windows Lock. When the indicator flashes quickly, choose a standard key or Fn combination. Hotkeys are reserved.",
        ]],
        ["K70 CORE", ["Use Fn+F2 to cycle onboard profiles. Corsair documents macro programming through iCUE for this model."]],
        ["K70 PRO TKL", ["Use Fn+F2 to cycle up to five profiles. Corsair documents Device Memory Mode in iCUE for assignments."]],
        ["VANGUARD 96", vanguard], ["VANGUARD PRO 96", vanguard],
    ]);

    function showGuide() {
        const guide = $("guide");
        const model = current().model;
        const steps = guides.get(model);
        guide.replaceChildren();
        if (!steps) {
            guide.append(node("p", "Consult your keyboard’s manual for profile switching and recording. No model-specific steps are available."));
            return;
        }
        const list = node("ol", "");
        list.append(...steps.map(step => node("li", step)));
        guide.append(list);
        const link = node("a", "Corsair guide ↗");
        link.target = "_blank";
        link.rel = "noopener noreferrer";
        link.href = model === "K100 RGB"
            ? "https://help.corsair.com/hc/en-us/articles/360050055212-How-to-Set-up-the-iCUE-control-wheel-of-your-K100-RGB-keyboard"
            : "https://www.corsair.com/uk/en/explorer/gamer/keyboards/" + model.toLowerCase().replaceAll(" ", "-") + "/";
        guide.append(link);
    }

    $("model").onchange = () => {
        attempt(() => update({model: $("model").value}, "Model updated in this profile."));
        $("model").value = current().model;
    };
    for (const id of ["windows", "board"]) {
        $(id).onclick = () => {
            endTake("Take discarded.");
            $("maps").hidden = id !== "windows";
            $("macros").hidden = id !== "board";
            $("windows").setAttribute("aria-pressed", id === "windows");
            $("board").setAttribute("aria-pressed", id === "board");
        };
    }

    function buildKeyboard() {
        const clusters = [
            [
                "Esc F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12",
                "Backquote 1 2 3 4 5 6 7 8 9 0 Minus Equals Backspace",
                "Tab Q W E R T Y U I O P LBracket RBracket Backslash",
                "CapsLock A S D F G H J K L Semicolon Quote Enter",
                "LShift Z X C V B N M Comma Period Slash RShift",
                "LCtrl LWin LAlt Space RAlt RWin Apps RCtrl",
            ], [
                "PrintScreen ScrollLock Pause", "Insert Home PgUp", "Delete End PgDn", "", "Up", "Left Down Right",
            ], [
                "", "NumLock NumPadDivide NumPadMultiply NumPadSubtract", "NumPad7 NumPad8 NumPad9 NumPadAdd",
                "NumPad4 NumPad5 NumPad6", "NumPad1 NumPad2 NumPad3 NumPadEnter", "NumPad0 NumPadDecimal",
            ],
        ];
        const legends = {
            Backquote: "`", Minus: "-", Equals: "=", LBracket: "[", RBracket: "]", Backslash: "\\",
            Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", PrintScreen: "PrtSc", ScrollLock: "ScrLk",
            CapsLock: "Caps", Backspace: "Back", NumLock: "Num", NumPadDivide: "/", NumPadMultiply: "*",
            NumPadSubtract: "-", NumPadAdd: "+", NumPadEnter: "↵", NumPadDecimal: ".", Left: "←", Right: "→", Up: "↑", Down: "↓",
        };
        for (const rows of clusters) {
            const cluster = node("div", "");
            for (const row of rows) {
                const line = node("div", "");
                for (const name of row.split(" ").filter(Boolean)) {
                    const key = button(legends[name] || name.replace("NumPad", ""), () => {
                        const side = $("pickTo").checked ? "to" : "from";
                        $(side).value = name;
                        showFields();
                        if (side === "from" && !$("to").disabled) $("pickTo").checked = true;
                    });
                    key.title = name;
                    line.append(key);
                }
                cluster.append(line);
            }
            $("keys").append(cluster);
        }
    }

    $("names").append(...api.names.map(k => new Option(k, k)));
    $("model").append(...api.models.map(m => new Option(m, m)));
    buildKeyboard();
    showFields();
    render();
})();
