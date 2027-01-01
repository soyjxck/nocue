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
        removeAttribute(name) { delete this[name]; }, focus() {}, load() {}, click() {}, remove() {},
        pause() { this.paused = true; }, paused: true,
    });
    for (const [, id] of page.matchAll(/\bid="([^"]+)"/g)) nodes.set(id, create());
    get("name").value = "Studio";
    get("mix").value = "seven";
    get("trim").value = "1.5";
    const levels = [], released = [], events = {}, downloads = [];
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
        document: {getElementById: get, createElement: create, body: create()},
        window: {addEventListener(name, cb) { events[name] = cb; }},
        Blob, setTimeout() {},
        URL: {createObjectURL(data) {
            if (data instanceof Blob) downloads.push(data);
            return "blob:" + ++urls;
        }, revokeObjectURL(url) { released.push(url); }},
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
    function adjust(index, gain) {
        const slider = get("bands").children[index].children[1];
        slider.value = String(gain);
        slider.oninput();
    }
    function open(file, field = "profile-file") {
        get(field).files = [file];
        return get(field).onchange();
    }
    return {get, choose, play, levels, released, events, bands, adjust, open, downloads, links: env.document.body.children, ...api};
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

test("refinement auditions one band at a time and locks both exports through review", async () => {
    const e = editor();
    const {get, levels} = e;
    get("mix").value = "off";
    get("spare").value = "Speakers (Spare)";
    get("headphones").value = "Headset (USB)";
    get("rate").value = "48000";
    get("rate").onchange();
    assert.equal(get("save-route").disabled, false);
    e.choose();
    assert.ok(get("refine").disabled);
    await e.play();
    get("refine").onclick();
    const master = e.master();
    for (let i = 0; i < 10; i++) {
        assert.ok(get("download").disabled && get("save-route").disabled);
        assert.equal(get("round").textContent, "Pair " + (i + 1) + " of 10 · " + levels[i].frequency.value + " Hz");
        const a = levels.map(f => f.gain.value);
        get("hear-b").onclick();
        assert.equal(e.master(), master);
        const b = levels.map(f => f.gain.value);
        assert.deepEqual(a.filter((v, j) => b[j] !== v), [-1.5]);
        assert.equal(b[i], 1.5);
        if (i === 1) {
            get("back").onclick();
            get("hear-b").onclick();
            get("prefer-b").onclick();
            get("hear-b").onclick();
        }
        get(i % 2 ? "same" : "prefer-b").onclick();
    }
    assert.ok(!get("keep").hidden && get("save-route").disabled);
    get("keep").onclick();
    assert.ok(!get("download").disabled && !get("save-route").disabled);
    assert.deepEqual(e.bands(), [1.5, 0, 1.5, 0, 1.5, 0, 1.5, 0, 1.5, 0]);
    assert.equal(JSON.parse(get("route-preview").textContent).filters.preamp.parameters.gain, -3);
    assert.deepEqual([...e.reopen(get("preview").textContent).bands], e.bands());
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

test("accepted A/B changes travel between presets and sessions without carrying the base, track or devices", async () => {
    const e = editor();
    const {get} = e;
    get("presets").children[1].onclick();
    const bass = e.bands();
    e.choose();
    await e.play();
    get("start-test").onclick();
    assert.ok(get("profile-panel").inert && get("save-profile").disabled && get("open-profile").disabled);
    for (const vote of ["prefer-b", "prefer-a", "same", "same", "same"]) {
        get("hear-b").onclick();
        get(vote).onclick();
    }
    get("keep").onclick();
    const offsets = [3,3,-3,-3,0,0,0,0,0,0];
    assert.deepEqual(e.bands(), bass.map((db, i) => db + offsets[i]));
    get("profile-name").value = "Evening";
    get("profile-name").oninput();
    get("save-profile").onclick();
    assert.equal(e.links[0].download, "noCUE-Evening.profile.json");
    assert.deepEqual(JSON.parse(await e.downloads[0].text()), {format: "noCUE listening profile v1", name: "Evening", offsets});
    get("presets").children[0].onclick();
    assert.deepEqual(e.bands(), offsets);
    assert.deepEqual(e.levels.map(f => f.gain.value), offsets);
    get("toggle-profile").onclick();
    assert.deepEqual(e.bands(), Array(10).fill(0));
    get("toggle-profile").onclick();
    assert.deepEqual(e.bands(), offsets);

    const other = editor({noAudio: true});
    other.get("presets").children[2].onclick();
    const dialogue = other.bands();
    await other.open(e.downloads[0]);
    assert.deepEqual(other.bands(), dialogue);
    assert.equal(other.get("profile-name").value, "Evening");
    other.get("toggle-profile").onclick();
    const combined = dialogue.map((db, i) => db + offsets[i]);
    assert.deepEqual(other.bands(), combined);
    const preset = other.get("preview").textContent;
    assert.deepEqual([...other.reopen(preset).bands], combined);
    assert.equal(other.settings().mix, "seven");
    assert.equal(other.settings().trim, 1.5);
    await other.open(new Blob([preset]), "file");
    assert.deepEqual(other.bands(), combined);
    assert.equal(other.get("toggle-profile").textContent, "Apply profile");
});

test("manual profiles are reversible at the slider limits and do not lose capped adjustments", async () => {
    const e = editor({noAudio: true});
    const {get, adjust} = e;
    adjust(0, -12);
    get("new-profile").onclick();
    adjust(0, 12);
    adjust(1, 0.5);
    get("presets").children[1].onclick();
    assert.deepEqual(e.bands().slice(0, 2), [12, 4.5]);
    assert.match(get("profile-note").textContent, /limit applies at 32 Hz/);
    get("toggle-profile").onclick();
    assert.deepEqual(e.bands().slice(0, 2), [4, 4]);
    get("toggle-profile").onclick();
    adjust(1, 3);
    get("save-profile").onclick();
    assert.deepEqual(JSON.parse(await e.downloads[0].text()).offsets, [24,-1,0,0,0,0,0,0,0,0]);
    get("clear-profile").onclick();
    assert.deepEqual(e.bands().slice(0, 2), [12,3]);
    assert.ok(get("profile-actions").hidden);
    get("presets").children[0].onclick();
    assert.deepEqual(e.bands(), Array(10).fill(0));
});

test("refinement carries prior choices, cancellation keeps adjustments and a late import cannot alter a trial", async () => {
    const e = editor();
    const {get} = e;
    get("new-profile").onclick();
    e.adjust(1, 2.5);
    e.choose();
    await e.play();
    let finish;
    const pending = e.open({size: 100, text: () => new Promise(resolve => { finish = resolve; })});
    get("refine").onclick();
    finish('{"format":"noCUE listening profile v1","name":"Lost","offsets":[1,2,3,4,5,6,7,8,9,0]}\n');
    await pending;
    assert.equal(get("profile-name").value, "Personal");
    assert.ok(get("save-profile").disabled && get("profile-panel").inert);
    get("hear-b").onclick();
    get("prefer-a").onclick();
    get("cancel").onclick();
    assert.deepEqual(e.bands().slice(0, 2), [0, 2.5]);
    get("refine").onclick();
    for (let i = 0; i < 10; i++) {
        get("hear-b").onclick();
        get(i === 1 ? "prefer-b" : "same").onclick();
    }
    get("keep").onclick();
    assert.deepEqual(e.bands().slice(0, 2), [0,4]);
    get("toggle-profile").onclick();
    assert.deepEqual(e.bands(), Array(10).fill(0));
});

test("bad profile loads and invalid names leave the active profile and preset intact", async () => {
    const e = editor();
    const {get} = e;
    get("new-profile").onclick();
    e.adjust(0, 3.5);
    get("save-profile").onclick();
    const text = await e.downloads[0].text();
    const preset = get("preview").textContent;
    for (const bad of [text.replace("v1", "v2"), text.replace("3.5", "25"), text.replace("3.5", "0.25"),
        text.replace("3.5", "null"), text.replace("3.5,", ""), text.replace("Personal", "../no"),
        text.replace("}", ',"optional":"extra"}'), preset, "x".repeat(4097)]) {
        await e.open(new Blob([bad]));
        assert.match(get("profile-note").textContent, /Couldn’t open/);
        assert.equal(get("preview").textContent, preset);
        assert.equal(get("toggle-profile").textContent, "Use base EQ");
    }
    get("profile-name").value = "a/b";
    get("profile-name").oninput();
    assert.ok(get("save-profile").disabled);
    assert.equal(get("download").disabled, false);
});
