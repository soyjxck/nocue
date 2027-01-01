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
const {render, reopen, curves, routeConfig} = vm.runInNewContext(script("filters") + "\n({render, reopen, curves, routeConfig})");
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

const spare = "Speakers (Spare USB)";
const headset = '耳机 (CORSAIR "MAX": USB)';
test("Windows route uses distinct named stereo outputs and the preview's filter settings", () => {
    for (const rate of [44100, 48000, 96000]) {
        const bands = [-12, 12, 3, -2, 1, 0.5, -0.5, 1.5, 2, -1];
        const config = JSON.parse(routeConfig({...flat, bands, trim: 2.5}, spare, headset, rate));
        const {capture, playback, samplerate, resampler, enable_rate_adjust} = config.devices;
        assert.equal(samplerate, rate);
        assert.equal(enable_rate_adjust, true);
        assert.equal(resampler.type, "AsyncSinc");
        const wasapi = {type: "Wasapi", channels: 2, format: "F32", exclusive: false};
        assert.deepEqual(capture, {...wasapi, device: spare, loopback: true});
        assert.deepEqual(playback, {...wasapi, device: headset});
        const frequencies = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
        const names = ["preamp", ...frequencies.map(hz => "eq" + hz)];
        assert.deepEqual(config.pipeline, [{type: "Filter", channels: [0, 1], names}]);
        assert.deepEqual(config.filters.preamp, {type: "Gain", parameters: {gain: -14.5}});
        frequencies.forEach((freq, i) => assert.deepEqual(config.filters["eq" + freq], {
            type: "Biquad", parameters: {type: "Peaking", freq, gain: bands[i], q: 1.4},
        }));
    }
    const bypass = JSON.parse(routeConfig(flat, spare, headset, 48000));
    assert.deepEqual(bypass.filters, {preamp: {type: "Gain", parameters: {gain: 0}}});
});

test("refuses default routes, feedback, substitutions, invalid profiles and unsupported mixes", () => {
    for (const bad of ["", "default", spare, spare.toUpperCase(), "Speakers   (Spare USB)", "Speakers (USB\n)", "X ($samplerate$)",
        "A".repeat(257) + " (USB)", "Speakers (USB)\u2028", null, ["Mic (USB)"]]) {
        assert.throws(() => routeConfig(flat, spare, bad, 48000));
    }
    for (const rate of [-1, "48000", 22050, 0, NaN]) assert.throws(() => routeConfig(flat, spare, headset, rate));
    for (const mix of ["stereo", "five", "seven"]) {
        assert.throws(() => routeConfig({...flat, mix}, spare, headset, 48000), /Keep channel layout/);
    }
    assert.throws(() => routeConfig({...flat, trim: -1}, spare, headset, 48000));
    assert.throws(() => routeConfig({...flat, bands: []}, spare, headset, 48000));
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
    assert.ok(get("save-route").disabled);
    get("spare").value = spare;
    get("headphones").value = headset;
    get("rate").value = "48000";
    get("rate").onchange();
    assert.equal(get("save-route").disabled, false);
    assert.equal(get("wav-command").textContent, '.\\nocue-eq.exe "noCUE-My headset.txt" input.wav output.wav');
    assert.equal(get("stream-command").textContent, '.\\nocue-eq.exe --stream "noCUE-My headset.txt" f32le 48000');
    assert.equal(get("route-check").textContent, '.\\camilladsp.exe --check "noCUE-My headset.yml"');
    get("save-route").onclick();
    assert.equal(context.document.body.children[0].download, "noCUE-My headset.yml");
    assert.equal(await blob.text(), get("route-preview").textContent);
    assert.equal(JSON.parse(await blob.text()).filters.eq32.parameters.gain, curves.Bass[0]);
    get("mix").value = "seven";
    get("mix").onchange();
    assert.ok(get("save-route").disabled);
    assert.equal(get("route-preview").textContent, "");
    get("download").onclick();
    assert.equal(context.document.body.children[1].download, "noCUE-My headset.txt");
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
