// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const api = require("./profile.js");

const fixture = name => readFileSync(join(__dirname, "fixtures", name + ".json"), "utf8");
const importMap = profile => api.read(JSON.stringify({profile}));

test("Microsoft DSC profile round trip preserves keys, shortcuts, Unicode, app scope and exact match", () => {
    const text = fixture("powertoys");
    const [item] = api.read("\uFEFF" + text);
    assert.deepEqual(api.exportDSC(item), JSON.parse(text));
    assert.deepEqual(api.read(JSON.stringify(api.exportDSC(item))), [item]);
    assert.deepEqual(importMap({keys: [{from: "A", to: "B"}]})[0].profile.shortcuts, []);
    assert.throws(() => api.exportDSC(importMap({})[0]), /empty DSC/);
});

test("library round trip keeps profiles and macro notes separate from DSC", () => {
    const text = fixture("library");
    const items = api.read(text);
    assert.deepEqual(api.library(items), JSON.parse(text));
    assert.deepEqual(api.exportDSC(items[0]), {profile: items[0].profile});
    assert.deepEqual(Object.keys(api.exportDSC(items[1])), ["profile"]);
    assert.throws(() => api.library([...items, api.blank(" WRITING ")]), /unique/);
    assert.throws(() => api.library([{...items[0], model: "Other model"}]), /model/);
    assert.throws(() => api.library([{...items[0], macros: [...items[0].macros, {button: "g1", sequence: "B"}]}]), /already/);
    assert.throws(() => api.library([]));
    assert.throws(() => api.library(Array(33).fill(items[0])));
});

test("all named keys work as triggers and outputs, with or without side distinctions", () => {
    assert.equal(new Set(api.names).size, 154);
    for (const k of api.names) {
        const other = k === "A" ? "B" : "A";
        assert.deepEqual(api.rule({from: k.toLowerCase(), to: other}), {from: k, to: other});
        assert.deepEqual(api.rule({from: other, to: k.toLowerCase()}), {from: other, to: k});
    }
    assert.deepEqual(api.rule({from: " shift + Lctrl + K , C ", to: "Win+ALT+Tab"}),
        {from: "LCtrl+Shift+K, C", to: "Alt+Win+Tab"});
    assert.deepEqual(api.rule({from: "Ctrl+Alt+Shift+Win+F24", to: "disable"}),
        {from: "Ctrl+Alt+Shift+Win+F24", to: "Disable"});
});

test("invalid combos, reserved shortcuts, app-specific single keys and ambiguous actions fail", () => {
    for (const from of ["", "Fn", "Disable", "A+B", "A+Ctrl", "A,B", "Ctrl+", "Ctrl+Ctrl+M", "RCtrl+LCtrl+A",
        "Win+L", "rwin+l", "Alt+LCtrl+Delete", "Ctrl+M, Shift", "Ctrl+M, K, L", "Ctrl+M, K+L", "VK99999"]) {
        assert.throws(() => api.rule({from, to: "Esc"}), from);
    }
    for (const item of [
        {to: "Ctrl+K, C"}, {to: "A"}, {to: "Win+L"}, {to: "B", toText: "both"}, {to: "B", exactMatch: false},
        {to: "Esc", targetApp: "notepad"}, {toText: 4}, {toText: ""}, {toText: "x\0y"}, {toText: "A".repeat(4097)},
        {from: "Ctrl+K", to: "Z", targetApp: "..\\foo"}, {from: "Ctrl+K", to: "Z", exactMatch: "no"},
        {from: "Ctrl+K", to: "Z", targetApp: "   "}, {from: "Ctrl+K", to: "Z", targetApp: "app.exe "},
    ]) assert.throws(() => api.rule({from: "A", ...item}));
});

test("conflicts are rejected by trigger, side and process, swaps stay valid", () => {
    const scoped = {from: "Ctrl+Shift+A", to: "C", targetApp: "NOTEPAD.exe"};
    const left = {from: "Shift+LCtrl+A", to: "D", targetApp: "notepad"};
    const right = {...left, from: "RCtrl+Shift+A"};
    const global = {from: "Ctrl+Shift+A", to: "E"};
    assert.throws(() => api.mapping([left, scoped]), /already mapped/);
    assert.throws(() => api.mapping([global, {...global, exactMatch: true}]), /already mapped/);
    assert.throws(() => api.mapping([{from: "Ctrl", to: "F6"}, {from: "RCtrl", to: "F5"}]), /already mapped/);
    assert.equal(api.mapping([left, right, global]).shortcuts.length, 3);
    const pair = [{from: "CapsLock", to: "Esc"}, {from: "Esc", to: "CapsLock"}];
    assert.deepEqual(api.mapping(pair).keys, pair);
    assert.throws(() => api.mapping([...pair, {from: "Esc", to: "Tab"}]));
});

test("an unsupported rule rejects the whole import, even if valid rows come first", () => {
    assert.throws(() => api.read(fixture("unsupported")), /Unsupported/);
    for (const obj of [
        {keys: null}, {shortcuts: {}}, {keys: [null]}, {keys: [{from: 25, to: "C"}]},
        {keys: [{from: "Ctrl+R", to: "Esc"}]}, {shortcuts: [{from: "A", to: "Esc"}]},
        {shortcuts: [{from: "Ctrl+R", runProgram: {filePath: "example.exe"}}]},
        {keys: [{from: "X", to: "B", extra: true}]}, {keys: Array(513).fill({from: "X", to: "B"})},
    ]) assert.throws(() => importMap(obj));
    for (const text of ["", "{", "null", "2", "[]", "{}", '{"format":"noCUE.keyboard/2","profiles":[]}',
        '{"profile":{},"__proto__":{}}', '{"profile":{"constructor":1}}', " ".repeat(api.maxBytes + 1)]) {
        assert.throws(() => api.read(text));
    }
});

test("duplicate JSON fields cannot discard earlier entries, including escaped names", () => {
    assert.throws(() => api.read('{"profile":{"keys":[],"\\u006beys":[]}}'), /Repeated/);
    assert.throws(() => api.read('{"profile":{"keys":[{"from":"A","to":"B","to":"C"}]}}'), /Repeated/);
    const literal = '{"from":"A","from":"X"}';
    assert.equal(importMap({keys: [{from: "A", toText: literal}]})[0].profile.keys[0].toText, literal);
});

test("macro syntax and limits mirror the desktop editor", () => {
    assert.equal(api.sequence(" ctrl + C, 00200 MS, CTRL+v"), "Ctrl+C, 200ms, Ctrl+V");
    for (const input of ["Ctrl+Shift+S", "Alt+Tab", "0", "F12", "Win+Left", "Esc, PageUp, PageDown", "Ctrl+Shift+Alt+Win+A+B+C+D",
        "F24, 0ms", "F1" + ", 60000ms".repeat(5)]) assert.equal(api.sequence(input), input);
    assert.equal(api.sequence("A,".repeat(255) + "B").split(",").length, 256);
    for (const input of ["", "20ms", "Shift+shift", "Ctrl++S", "F25", "a, 60001ms", "Alt,", "Alt+, B", "cmd.exe",
        "A+B+C+D+E+F+G+H+I", "A, -1ms", "A, 1.5ms", "Ctrl+PgUp", "A,".repeat(256) + "A",
        "F1" + ", 60000ms".repeat(5) + ", 1ms", " ".repeat(4096) + "A"]) {
        assert.throws(() => api.sequence(input), input);
    }
});

test("profile size limits apply to the actual UTF-8 download after formatting", () => {
    const row = {from: "A", toText: "😀".repeat(2000)};
    const item = api.blank("Unicode");
    item.profile = api.mapping(api.names.filter(k => !["Ctrl", "Shift", "Win", "Alt"].includes(k)).map(from => ({...row, from})));
    assert.throws(() => api.library([item]), /1 MiB/);
});

test("advanced playback round trips with the same limits and reserved chords as the desktop", () => {
    assert.equal(api.sequence(" 03X: down ctrl, 020ms, move +12 -03, rshift, up CTRL"),
        "3x: Down Ctrl, 20ms, Move 12 -3, RShift, Up Ctrl");
    for (const text of ["once: A", "hold: Move 10 20", "toggle: Down Shift, Comma, Up Shift",
        "100x: Move -2048 2048, 3000ms", "Down, Up, Down Down, Up Down", "Down Ctrl, A, Up Ctrl"]) {
        assert.equal(api.sequence(text), text);
    }
    for (const text of ["0x: A", "1x: A", "101x: A", "6x: A, 60000ms", "repeat: A", "hold: toggle: A",
        "Move 2049 0", "Move -2049 0", "Move 0 0", "Move 1 2 3", "Move .5 1", "Up Shift", "Down A, Down A",
        "Win+L", "RWin+L", "Down Ctrl, Alt+Delete", "Down Delete, Down Alt, Down RCtrl"]) {
        assert.throws(() => api.sequence(text), text);
    }
});
