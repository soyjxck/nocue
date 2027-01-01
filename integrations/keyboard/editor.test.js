// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const vm = require("node:vm");

const file = path => readFileSync(join(__dirname, path), "utf8");

// Exercise the actual editor scripts without opening a browser, clipboard or file picker.
function editor() {
    const elements = new Map();
    const downloads = new Map();
    class Element {
        constructor(tag) {
            this.tag = tag;
            this.children = [];
            this.classList = {toggle() {}};
            this.value = "";
        }
        setAttribute(k, v) { this[k] = String(v); }
        focus() { this.onfocus?.(); }
        append(...nodes) { this.children.push(...nodes); }
        replaceChildren(...nodes) { this.children = nodes; }
        querySelectorAll(tag) {
            return this.children.flatMap(c => c.tag === tag ? [c] : c.querySelectorAll?.(tag) || []);
        }
        click() {
            if (this.tag === "a") downloads.set(this.download, this.href);
            else if (!this.disabled) this.onclick({target: this});
        }
        reset() {
            const ids = this === $("remap") ? ["from", "to", "text", "app"] : ["button", "sequence"];
            for (const id of ids) $(id).value = "";
            if (this === $("remap")) {
                $("action").value = "key";
                $("exact").checked = false;
            }
        }
    }
    const $ = id => {
        assert.ok(elements.has(id), "Missing HTML element " + id);
        return elements.get(id);
    };
    const html = file("index.html");
    for (const [, tag, id] of html.matchAll(/<(\w+)\b[^>]*\bid="([^"]+)"/g)) {
        assert.equal(elements.has(id), false, "Duplicate element " + id);
        elements.set(id, new Element(tag));
    }
    $("remap").reset();
    const page = vm.createContext({
        document: {getElementById: $, createElement: tag => new Element(tag)},
        Option: class { constructor(text, value) { this.text = text; this.value = value; } },
        Blob, TextEncoder, TextDecoder, URL: {createObjectURL: blob => blob},
        setTimeout() {}, confirm: () => true, prompt: () => "Second profile",
    });
    for (const [, script] of html.matchAll(/<script defer src="([^"]+)"/g)) {
        vm.runInContext(file(script), page, {filename: script});
    }
    const load = async name => {
        $("file").files = [new Blob([file("fixtures/" + name + ".json")])];
        await $("file").onchange();
    };
    const download = async name => JSON.parse(await downloads.get(name).text());
    const submit = id => $(id).onsubmit({preventDefault() {}});
    return {$, load, submit, download, downloads};
}

test("a visual swap is atomic, editable and downloadable as the reviewed DSC map", async () => {
    const {$, submit, download} = editor();
    assert.equal($("export").disabled, true);
    const keys = $("keys").querySelectorAll("button");
    assert.equal(keys.length, 104);
    keys.find(k => k.title === "CapsLock").click();
    keys.find(k => k.title === "Esc").click();
    $("action").value = "swap";
    submit("remap");
    assert.deepEqual(JSON.parse($("json").textContent).profile.keys, [
        {from: "CapsLock", to: "Esc"}, {from: "Esc", to: "CapsLock"},
    ]);
    $("from").value = "F3";
    $("to").value = "Esc";
    $("action").value = "swap";
    submit("remap");
    assert.match($("ruleError").textContent, /already mapped/);
    assert.equal($("rules").children.length, 2);
    $("cancel").click();
    $("rules").children[0].querySelectorAll("button")[0].click();
    $("to").value = "F5";
    submit("remap");
    $("export").click();
    const output = await download("keyboard-profile.json");
    assert.deepEqual(output, JSON.parse($("json").textContent));
    assert.equal(output.profile.keys[0].to, "F5");
});

test("rejected imports preserve the active profile and macros never leak into DSC", async () => {
    const {$, load, submit, download, downloads} = editor();
    await load("library");
    assert.equal($("profile").children.length, 2);
    const before = $("json").textContent;
    await load("unsupported");
    assert.match($("status").textContent, /Import failed/);
    assert.equal($("json").textContent, before);
    $("board").click();
    assert.equal($("maps").hidden, true);
    $("button").value = "G3";
    $("sequence").value = "ctrl+a, 40ms, ctrl+c";
    $("save").click();
    assert.equal(downloads.size, 0);
    submit("macro");
    $("duplicate").click();
    $("save").click();
    const library = await download("nocue-keyboards.json");
    assert.equal(library.profiles.length, 3);
    assert.equal(library.profiles[2].macros[2].sequence, "Ctrl+A, 40ms, Ctrl+C");
    $("windows").click();
    $("export").click();
    assert.deepEqual(await download("keyboard-profile.json"), JSON.parse(before));
});

test("app-specific text is treated as data and imports append without overwriting", async () => {
    const {$, load, submit} = editor();
    $("from").value = "Ctrl+K, U";
    $("action").value = "text";
    $("action").onchange();
    assert.equal($("to").disabled, true);
    $("text").value = "<em>Hello</em>";
    $("app").value = "notepad.exe";
    $("exact").checked = true;
    submit("remap");
    assert.deepEqual(JSON.parse($("json").textContent).profile.shortcuts, [
        {from: "Ctrl+K, U", toText: "<em>Hello</em>", targetApp: "notepad.exe", exactMatch: true},
    ]);
    await load("powertoys");
    await load("powertoys");
    assert.equal($("profile").children.length, 3);
    assert.equal($("profile").children[2].text, "PowerToys (2)");
});
