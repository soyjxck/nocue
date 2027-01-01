// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const model = require("./model.js");
const keyboard = require("../keyboard/profile.js");

test("sample round-trips and the keyboard editor reads selected one-pass notes", () => {
    const doc = model.read(model.write(model.sample()));
    assert.deepEqual(doc, model.sample());
    const [profile] = keyboard.read(JSON.stringify(model.note(doc, 0)));
    assert.deepEqual(profile.profile, {keys: [], shortcuts: []});
    assert.deepEqual(profile.macros, [{button: "G1", sequence: "once: Down A, 90ms, Up A, 250ms, B"}]);
    const [remap] = keyboard.read(JSON.stringify(model.note(doc, 1)));
    assert.deepEqual(remap.macros, [{button: "G2", sequence: "once: PageDown"}]);
});

test("only balanced G-key notes in the common subset can transfer", () => {
    const doc = model.sample();
    const row = doc.bindings[0];
    for (const steps of ["Down K", "Up F5", "Tap Alt+F4", "Down Win\nTap L", "Tap A\n0–50ms", "60001ms\nA",
        "Tap A+Win", "Tap A,A", "A\n".repeat(257), "Toggle: B", "Run file", "Mouse1", "Tap A+A"]) {
        row.steps = steps;
        assert.throws(() => model.note(doc, 0), steps);
    }
    row.steps = "Down LCtrl\nTap RShift+K\nUp LCtrl";
    const note = keyboard.read(JSON.stringify(model.note(doc, 0)));
    assert.equal(note[0].macros[0].sequence, "once: Down Ctrl, RShift+K, Up Ctrl");
    row.key = "G7";
    assert.throws(() => model.note(doc, 0));
    row.key = "G1";
    row.kind = "Text";
    assert.throws(() => model.note(doc, 0));
});

test("malformed drafts, repeated fields and stale version numbers are refused", () => {
    for (const mutate of [
        d => d.pid = "1B11", d => d.version = 2, d => d.slot = 4, d => d.slot = false,
        d => d.winLock = 32, d => d.name = "\u202e", d => d.notes = "text",
        d => d.extra = 1, d => d.layers[0].colors = ["#ZXC"], d => d.layers[1].effect = "Rain",
        d => d.layers[0].enabled = 1, d => d.layers[0].colors = Array(257).fill("#00AAFDEE"),
        d => d.bindings[1].key = "G1", d => d.bindings[0].steps = "Tap A\n".repeat(4097),
        d => d.indicators.Name = "#123456", d => d.source = "Connected"
    ]) {
        const doc = model.sample();
        mutate(doc);
        assert.throws(() => model.read(JSON.stringify(doc)), mutate.toString());
    }
    const raw = JSON.stringify(model.sample());
    assert.throws(() => model.read(raw.replace('{"format"', '{"for\\u006dat":"other","format"')), /Repeated/);
    assert.throws(() => model.read("x".repeat(model.limit + 1)), /2 MiB/);
});

const source = file => readFileSync(join(__dirname, file), "utf8");

function setup() {
    const ids = new Map();
    let download = null;
    let accept = true;
    class Element {
        children = [];
        style = {};
        classList = {toggle() {}};
        setAttribute(k, v) { this[k] = v; }
        append(...parts) { this.children.push(...parts); }
        replaceChildren() { this.children = []; }
        click() { if (!this.disabled) this.onclick?.(); }
        select() {}
        focus() {}
    }
    for (const [, id] of source("index.html").matchAll(/ id="([^"]+)"/g)) {
        assert.ok(!ids.has(id));
        ids.set(id, new Element());
    }
    const $ = id => {
        assert.ok(ids.has(id), id);
        return ids.get(id);
    };
    const context = vm.createContext({
        document: {getElementById: $, createElement: () => new Element()},
        confirm: () => accept, TextDecoder, TextEncoder, Blob, setTimeout() {},
        URL: {createObjectURL(data) { download = data; }}
    });
    for (const [, name] of source("index.html").matchAll(/<script defer src="([^"]+)"/g)) {
        vm.runInContext(source(name), context);
    }
    return {
        $, allow(value) { accept = value; },
        async download(id = "save") {
            download = null;
            $(id).click();
            return download ? JSON.parse(await download.text()) : null;
        },
        async open(doc) {
            $("file").files = [new Blob([JSON.stringify(doc)])];
            await $("file").onchange();
        }
    };
}

test("sample edits include layer order, alpha, macros, flags and colours", async () => {
    const ui = setup(), {$} = ui;
    assert.equal($("name").value, "Night desk");
    $("layers").children[1].click();
    $("palette").children[2].click();
    $("opacity").value = "120";
    $("color").value = "#FFAABB";
    $("color").oninput();
    $("up").click();
    $("enabled").checked = false;
    $("enabled").onchange();
    const indicator = $("indicators").children[0].children[0];
    indicator.value = "#3366AA";
    indicator.oninput();
    const flag = $("flags").children[2].children[0];
    flag.checked = true;
    flag.onchange();
    $("newMacro").click();
    $("steps").value = "Tap F13";
    $("steps").oninput();
    const doc = await ui.download();
    assert.deepEqual(doc.layers[0].colors, ["#64E8CCFF", "#58B4FFFF", "#FFAABB78"]);
    assert.equal(doc.layers[0].enabled, false);
    assert.equal(doc.indicators.Profile, "#3366AA");
    assert.equal(doc.winLock, 7);
    assert.equal(doc.bindings[0].key, "G3");
    const exported = await ui.download("note");
    assert.equal(keyboard.read(JSON.stringify(exported))[0].macros[0].sequence, "once: F13");
    await ui.open(doc);
    assert.deepEqual(await ui.download(), doc);
    $("removeLight").click();
    $("removeBinding").click();
    $("reset").click();
    assert.deepEqual(await ui.download(), doc);
});

test("invalid imports or cancelled replacements leave local edits untouched", async () => {
    const ui = setup(), {$} = ui;
    $("name").value = "New draft";
    $("name").oninput();
    await ui.open({pid: "1B2D"});
    assert.equal((await ui.download()).name, "New draft");
    ui.allow(false);
    await ui.open(model.sample());
    assert.equal((await ui.download()).name, "New draft");
    $("steps").value = "Down Ctrl";
    $("steps").oninput();
    assert.equal(await ui.download("note"), null);
    assert.match($("status").textContent, /Release held keys/);
});

test("a minimal slot can receive a static layer and a first assignment", async () => {
    const ui = setup(), {$} = ui;
    const empty = {...model.sample(), source: "Slot files", layers: [], bindings: [], indicators: {}, winLock: null};
    await ui.open(empty);
    assert.equal($("lightEdit").hidden, true);
    assert.equal($("keyEdit").hidden, true);
    $("newLayer").click();
    $("newMacro").click();
    const doc = await ui.download();
    assert.equal(doc.layers[0].effect, "Static");
    assert.equal(doc.bindings[0].key, "G1");
});
