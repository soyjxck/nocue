// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const vm = require("node:vm");
const P = require("./pairing.js");
const file = path => readFileSync(join(__dirname, path), "utf8");
const single = (id, receiver, original = true) => P.plan({mode: "receiver", cables: [id], receiver, original});
const multi = (cables, receiver) => P.plan({mode: "multipoint", cables, receiver, original: true});
const bluetooth = (...cables) => P.plan({mode: "bluetooth", cables});

test("Every reviewed cable, Bluetooth and Multipoint entry agrees with the core planner", () => {
    const rust = file("../../crates/core/src/pairing.rs").split("pub const MODELS:")[1].split("\n];")[0];
    const entries = rust.split(/\bentry\(\s*0x/).slice(1);
    assert.equal(P.models.size, 36);
    assert.match(P.identify("2B21"), /VANGUARD AIR 99/);
    assert.equal(entries.length, P.models.size);
    for (const row of entries) {
        const [, pid, name, kind, shared] = /^(\w{4}),\s*"([^"]+)",\s*"(\w+)",\s*(true|false)/.exec(row);
        const m = P.models.get(pid);
        assert.deepEqual([m.name, m.kind, m.multipoint], [name, kind, shared === "true"]);
        assert.equal(bluetooth(pid).route === "bluetooth", !/,\s*""\s*,?\s*\)\s*,?\s*$/.test(row), pid);
        for (const adapter of m.allowed) {
            const result = single(pid, adapter);
            assert.ok(result.steps.length >= 3, pid);
            assert.ok(result.links.length, pid);
            for (const [, url] of result.links) assert.match(url, /^https:\/\/(?:assets|www|help)\.corsair\.com\//);
            assert.equal(single(pid, adapter, false).route, "hold");
        }
    }
    assert.equal([...P.models.values()].filter(m => m.bluetooth).length, 29);
    assert.equal([...P.models.values()].filter(m => m.multipoint).length, 18);
});

test("Receiver IDs stay separate from the guided cable IDs, including headsets with only a radio connection", () => {
    const rows = file("../../crates/known/devices.csv").split(/\r?\n/);
    assert.equal(P.receivers.size, 51);
    assert.equal(P.lookupOnly.size, 27);
    const candidates = new Set([...P.models.values()].flatMap(m => m.allowed));
    assert.equal(candidates.size, 24);
    for (const pid of P.receivers.keys()) {
        assert.ok(rows.some(line => line.includes(",1B1C," + pid + ",") && (line.includes(",dongle,") || line.includes("USB receiver,"))), pid);
        assert.notEqual(candidates.has(pid), P.lookupOnly.has(pid));
        if (P.lookupOnly.has(pid)) {
            assert.match(P.identify(pid), /ID only/);
            assert.equal(single("1B4C", pid).route, "hold");
        }
        assert.equal(P.models.has(pid), false);
        assert.equal(single(pid, "1BDC").route, "hold");
        assert.equal(bluetooth(pid).route, "hold");
        assert.match(P.identify(pid), /receiver/);
    }
});

test("Hardware IDs allow a revision and interface, reject instance paths, wrong vendors and malformed values", () => {
    for (const text of ["1b4c", " 1B1C:1b4C ", "usb\\vid_1B1C&pid_1b4c&rev_0101&mi_01", "HID\\VID_1B1C&PID_1B4C&MI_01&Col02"]) {
        assert.equal(P.product(text), "1B4C");
        assert.equal(single(text, "1B66").route, "icue");
    }
    for (const text of ["USB\\VID_2E95&PID_1B4C", "USB\\VID_1B1C&PID_1B4C\\PRIVATE", "1B4C\n1B66",
        "2E95:1B4C", "1B4CX", "0x1B4C", "1Ｂ4C", 1234, ["1B4C"], null]) {
        assert.equal(P.product(text), null);
        assert.doesNotMatch(P.identify(text), /PRIVATE/);
    }
    for (const pair of [["1B4C","1B65"], ["2B32","1B66"], ["2B10","1BDC"], ["2B21","1BDC"],
        ["2B02","2B1B"], ["2B25","2B34"], ["2B29","2B35"], ["2B43","2B1B"], ["0A3D","0A42"],
        ["1B4C","FFFF"], ["FFFF","1B66"], ["1B4C","1B4C"], ["1B4C",""]]) {
        assert.equal(single(...pair).route, "hold", pair.join("/"));
    }
    assert.equal(single("1B4C", "1B66", "yes").route, "hold");
});

test("Model-specific pairing paths keep the two Fn + Delete sequences separate", () => {
    for (const pid of P.watched) {
        const plan = single(pid, pid === "2B02" ? "1BDC" : "2B1B");
        assert.equal(plan.route, "watch");
        assert.match(plan.steps.join(" "), /Start watch.*Fn \+ Delete for two seconds/);
    }
    for (const pid of ["2B10", "2B11", "2B23"]) {
        const plan = single(pid, "2B07");
        assert.equal(plan.route, "k65");
        assert.match(plan.steps.join(" "), /adapter unplugged.*Fn \+ Delete for three seconds.*Insert.*120 seconds/);
        assert.doesNotMatch(plan.steps.join(" "), /watch/i);
    }
    assert.match(single("2B2E", "1BDC").steps.join(" "), /three-dot/);
    assert.match(single("2B25", "2B35").steps.join(" "), /Device Setting/);
    assert.equal(single("2B43", "2B42").route, "utility");
    assert.equal(single("0A54", "0A55").route, "void");
    assert.match(bluetooth("1B4C").steps.join(" "), /Profile Up/);
    assert.equal(bluetooth("1B4C", "2B02").route, "hold");
    assert.equal(bluetooth("0A69").route, "hold");
});

test("Multipoint needs two or three reviewed, distinct kinds and always uses the headset adapter when present", () => {
    for (const a of P.models.values()) {
        for (const b of P.models.values()) {
            const adapter = b.kind === "headset" ? b.allowed[0] : a.allowed[0];
            assert.equal(multi([a.pid, b.pid], adapter).route === "multipoint",
                a.multipoint && b.multipoint && a.kind !== b.kind, a.pid + " / " + b.pid);
        }
    }
    const group = ["1B6E", "1B98", "0A69"];
    assert.equal(multi(group, "0A6B").route, "multipoint");
    assert.equal(multi(group, "1B62").route, "hold");
    assert.equal(multi(["1B6E", "1B98"], "1B62").route, "multipoint");
    assert.equal(multi(["1B6E", "1B98"], "1BDC").route, "multipoint");
    for (const bad of [[], ["1B6E"], [...group, "1B4C"], ["1B4C", "1B4C", "0A69"]]) {
        assert.equal(multi(bad, "0A6B").route, "hold");
    }
});

const known = {slot: 1, pid: "1B98", vid: "1B1C", type: "known", paired: true, connected: true, association: "confirmed"};
function snapshot(changes = {}, receiver = {}) {
    return {pairing: {source: "snapshot", blocked: false, firmwareNeedsAttention: false,
        receivers: [{name: "PRIVATE", receiverConnected: true, listReadable: true, mismatch: null, paired: true,
            slots: [known, {...known, slot: 2, pid: "1BAB", connected: false}], ...receiver}], ...changes}};
}
const lookup = {pairing: {source: "offline", mode: "receiver", devices: [{pid: "1b6e"}, {pid: "1B98"}],
    steps: ["PRIVATE"], action: "PRIVATE"}};

test("Saved offline CLI lookups only suggest IDs. Both Windows UTF encodings work", () => {
    for (const encoding of ["utf8", "utf16le"]) {
        const imported = P.decode(Buffer.from("\ufeff" + JSON.stringify(lookup), encoding));
        assert.deepEqual(imported.selection, {mode: "multipoint", cables: ["1B6E", "1B98"]});
        assert.doesNotMatch(JSON.stringify(imported), /PRIVATE/);
    }
    const usb = P.report({usb_id: "1B1C:1B66", native_write: false, model: "PRIVATE"});
    assert.equal(usb.selection, undefined);
    assert.match(usb.lines[0], /IRONCLAW/);
    const watch = P.report({pairing: {source: "watch", pid: "2B0F", slot: 7, association: "confirmed", connected: true}});
    assert.equal(watch.selection, undefined);
    assert.match(watch.lines[0], /past confirmation/);
});

test("Snapshot radio slots cannot supply cable or receiver selections or prove current status", () => {
    const saved = P.report(snapshot());
    const demo = P.report(snapshot({}, {name: "Demo SLIPSTREAM receiver"}));
    assert.match(demo.lines[0], /^Simulated receiver 1.*online in the file/);
    assert.equal(saved.selection, undefined);
    assert.doesNotMatch(JSON.stringify(saved), /PRIVATE/);
    assert.match(saved.lines.join(" "), /1B98.*online.*1BAB.*offline or asleep.*previously confirmed/);
    for (const bad of [{type: "unsupported"}, {vid: "ABCD"}, {type: "unknown"}, {pid: "PRIVATE"}, {connected: null}]) {
        const result = P.report(snapshot({}, {slots: [{...known, ...bad}]}));
        assert.doesNotMatch(result.lines.join(" "), /PRIVATE|1B98|confirmed/);
    }
    assert.match(P.report(snapshot({}, {listReadable: null})).lines.join(" "), /No readable list/);
    for (const data of [snapshot({blocked: true}), snapshot({firmwareNeedsAttention: true}), snapshot({}, {mismatch: true})]) {
        const result = P.report(data);
        assert.equal(result.blocked, true);
        assert.equal(P.plan({mode: "bluetooth", cables: ["1B98"], blocked: result.blocked}).route, "hold");
    }
});

test("Community reports and copied readings provide hints without selecting a peer", () => {
    const d = {kind: "keyboard", child: false, problem: false, observedPid: null};
    const one = {format: "noCUE report 1", source: "simulation", device: d, pid: "1B62", connection: "receiver"};
    const result = P.report(one);
    assert.equal(result.selection, undefined);
    assert.match(result.lines.join(" "), /Simulated.*Entered ID.*K57.*receiver/);
    assert.throws(() => P.report({...one, device: {...d, observedPid: "1B6E"}}));
    const copied = {format: "noCUE observations 1", source: "service", devices: [d]};
    assert.match(P.report(copied).lines.join(" "), /No pairing IDs/);
    assert.equal(P.report({...copied, devices: [{...d, cooling: "blocked"}]}).blocked, true);
    assert.throws(() => P.report({...copied, devices: [{...d, child: true, observedPid: "1B6E"}]}));
});

test("Malformed and oversized reports cannot supply a plan", () => {
    for (const data of [null, {}, snapshot({blocked: "false"}), snapshot({}, {slots: [known,known]}),
        snapshot({}, {slots: [null]}), {pairing: {...lookup.pairing, devices: [{pid: "1b4c", vid: "9999"}]}},
        {pairing: {...lookup.pairing, devices: [{pid: "1B4C/private"}]}}, {pairing: {...lookup.pairing, mode: "bluetooth"}}]) {
        assert.throws(() => P.report(data));
    }
    for (const bytes of [Buffer.from("{"), new Uint8Array(0), new Uint8Array(P.limit + 1), Uint8Array.of(0xff)]) {
        assert.throws(() => P.decode(bytes));
    }
});

test("Simulated watch outcomes require real changes in the input readings", () => {
    for (const pid of P.watched) {
        assert.equal(P.simulate(pid, "new").state, "confirmed");
        assert.equal(P.simulate(pid, "asleep").state, "waiting");
        for (const scenario of ["wake", "wrong", "swapped", "extra", "firmware", "timeout"]) {
            assert.equal(P.simulate(pid, scenario).state, "stopped");
        }
        assert.match(P.simulate(pid, "timeout").reason, /Two minutes/);
    }
    assert.equal(P.simulate("2B10", "new").state, "stopped");
    const replay = (...events) => P.replay("2B02", "1BDC", events);
    const start = {time: 0, adapter: "A", slots: []};
    const ready = {...start, time: 1};
    const peer = {slot: 3, pid: "2B02", connected: true, association: "observed"};
    const observed = {...start, time: 2, slots: [peer]};
    const online = {...start, time: 3, slots: [{...peer, association: "confirmed"}]};
    assert.equal(replay(start, ready, observed, online).state, "confirmed");
    assert.equal(replay(start, ready, observed).state, "waiting");
    assert.equal(replay(start, ready, online).state, "stopped");
    assert.equal(replay(start, {...ready, time: 0.5}, observed, online).state, "stopped");
    for (const fault of [{time: 2}, {time: 7}, {slots: []}, {slots: [{...online.slots[0], slot: 4}]},
        {slots: [{...online.slots[0], pid: "2B21"}]}, {slots: [null]}]) {
        assert.equal(replay(start, ready, observed, {...online, ...fault}, online).state, "stopped");
    }
});

// Execute both classic scripts in the page's load order. No network, storage,
// native bridge or browser device APIs are supplied to this fake document.
function page() {
    class Element {
        constructor(tag) {
            this.tag = tag;
            this.value = "";
            this.children = [];
            this.textContent = "";
            this.hidden = false;
        }
        append(child) {
            if (this.tag === "select" && !this.children.length) this.value = child.value;
            this.children.push(child);
        }
        replaceChildren(...children) { this.children = children; }
        focus() {}
        set(value) {
            this.value = value;
            (this.oninput || this.onchange)();
        }
        accept() {
            this.checked = true;
            this.onchange();
        }
        load(data) {
            const bytes = Buffer.from(JSON.stringify(data));
            this.files = [{size: bytes.length, arrayBuffer: async () => bytes}];
            return this.onchange();
        }
    }
    const html = file("index.html");
    const fields = new Map();
    for (const [line, tag, id] of html.matchAll(/<(\w+)\b[^>]*\bid="([^"]+)"[^>]*>/g)) {
        assert.ok(!fields.has(id), id);
        const e = new Element(tag);
        e.hidden = /\bhidden\b/.test(line);
        fields.set(id, e);
    }
    const $ = id => {
        assert.ok(fields.has(id), id);
        return fields.get(id);
    };
    for (const [, id] of html.matchAll(/(?:\bfor|\blist|aria-labelledby)="([^"]+)"/g)) $(id);
    for (const [, id] of html.matchAll(/href="#([^"]+)"/g)) $(id);
    for (const [, src] of html.matchAll(/(?:src|href)="(?!#|https:)([^"]+)"/g)) assert.ok(file(src));
    for (const [, id, body] of html.matchAll(/<select id="(\w+)">([\s\S]*?)<\/select>/g)) {
        $(id).value = /<option value="(\w+)"/.exec(body)?.[1] || "";
    }
    assert.match(html, /default-src 'none'; script-src 'self'; style-src 'self'/);
    const context = vm.createContext({document: {getElementById: $, createElement: tag => new Element(tag)}, TextDecoder});
    for (const [, script] of html.matchAll(/<script defer src="([^"]+)"><\/script>/g)) {
        vm.runInContext(file(script), context, {filename: script});
    }
    return $;
}

test("The page clears stale instructions and separates simulation, original repair notes and Bluetooth", () => {
    const $ = page();
    assert.equal($("models").children.length, P.models.size);
    assert.equal($("adapters").children.length, P.receivers.size);
    assert.equal($("instructions").hidden, true);
    $("first").set("1B4C");
    assert.match($("candidates").textContent, /1B66/);
    $("receiver").set("1B66");
    assert.equal($("instructions").hidden, true);
    $("original").accept();
    assert.equal($("repair").hidden, false);
    assert.equal($("instructions").hidden, false);
    $("first").set("2B32");
    assert.equal($("original").checked, false);
    assert.equal($("instructions").hidden, true);
    assert.equal($("steps").children.length, 0);
    assert.equal($("repair").hidden, true);
    $("mode").set("bluetooth");
    assert.equal($("radio").hidden, true);
    assert.match($("title").textContent, /Windows/);
    $("run").onclick();
    assert.match($("outcome").textContent, /^Simulation only .*confirmed/);
    $("scenario").set("wake");
    assert.equal($("result").hidden, true);
    $("run").onclick();
    assert.match($("outcome").textContent, /^Simulation only .*stopped/);
    assert.match($("title").textContent, /Windows/);
    $("reset").onclick();
    assert.equal($("first").value, "");
    assert.equal($("instructions").hidden, true);
});

test("File import never treats radio IDs as cable IDs or combines a new saved lookup with a previous adapter", async () => {
    const $ = page();
    $("first").set("2B02");
    $("receiver").set("1BDC");
    $("original").accept();
    await $("file").load(snapshot({firmwareNeedsAttention: true}));
    assert.equal($("first").value, "2B02");
    assert.equal($("original").checked, false);
    $("original").accept();
    assert.equal($("instructions").hidden, true);
    assert.match($("reportTitle").textContent, /simulated/);
    await $("file").load(lookup);
    assert.equal($("mode").value, "multipoint");
    assert.equal($("second").value, "1B98");
    assert.equal($("receiver").value, "");
    assert.equal($("original").checked, false);
    $("receiver").set("1B62");
    $("original").accept();
    assert.equal($("instructions").hidden, false);
    assert.match($("links").children[0].href, /^https:\/\/help\.corsair\.com\//);
    await $("file").load({message: "PRIVATE"});
    assert.equal($("instructions").hidden, true);
    assert.doesNotMatch($("reportLines").children[0].textContent, /PRIVATE/);
    $("clear").onclick();
    assert.equal($("report").hidden, true);
    assert.equal($("original").checked, false);
});

test("Clearing a pending file or opening a new one discards late results", async () => {
    for (const reset of [true, false]) {
        const $ = page();
        let finish;
        $("file").files = [{size: 200, arrayBuffer: () => new Promise(resolve => { finish = resolve; })}];
        const pending = $("file").onchange();
        assert.equal($("first").disabled, true);
        if (reset) $("reset").onclick();
        else await $("file").load(snapshot({blocked: true}));
        finish(Buffer.from(JSON.stringify(lookup)));
        await pending;
        assert.equal($("first").value, "");
        assert.equal($("report").hidden, reset);
        assert.equal($("first").disabled, false);
        assert.equal($("instructions").hidden, true);
    }
});
