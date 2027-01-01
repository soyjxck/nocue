// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
const assert = require("node:assert/strict");
const {test} = require("node:test");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const vm = require("node:vm");

const read = name => readFileSync(join(__dirname, name), "utf8");
const page = read("index.html");
const script = id => page.split('<script id="' + id + '">')[1].split("</script>")[0];
const {render, reopen, curves} = vm.runInNewContext(script("filters") + "\n({render, reopen, curves})");
const flat = {name: "Test", bands: curves.Flat, mix: "off", trim: 0};

test("bundled filter files can be reopened and regenerated", () => {
    for (const name of ["Dialogue", "Surround-51", "Surround-71"]) {
        const text = read("noCUE-" + name + ".txt");
        const saved = reopen(text);
        assert.equal(saved.name, name);
        assert.equal(render(saved).replaceAll("\r\n", "\n"), text.replaceAll("\r\n", "\n"));
    }
});

test("flat bypass, negative bands, automatic preamp and optional reduction", () => {
    assert.ok(render(flat).trim().split("\r\n").every(line => line.startsWith("#")));
    const bands = [-12, 12, 3, -2, 1, 0, -0.5, 1.5, 2, 0];
    const custom = render({...flat, bands, trim: 2.5});
    assert.ok(custom.endsWith("Preamp: -14.5 dB\r\nGraphicEQ: 32 -12; 64 12; 125 3; 250 -2; 500 1; 1000 0; 2000 -0.5; 4000 1.5; 8000 2; 16000 0\r\n"));
    assert.doesNotMatch(custom, /Copy:|Delay:/);
    assert.doesNotMatch(render({...flat, bands: Array(10).fill(-1)}), /Preamp:/);
    assert.match(render({...flat, trim: 12}), /Preamp: -12 dB/);
    for (const bands of Object.values(curves)) {
        for (const mix of ["off", "stereo", "five", "seven"]) {
            const text = render({...flat, bands, mix});
            assert.equal(render(reopen(text)), text);
        }
    }
});

test("rejects invalid gains, unexpected commands, paths and malformed profiles", () => {
    for (const name of ["", ".", "../a", "a: b", "x\r\nInclude: other", "A".repeat(33), ["name"]]) {
        assert.throws(() => render({...flat, name}));
    }
    for (const trim of [-1, 12.5, 0.25, null, "0", NaN, Infinity]) assert.throws(() => render({...flat, trim}));
    for (const bands of [[], Array(10), Array(11).fill(0), ...[12.5, -13, 1.25, null, NaN, "1"].map(v => Array(10).fill(v))]) {
        assert.throws(() => render({...flat, bands}));
    }
    for (const mix of ["__proto__", "unknown", ["five"]]) assert.throws(() => render({...flat, mix}));
    const text = render({...flat, trim: 2});
    for (const changed of [text.slice(0, -8), text + "Include: other.txt", text.replace("-2 dB", "12 dB"), "bad", "#".repeat(4097)]) {
        assert.throws(() => reopen(changed));
    }
});

// DC gain only. Treat high shelves and delays as unity and evaluate exported
// Copy expressions simultaneously. No audio engine, hardware or file writes.
function route(text, signals) {
    const channels = {};
    signals.forEach((value, i) => channels[i + 1] = value);
    for (const line of text.split("\r\n")) {
        if (!line.startsWith("Copy: ")) continue;
        const next = {};
        for (const assignment of line.slice(6).split(" ")) {
            const [dest, expression] = assignment.split("=");
            next[dest] = expression.split("+").reduce((sum, term) => {
                if (term === "0.0") return sum;
                const [, weight, source] = term.match(/^(?:(\d+\.\d+)\*)?([A-Z]+|\d+)$/);
                assert.ok(Object.hasOwn(channels, source), "Unknown channel " + source);
                return sum + Number(weight ?? 1) * channels[source];
            }, 0);
        }
        Object.assign(channels, next);
    }
    return signals.map((_, i) => channels[i + 1]);
}

for (const [mix, count] of [["stereo", 2], ["five", 6], ["seven", 8]]) {
    test(mix + " only remixes its layout and sends every channel to the correct ears", () => {
        const text = render({...flat, mix});
        const guard = "If: (inputChannelCount == " + count + ") and (outputChannelCount == " + count + ")";
        assert.ok(text.includes("Stage: post-mix\r\nChannel: all\r\n" + guard + "\r\nPreamp: -"));
        assert.ok(text.endsWith("Channel: all\r\nEndIf:\r\n"));
        assert.equal(text.match(/^Delay: 0\.\d+ ms/gm).length, count === 2 ? 1 : count / 2 - 1);
        for (let i = 0; i < count; i++) {
            const signals = Array(count).fill(0);
            signals[i] = 1;
            const [left, right, ...others] = route(text, signals);
            assert.ok(others.every(value => value === 0));
            assert.ok(left > 0 && right > 0);
            if (i === 2 || i === 3) assert.equal(left, right);
            else assert.ok(i % 2 === 0 ? left > right : right > left);
        }
        const [left, right] = route(text, Array(count).fill(1));
        const reduction = Number(text.match(/Preamp: (-\d+) dB/)[1]);
        assert.equal(left, right);
        assert.ok(left * 10 ** (reduction / 20) < 1);
    });
}

test("offline editor exports the displayed filters and reopens a selected file", async () => {
    const nodes = new Map();
    const node = () => ({
        children: [], append(...items) { this.children.push(...items); },
        setAttribute(k, v) { this[k] = String(v); }, click() {}, remove() {},
    });
    for (const [, id] of page.matchAll(/\bid="([^"]+)"/g)) nodes.set(id, node());
    const get = id => nodes.get(id);
    get("name").value = "My headset";
    get("trim").value = "0";
    get("mix").value = "off";
    let blob;
    const context = {
        document: {getElementById: get, createElement: node, body: node()},
        Blob, URL: {createObjectURL(data) { blob = data; return "blob:fake"; }}, setTimeout() {},
    };
    vm.runInNewContext(script("filters") + "\n" + script("editor"), context);
    assert.equal(get("bands").children.length, 10);
    get("presets").children[1].onclick();
    get("mix").value = "seven";
    get("mix").onchange();
    get("download").onclick();
    assert.equal(context.document.body.children[0].download, "noCUE-My headset.txt");
    assert.equal(await blob.text(), get("preview").textContent);
    assert.equal(reopen(await blob.text()).mix, "seven");
    assert.equal(reopen(await blob.text()).bands[0], curves.Bass[0]);
    get("name").value = "?";
    get("name").oninput();
    assert.ok(get("download").disabled);
    get("file").files = [blob];
    await get("file").onchange();
    assert.ok(!get("download").disabled);
    assert.equal(get("preview").textContent, await blob.text());
    get("file").files = [new Blob(["Include: other.txt"])];
    await get("file").onchange();
    assert.equal(get("preview").textContent, await blob.text());
    assert.match(get("status").textContent, /unedited/);
});
