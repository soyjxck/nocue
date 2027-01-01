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
    let now = 0, timer;
    class Element {
        constructor(tag) {
            this.tag = tag;
            this.children = [];
            this.classList = {toggle() {}};
            this.value = "";
        }
        setAttribute(k, v) { this[k] = String(v); }
        focus() {
            if (document.activeElement !== this) document.activeElement?.onblur?.();
            document.activeElement = this;
            this.onfocus?.();
        }
        scrollIntoView() {}
        getBoundingClientRect() { return this.rect || {top: 10, bottom: 20, left: 10, right: 90, width: 80}; }
        append(...nodes) { this.children.push(...nodes); }
        replaceChildren(...nodes) { this.children = nodes; }
        querySelectorAll(tag) {
            return this.children.flatMap(c => c.tag === tag ? [c] : c.querySelectorAll?.(tag) || []);
        }
        click() {
            if (this.tag === "a") downloads.set(this.download, this.href);
            else if (!this.disabled) this.onclick({target: this, isTrusted: true});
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
    const document = Object.assign(new EventTarget(), {
        getElementById: $, createElement: tag => new Element(tag), hasFocus: () => true, visibilityState: "visible",
    });
    const window = Object.assign(new EventTarget(), {innerHeight: 600, innerWidth: 800});
    const page = vm.createContext({
        document, window, AbortController, performance: {now: () => now},
        setInterval(fn) { timer = fn; return 1; }, clearInterval() { timer = null; },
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
    const tick = ms => { now += ms; timer?.(); };
    const key = (code, type = "keydown", options = {}) => $("pad")["on" + type]?.({
        isTrusted: true, type, code, preventDefault() {}, get key() { throw new Error("Never read text"); }, ...options,
    });
    const move = (clientX, clientY) => $("pad").onmousemove?.({clientX, clientY, isTrusted: true});
    return {$, load, submit, download, downloads, document, window, key, move, tick};
}

test("the focused pad records physical transitions and relative motion, only saving a reviewed draft", async () => {
    const {$, key, tick, move, downloads, submit, download, document} = editor();
    $("board").click();
    $("button").value = "G1";
    $("motion").checked = true;
    $("pad").rect = {top: 10, bottom: 400, left: 10, right: 700, width: 690};
    $("start").onclick({isTrusted: false});
    assert.equal($("pad").onkeydown, undefined);
    $("start").click();
    assert.equal(document.activeElement, $("pad"));
    assert.match($("signal").textContent, /Recording/);
    key("KeyX", "keydown", {isTrusted: false});
    key("KeyQ", "keydown", {isComposing: true});
    key("ControlLeft");
    tick(25);
    key("KeyC");
    key("KeyC", "keydown", {repeat: true});
    tick(35);
    key("KeyC", "keyup");
    key("ControlLeft", "keyup");
    move(600, 300);
    tick(25);
    move(620, 310);
    tick(25);
    move(625, 295);
    move(800, 320);
    $("pad").onmouseleave();
    move(300, 100);
    tick(10);
    move(299, 101);
    assert.equal($("sequence").value, "");
    key("Escape");
    const draft = "Down Ctrl, 25ms, Down C, 35ms, Up C, Up Ctrl, 50ms, Move 25 -5, 10ms, Move -1 1";
    assert.equal($("sequence").value, draft);
    assert.equal($("pad").onkeydown, null);
    assert.equal($("pad").onmousemove, null);
    $("passes").value = "4";
    $("play").value = "count";
    $("play").onchange();
    assert.equal($("sequence").value, "4x: " + draft);
    assert.equal($("passes").disabled, false);
    $("save").click();
    assert.equal(downloads.size, 0);
    submit("macro");
    assert.equal(downloads.size, 0);
    $("save").click();
    const library = await download("nocue-keyboards.json");
    assert.deepEqual(library.profiles[0].macros, [{button: "G1", sequence: "4x: " + draft}]);
    $("sequences").children[0].querySelectorAll("button")[1].click();
    assert.equal($("play").value, "count");
    assert.equal($("passes").value, "4");
    $("play").value = "toggle";
    $("play").onchange();
    assert.equal($("sequence").value, "toggle: " + draft);
});

test("recording requires visible focus and clears every handler on discard, timeout or interruption", () => {
    for (const reason of ["blur", "hidden", "timeout", "lateKey", "offscreen", "switch", "pagehide", "window",
        "discard", "Tab", "MetaLeft", "AltRight", "tooMany"]) {
        const {$, tick, key, window, document, downloads} = editor();
        $("board").click();
        $("sequence").value = "F5";
        $("start").click();
        assert.equal(typeof $("pad").onkeydown, "function");
        assert.equal($("pad").onmousemove, undefined);
        key("KeyX");
        switch (reason) {
            case "blur": $("button").focus(); break;
            case "hidden":
                document.visibilityState = "hidden";
                document.dispatchEvent(new Event("visibilitychange"));
                break;
            case "timeout": tick(30000); break;
            case "lateKey": document.visibilityState = "hidden"; key("KeyZ"); break;
            case "offscreen": $("signal").rect = {width: 0}; tick(200); break;
            case "switch": $("windows").click(); break;
            case "pagehide": window.dispatchEvent(new Event("pagehide")); break;
            case "window": window.dispatchEvent(new Event("blur")); break;
            case "discard": $("discard").click(); break;
            case "tooMany":
                for (let i = 0; i < 130; i++) {
                    key("KeyA");
                    key("KeyA", "keyup");
                }
                break;
            default: key(reason);
        }
        assert.equal($("pad").onkeydown, null, reason);
        assert.equal($("pad").onkeyup, null, reason);
        assert.equal($("stop").disabled, true, reason);
        assert.equal($("start").disabled, false, reason);
        assert.equal($("sequence").value, "F5", reason);
        assert.equal(downloads.size, 0);
    }
});

test("Stop releases held keys in reverse, optional motion defaults off and the take never restarts", () => {
    const {$, key, tick, move, window} = editor();
    $("board").click();
    $("start").click();
    key("ShiftRight");
    key("KeyA");
    move(90, 65);
    tick(70);
    move(100, 110);
    $("stop").click();
    window.dispatchEvent(new Event("focus"));
    key("KeyB");
    assert.equal($("sequence").value, "Down RShift, Down A, 70ms, Up A, Up RShift");
    assert.equal($("pad").onkeydown, null);
});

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
