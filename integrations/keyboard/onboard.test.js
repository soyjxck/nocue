// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const file = name => readFileSync(join(__dirname, name), "utf8");

function keyboard(confirm = () => true) {
    const elements = new Map();
    let download;
    class Element {
        constructor(tag) {
            this.tag = tag;
            this.children = [];
            this.classList = {toggle() {}};
            this.style = {};
            this.dataset = {};
        }
        append(node) { this.children.push(node); }
        replaceChildren() { this.children = []; }
        setAttribute(key, value) { this[key] = value; }
        click(shiftKey = false) {
            if (!this.disabled) this.onclick?.({shiftKey});
        }
    }
    for (const [, tag, id] of file("onboard.html").matchAll(/<(\w+)\b[^>]*\bid="([^"]+)"/g)) {
        assert.ok(!elements.has(id));
        elements.set(id, new Element(tag));
    }
    const $ = id => {
        assert.ok(elements.has(id), id);
        return elements.get(id);
    };
    for (const [, id, data] of file("onboard.html").matchAll(/<script type="application\/json" id="(\w+)">([\s\S]*?)<\/script>/g)) {
        $(id).textContent = data;
    }
    const document = {getElementById: $, createElement: tag => new Element(tag)};
    vm.runInNewContext(file("onboard.js"), {
        document, Blob, URL: {createObjectURL(blob) { download = blob; }},
        setTimeout() {}, confirm
    });
    return {
        $,
        key(name) {
            return $("board").children.flatMap(row => row.children).find(button => button.textContent === name);
        },
        async load(data, action = "open") {
            $(action).click();
            const text = JSON.stringify(data);
            $("file").files = [{size: text.length, text: async () => text}];
            await $("file").onchange();
        },
        async save() {
            $("export").click();
            return JSON.parse(await download.text());
        }
    };
}

test("built-in samples use the offline identity and let you review a keyboard or mouse edit", async () => {
    const {$, key, save} = keyboard();
    $("keyboardSample").click();
    assert.match($("target").textContent, /K95 RGB.*Slot 3.*Sample/);
    $("brush").value = "#ffddbb";
    key("G18").click();
    const keys = await save();
    assert.equal(keys.source.device, "0".repeat(64));
    assert.deepEqual(keys.changes, {G18: "#FFDDBB"});
    $("mouseSample").click();
    assert.equal($("mouseSettings").hidden, false);
    assert.equal($("export").disabled, true);
    key("Zone1").click();
    const mouse = await save();
    assert.equal(mouse.source.profile, "0".repeat(64));
    assert.equal(mouse.source.pid, "1B2E");
    assert.match($("status").textContent, /cannot be saved/);
});

test("sample selection respects unsaved edits and cancels a late read", async () => {
    const {$, key, load} = keyboard(() => false);
    const late = load(slot());
    $("mouseSample").click();
    await late;
    $("brush").value = "#abcd12";
    key("Zone1").click();
    $("keyboardSample").click();
    assert.equal(key("Zone1").style.backgroundColor, "#ABCD12");
    assert.equal($("export").disabled, false);
});

function slot() {
    return {
        format: "nocue/onboard/1", device: "a".repeat(64), profile: "b".repeat(64),
        pid: "1B11", slot: 2, layout: 0, firmware: "0204", colors: Array(144).fill("#042F38"),
        rows: [[["W", 26], ["A", 15], ["S", 27], ["D", 39], ["Backspace", 31]],
            [["[", 134], ["]", 90], ["N+", 128], ["G18", 143]]]
    };
}

test("sample, paint, undo, reset and export only real changes", async () => {
    const {$, load, key, save} = keyboard(), source = slot();
    await load(source);
    assert.equal($("export").disabled, true);
    key("W").click(true);
    assert.equal($("hex").textContent, "#042F38");
    $("brush").value = "#aabbcc";
    $("wasd").click();
    key("N+").click();
    assert.equal(key("N+").style.backgroundColor, "#AABBCC");
    $("undo").click();
    assert.equal(key("N+").style.backgroundColor, "#042F38");
    $("fill").click();
    $("reset").click();
    assert.equal($("export").disabled, true);
    $("undo").click();
    $("undo").click();
    assert.deepEqual(await save(), {
        format: "nocue/paint/1", source,
        changes: {W: "#AABBCC", A: "#AABBCC", S: "#AABBCC", D: "#AABBCC"}
    });
});

test("copy across models uses common key names and keeps the target and its extra keys", async () => {
    const {$, load, save} = keyboard(), target = slot(), donor = slot();
    donor.pid = "1B17";
    donor.slot = 1;
    donor.device = "c".repeat(64);
    donor.rows = [[["A", 15], ["W", 26], ["ISO1", 114]]];
    donor.colors[26] = "#122334";
    donor.colors[114] = "#ABCDEF";
    await load(target);
    await load(donor, "copy");
    assert.match($("status").textContent, /Matched 2/);
    assert.deepEqual(await save(), {format: "nocue/paint/1", source: target, changes: {W: "#122334"}});
});

test("invalid imports keep the current edit intact", async () => {
    const {$, load, save, key} = keyboard(), source = slot();
    await load(source);
    $("brush").value = "#234567";
    key("G18").click();
    for (const change of [
        {rows: [[["A", 15], ["B", 15]]]}, {rows: [[["A", 15], ["A", 16]]]},
        {rows: [[["Z", 144]]]}, {rows: [[["<b>", 12]]]}, {colors: Array(144).fill("#red")},
        {pid: "1B38"}, {firmware: "0000"}, {pid: "ABCD"}, {profile: "x".repeat(33000)}
    ]) {
        await load({...source, ...change});
        assert.match($("status").textContent, /Could not load/);
    }
    assert.deepEqual((await save()).changes, {G18: "#234567"});
});

function mouse(pid, mask) {
    const zones = pid === "1B1E" ? 4 : ["1B14", "1B19", "1B2F", "1B32"].includes(pid) ? 3 : 2;
    const stages = ["Sniper", "DPI1", "DPI2", "DPI3", "DPI4", "DPI5"];
    return {
        ...slot(), format: "nocue/onboard/2", pid, layout: 1, slot: 1,
        names: {profile: "Mouse", slot: "Day"},
        rows: [Array.from({length: zones}, (_, i) => ["Zone" + (i + 1), i]),
            stages.map((name, i) => [name, zones + i])],
        colors: Array(zones + 6).fill("#224466"),
        mouse: {mask, default: 2, lift: 4, snap: 0, stages: Array.from({length: 6}, () => [800, 900])}
    };
}

test("profile and slot labels are separate, undoable edits with a visible shared scope", async () => {
    const {$, load, save} = keyboard();
    const source = {...slot(), format: "nocue/onboard/2", names: {profile: "Shared", slot: "First"}};
    await load(source);
    assert.equal($("labels").hidden, false);
    $("profileName").value = "Shared\nName";
    $("profileName").onchange();
    assert.equal($("profileName").value, "Shared");
    $("profileName").value = "My 🖱";
    $("profileName").onchange();
    $("slotName").value = "Second";
    $("slotName").onchange();
    assert.match($("changes").textContent, /all slots/);
    $("undo").click();
    assert.equal($("slotName").value, "First");
    assert.deepEqual(await save(), {format: "nocue/paint/2", source, changes: {}, names: {profile: "My 🖱"}});
    await load(slot());
    assert.equal($("labels").hidden, true);
});

test("mouse stages, cross-model DPI, per-zone paint and disabled stages round trip", async () => {
    const {$, load, key, save} = keyboard();
    const source = mouse("1B1E", 31), donor = mouse("1B2E", 47);
    donor.mouse.stages[4] = [500, 600];
    donor.mouse.stages[5] = [700, 750];
    donor.mouse.stages[2] = [3500, 3300];
    await load(source);
    assert.equal($("stages").children[5].disabled, true);
    assert.equal(key("DPI5").disabled, true);
    assert.equal($("wasd").hidden, true);
    const x = $("stages").children[1].children[1].children[0];
    x.value = "0";
    x.onchange();
    assert.equal(x.value, 800);
    x.value = "4200";
    x.onchange();
    assert.deepEqual((await save()).dpi, {DPI1: [4200, 900]});
    await load(donor, "copyDpi");
    $("brush").value = "#1245ef";
    key("DPI5").click();
    key("Zone4").click();
    key("Sniper").click();
    assert.deepEqual(await save(), {
        format: "nocue/paint/2", source, changes: {Zone4: "#1245EF", Sniper: "#1245EF"}, dpi: {DPI2: [3500, 3300]}
    });
    $("reset").click();
    assert.equal($("export").disabled, true);
    await load(slot(), "copyDpi");
    assert.match($("status").textContent, /same device type/);
});

test("reject malformed mouse masks, stage counts, labels, ranges and zone layouts", async () => {
    const {$, load} = keyboard(), source = mouse("1B2E", 63);
    for (const update of [
        {mouse: {...source.mouse, mask: 64}}, {mouse: {...source.mouse, mask: 3}},
        {mouse: {...source.mouse, stages: []}}, {mouse: {...source.mouse, stages: Array(6).fill([800, 12001])}},
        {names: {profile: "Too long".repeat(3), slot: "test"}}, {rows: mouse("1B1E", 63).rows},
        {pid: "1B11"}, {layout: 0}
    ]) {
        await load({...source, ...update});
        assert.match($("status").textContent, /Could not load/);
    }
});

function extendedMouse(pid, mask) {
    const data = mouse(pid, mask);
    data.format = "nocue/onboard/3";
    data.mouse.snapByte = 5;
    return data;
}

test("v3 default stage, lift and snapping export only changed values and ignore a donor's settings", async () => {
    const {$, load, save} = keyboard();
    const source = extendedMouse("1B1E", 45), donor = extendedMouse("1B2E", 63);
    donor.mouse.stages[2] = [250, 400];
    donor.mouse.default = 4;
    donor.mouse.snap = 1;
    await load(source);
    assert.equal($("mouseSettings").hidden, false);
    assert.deepEqual($("default").children.map(option => option.value), ["2", "3", "5"]);
    assert.deepEqual($("lift").children.map(option => option.value), ["1", "2", "3", "4", "5"]);
    for (const [key, value] of [["default", "5"], ["lift", "3"], ["snap", "1"]]) {
        $(key).value = value;
        $(key).onchange();
    }
    assert.match($("changes").textContent, /Default DPI\s+DPI2 → DPI5/);
    assert.match($("changes").textContent, /Angle snapping\s+Off → On/);
    assert.deepEqual(await save(), {
        format: "nocue/paint/3", source, changes: {}, settings: {default: 5, lift: 3, snap: 1}
    });
    $("undo").click();
    assert.equal($("snap").value, "0");
    await load(donor, "copyDpi");
    assert.deepEqual(await save(), {
        format: "nocue/paint/3", source, changes: {}, settings: {default: 5, lift: 3}, dpi: {DPI2: [250, 400]}
    });
    $("reset").click();
    assert.equal($("default").value, "2");
    assert.equal($("lift").value, "4");
    assert.equal($("export").disabled, true);
});

test("old mouse snapshots, Sniper defaults and unsupported stage selections remain read-only", async () => {
    const {$, load, save} = keyboard();
    const source = extendedMouse("1B2E", 31);
    await load(source);
    for (const value of ["0", "5", "10"]) {
        $("default").value = value;
        $("default").onchange();
        assert.equal($("default").value, "2");
    }
    await load(extendedMouse("1B2E", 5));
    assert.equal($("default").disabled, true);
    source.mouse.default = 0;
    await load(source);
    assert.equal($("default").disabled, true);
    assert.equal($("default").value, "0");
    await load(mouse("1B2E", 31));
    assert.equal($("mouseSettings").hidden, true);
    $("brush").value = "#010203";
    $("fill").click();
    const edit = await save();
    assert.equal(edit.format, "nocue/paint/2");
    assert.ok(!("settings" in edit));
});

test("the new format requires matching device type and known snap reply parameter", async () => {
    const {$, load} = keyboard(), source = extendedMouse("1B2E", 31);
    for (const bad of [mouse("1B1E", 31), slot()]) {
        await load({...bad, format: "nocue/onboard/3"});
        assert.match($("status").textContent, /Could not load/);
    }
    for (const marker of [1, 2, false, "5"]) {
        await load({...source, mouse: {...source.mouse, snapByte: marker}});
        assert.match($("status").textContent, /Could not load/);
    }
});

test("red-only key painting, sampling and RGB conversion hide reserved channels", async () => {
    const {$, key, load, save} = keyboard();
    for (const pid of ["1B15", "1B44", "1B3F", "1B40"]) {
        const source = {...slot(), pid, slot: 1, firmware: "0308", format: "nocue/onboard/2",
            names: {profile: "Office", slot: "Red"}};
        source.colors[15] = "#93FEFF";
        await load(source);
        assert.equal($("brush").hidden, true);
        assert.equal($("brightness").hidden, false);
        assert.equal(key("A").style.backgroundColor, "#930000");
        key("A").click(true);
        assert.equal($("brightness").value, "147");
        $("brightness").value = "0";
        key("A").click();
        assert.equal(key("A").style.backgroundColor, "#000000");
        assert.deepEqual(await save(), {format: "nocue/paint/2", source, changes: {A: "#000000"}});
        $("undo").click();
        assert.equal($("export").disabled, true);
        const donor = slot();
        donor.colors[26] = "#00BF05";
        donor.colors[15] = "#0143D1";
        await load(donor, "copy");
        const edited = await save();
        assert.equal(edited.changes.W, "#BF0000");
        assert.equal(edited.changes.A, "#D10000");
        assert.equal(edited.source.colors[15], "#93FEFF");
        await load(donor);
        assert.equal($("brush").hidden, false);
        await load(source, "copy");
        assert.equal((await save()).changes.A, "#930000");
    }
});

test("each added mouse limits typed and copied DPI without losing earlier edits", async () => {
    const {$, load, key, save} = keyboard();
    for (const [pid, zones, maximum, revision] of [
        ["1B12", 2, 8200, "0302"], ["1B14", 3, 6400, "0302"], ["1B19", 3, 8200, "0302"],
        ["1B2F", 3, 10000, "0304"], ["1B32", 3, 6400, "0304"]
    ]) {
        const source = extendedMouse(pid, 63);
        await load({...source, firmware: "0308"});
        assert.match($("status").textContent, /Could not load/);
        source.firmware = revision;
        await load(source);
        assert.equal(key("Zone" + zones).disabled, false);
        assert.equal(key("Zone" + (zones + 1)), undefined);
        const x = $("stages").children[1].children[1].children[0];
        assert.equal(x.max, String(maximum));
        x.value = String(maximum);
        x.onchange();
        const original = await save();
        assert.deepEqual(original.dpi, {DPI1: [maximum, 900]});
        x.value = String(maximum + 1);
        x.onchange();
        assert.deepEqual(await save(), original);
        const donor = extendedMouse("1B1E", 63);
        donor.mouse.stages[1] = [150, 200];
        donor.mouse.stages[4] = [maximum + 1, 200];
        await load(donor, "copyDpi");
        assert.match($("status").textContent, /No stages copied/);
        assert.deepEqual(await save(), original);
        donor.mouse.stages[4][0] = maximum;
        await load(donor, "copyDpi");
        assert.deepEqual((await save()).dpi, {DPI1: [150, 200], DPI4: [maximum, 200]});
    }
});

test("keyboard firmware 3.x requires the exact product revision and supported model", async () => {
    const {$, load} = keyboard();
    const source = {...slot(), slot: 1, format: "nocue/onboard/2", names: {profile: "", slot: ""}};
    for (const [pid, firmware] of [["1B4F", "0324"], ["1B33", "0308"], ["1B40", "0100"], ["1B15", "0120"]]) {
        await load({...source, pid, firmware});
        assert.match($("status").textContent, /Loaded/);
    }
    for (const [pid, firmware] of [["1B4F", "0308"], ["1B33", "0324"], ["1B15", "0119"], ["1B45", "0308"]]) {
        await load({...source, pid, firmware});
        assert.match($("status").textContent, /Could not load/);
    }
});
