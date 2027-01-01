// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
const assert = require("node:assert/strict");
const {test} = require("node:test");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const vm = require("node:vm");
const page = readFileSync(join(__dirname, "index.html"), "utf8");
const scripts = [...page.matchAll(/<script id="\w+">([\s\S]*?)<\/script>/g)].map(m => m[1]).join("\n");

function editor(options = {}) {
    const nodes = new Map();
    const get = id => nodes.get(id);
    const create = () => ({
        children: [], value: "", append(...items) { this.children.push(...items); },
        setAttribute(name, value) { this[name] = String(value); },
        removeAttribute(name) { delete this[name]; }, focus() {}, load() {},
        pause() { this.paused = true; }, paused: true,
    });
    for (const [, id] of page.matchAll(/\bid="([^"]+)"/g)) nodes.set(id, create());
    get("name").value = "Studio";
    get("mix").value = "seven";
    get("trim").value = "1.5";
    const levels = [], released = [], events = {};
    const node = () => ({connect(next) { return next; }});
    const param = () => ({setTargetAtTime(value) { this.value = value; }});
    class Context {
        constructor() { this.state = "suspended"; this.destination = node(); }
        createBiquadFilter() {
            const filter = {...node(), gain: param(), frequency: {}, Q: {}};
            levels.push(filter);
            return filter;
        }
        createMediaElementSource(player) { assert.equal(player, get("player")); return node(); }
        createGain() { return {...node(), gain: param()}; }
        async resume() { if (options.resume) await options.resume(); this.state = "running"; }
        async suspend() { this.state = "suspended"; }
    }
    let urls = 0;
    const env = {
        document: {getElementById: get, createElement: create},
        window: {addEventListener(name, cb) { events[name] = cb; }},
        URL: {createObjectURL() { return "blob:" + ++urls; }, revokeObjectURL(url) { released.push(url); }},
        Math: Object.assign(Object.create(Math), {random: () => .75}),
        AudioContext: options.noAudio ? undefined : Context,
    };
    const api = vm.runInNewContext(scripts + "\n({settings, reopen, pair, master: () => graph.level.gain.value})", env);
    function choose(type = "audio/wav") {
        get("track").files = [{size: 20, type}];
        get("track").onchange();
    }
    async function play() {
        get("player").paused = false;
        await get("player").onplay();
    }
    const bands = () => Array.from(api.settings().bands);
    return {get, choose, play, levels, released, events, bands, ...api};
}

test("only local audio is allowed and a disabled audio engine leaves export available", () => {
    assert.match(page, /default-src 'none'; media-src blob:;/);
    assert.doesNotMatch(scripts, /fetch\(|getUserMedia|XMLHttpRequest/);
    const e = editor({noAudio: true});
    e.choose("text/html");
    assert.match(e.get("listening-note").textContent, /playable audio/);
    e.choose();
    assert.match(e.get("listening-note").textContent, /unavailable/);
    assert.equal(e.get("download").disabled, false);
});

test("random order reverses the same pair, bounded at the slider extremes", () => {
    const {pair} = editor();
    const base = [12, -12, 0, 0, 0, 0, 0, 0, 0, 0];
    const [a,b] = pair(base, 0, 1);
    assert.deepEqual([...a], [12, -9, ...base.slice(2)]);
    assert.deepEqual([...b], [9, -12, ...base.slice(2)]);
    assert.deepEqual([...pair(base, 0, -1)], [b,a]);
});

test("five choices use constant master gain, preserve the mix and only change the export on acceptance", async () => {
    const e = editor();
    const {get} = e;
    const original = get("preview").textContent;
    e.choose();
    assert.ok(get("player").paused && get("start-test").disabled);
    assert.deepEqual(e.levels.map(f => f.frequency.value), [32,64,125,250,500,1000,2000,4000,8000,16000]);
    await e.play();
    get("start-test").onclick();
    const gain = e.master();
    assert.ok(gain > 0 && gain < .5 && get("eq-panel").inert && get("download").disabled);
    for (const choice of ["prefer-a", "prefer-b", "same", "prefer-a", "prefer-b"]) {
        assert.ok(get("prefer-a").disabled);
        get("hear-b").onclick();
        assert.equal(e.master(), gain);
        assert.equal(get(choice).disabled, false);
        get(choice).onclick();
        assert.equal(get("preview").textContent, original);
    }
    assert.equal(get("keep").hidden, false);
    get("hear-a").onclick();
    assert.ok(e.levels.every(f => f.gain.value === 0));
    get("hear-b").onclick();
    const tuned = [-3,-3,3,3,0,0,-3,-3,3,3];
    assert.deepEqual(e.levels.map(f => f.gain.value), tuned);
    get("keep").onclick();
    const saved = e.reopen(get("preview").textContent);
    assert.deepEqual([...saved.bands], tuned);
    assert.equal(saved.trim, 1.5);
    assert.equal(saved.mix, "seven");
    assert.ok(!get("eq-panel").inert && !get("download").disabled);
    get("bypass").onclick();
    assert.ok(e.levels.every(f => f.gain.value === 0));
    assert.deepEqual(e.bands(), tuned);
});

test("going back and cancelling restore the starting curve, even when paused", async () => {
    const {get, choose, play, bands, levels} = editor();
    choose();
    get("presets").children[1].onclick();
    const original = bands();
    await play();
    get("start-test").onclick();
    get("hear-b").onclick();
    get("prefer-a").onclick();
    get("back").onclick();
    assert.ok(get("back").disabled);
    get("player").pause();
    get("hear-b").onclick();
    assert.ok(get("prefer-b").disabled);
    get("cancel").onclick();
    assert.deepEqual(bands(), original);
    assert.deepEqual(levels.map(f => f.gain.value), original);
});

test("replacement, decoding failure and leaving the page all release local files", async () => {
    const {choose, play, get, events, released, levels} = editor();
    choose();
    await play();
    get("start-test").onclick();
    choose();
    assert.equal(levels.length, 10);
    assert.ok(get("compare").hidden && get("player").paused);
    get("player").error = {};
    get("player").onerror();
    assert.equal(get("player").src, undefined);
    choose();
    events.pagehide();
    assert.deepEqual(released, ["blob:1", "blob:2", "blob:3"]);
});

test("a rejected play request cannot discard a newly chosen file", async () => {
    let reject;
    const e = editor({resume: () => new Promise((_, fail) => { reject = fail; })});
    e.choose();
    const pending = e.play();
    e.choose();
    reject(new Error("cancelled"));
    await pending;
    assert.deepEqual(e.released, ["blob:1"]);
    assert.equal(e.get("player").src, "blob:2");
    assert.ok(e.get("player").paused);
});
