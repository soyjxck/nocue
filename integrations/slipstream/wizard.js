// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

(() => {
    const $ = id => document.getElementById(id);
    const text = (tag, content) => {
        const node = document.createElement(tag);
        node.textContent = content;
        return node;
    };
    const list = (id, items) => $(id).replaceChildren(...items.map(item => text("li", item)));
    const cables = ["first", "second", "third"];
    let loading = false;
    let revision = 0;
    let saved;

    function option(id, pid, label) {
        const item = text("option", label);
        item.value = pid;
        $(id).append(item);
    }
    for (const [pid, model] of Pairing.models) {
        option("models", pid, model.label + " · " + model.kind);
        if (Pairing.watched.includes(pid)) option("keyboard", pid, Pairing.identify(pid));
    }
    for (const [pid, name] of Pairing.receivers) {
        option("adapters", pid, name + (Pairing.lookupOnly.has(pid) ? " · ID only" : ""));
    }

    function selection() {
        const mode = $("mode").value;
        const ids = [$("first").value];
        if (mode === "multipoint") {
            ids.push($("second").value);
            if ($("third").value.trim()) ids.push($("third").value);
        }
        return {mode, cables: ids, receiver: $("receiver").value, original: $("original").checked,
            blocked: loading || saved?.blocked};
    }

    function render() {
        const data = selection();
        for (const id of ["mode", ...cables, "receiver", "original"]) $(id).disabled = loading;
        const bluetooth = data.mode === "bluetooth";
        $("others").hidden = data.mode !== "multipoint";
        $("radio").hidden = bluetooth;
        for (const id of [...cables, "receiver"]) {
            $(id + "Hint").textContent = $(id).value.trim() ? Pairing.identify($(id).value) : "";
        }
        const hasHeadset = data.cables.some(id => Pairing.models.get(Pairing.product(id))?.kind === "headset");
        $("confirmText").textContent = hasHeadset ? "I have the headset’s original receiver."
            : data.mode === "multipoint" ? "This is the original receiver for one of these devices."
                : "I have this device’s original receiver.";
        const plan = Pairing.plan(data);
        $("candidates").textContent = plan.candidates.length ? "Receiver IDs to check · " + plan.candidates.join(", ") : "";
        const hold = plan.route === "hold";
        $("instructions").hidden = hold;
        $("repair").hidden = hold || data.mode !== "receiver" || Pairing.product(data.cables[0]) !== "1B4C"
            || Pairing.product(data.receiver) !== "1B66";
        $("decision").className = hold ? "hold" : "ready";
        const empty = !data.blocked && !data.cables.some(id => id.trim()) && (bluetooth || !data.receiver.trim());
        $("title").textContent = loading ? "Reading report…" : empty ? "Choose a device" : hold ? "Check before continuing" : plan.title;
        $("reason").textContent = loading ? "Checking the saved file locally."
            : empty ? "Select a model from the list or enter its cable ID. " + (bluetooth ? "Bluetooth needs no USB receiver."
                : "Then check the receiver’s own ID.")
            : saved?.invalid ? "Choose another report or clear it to enter IDs manually."
            : hold ? plan.reason
            : bluetooth ? "Check the exact model and any Windows prompt. A name can be imitated."
                : "The IDs fit a listed family. Only you can check the original adapter and exact variant.";
        $("before").textContent = "Resolve any firmware check, pause or update first. Keep cooling active and a spare input device ready. " +
            (["icue", "hub", "multipoint", "utility"].includes(plan.route)
                ? "Use a separate PC free of noCUE and competing tools. Stop if any prompt differs."
                : "Avoid competing tools. Stop if the controls differ.");
        list("steps", plan.steps);
        $("links").replaceChildren(...plan.links.map(([label, url]) => {
            const link = text("a", label + " ↗");
            link.href = url;
            link.target = "_blank";
            link.rel = "noopener noreferrer";
            return link;
        }));
    }

    function changed() {
        $("original").checked = false;
        render();
    }
    for (const id of [...cables, "receiver"]) $(id).oninput = changed;
    $("mode").onchange = changed;
    $("original").onchange = render;

    function setSelection({mode, cables: ids}) {
        $("mode").value = mode;
        cables.forEach((id, i) => { $(id).value = ids[i] || ""; });
        $("receiver").value = "";
    }

    function clearReport() {
        revision++;
        saved = undefined;
        loading = false;
        $("file").value = "";
        $("clear").hidden = true;
        $("report").hidden = true;
        list("reportLines", []);
        changed();
    }
    $("clear").onclick = clearReport;
    $("reset").onclick = () => {
        setSelection({mode: "receiver", cables: []});
        clearReport();
        clearResult();
        $("first").focus();
    };
    $("open").onclick = () => $("file").click();
    $("file").onchange = async () => {
        const file = $("file").files[0];
        if (!file) return;
        $("file").value = "";
        const current = ++revision;
        loading = true;
        $("clear").hidden = false;
        $("report").hidden = true;
        changed();
        // Reading a second file or resetting the form cancels any earlier result.
        try {
            if (file.size > Pairing.limit) throw new Error();
            const bytes = new Uint8Array(await file.arrayBuffer());
            if (current !== revision) return;
            saved = Pairing.decode(bytes);
            if (saved.selection) setSelection(saved.selection);
            $("reportTitle").textContent = "Saved data · may include simulated readings";
        } catch {
            if (current !== revision) return;
            saved = {invalid: true, blocked: true, lines: ["Choose a supported noCUE JSON file up to 256 KiB or clear the report to use manual IDs."]};
            $("reportTitle").textContent = "Cannot read this report";
        }
        loading = false;
        list("reportLines", saved.lines);
        $("report").hidden = false;
        changed();
    };

    function clearResult() {
        $("result").hidden = true;
    }
    $("keyboard").onchange = clearResult;
    $("scenario").onchange = clearResult;
    $("run").onclick = () => {
        const result = Pairing.simulate($("keyboard").value, $("scenario").value);
        const status = {confirmed: "new link confirmed", stopped: "watch stopped", waiting: "still waiting"};
        $("outcome").textContent = "Simulation only · " + status[result.state];
        list("trace", result.trace);
        $("explanation").textContent = result.reason;
        $("result").hidden = false;
    };
    changed();
})();
