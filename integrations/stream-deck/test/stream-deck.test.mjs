// SPDX-License-Identifier: GPL-3.0-or-later
import test from "node:test";
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { Readable } from "node:stream";
import { setImmediate as settle } from "node:timers/promises";
import { readFileSync } from "node:fs";
import { readState, applyChange } from "../io.github.soyjxck.nocue.sdPlugin/api.mjs";
import { connect } from "../io.github.soyjxck.nocue.sdPlugin/deck.mjs";
import { describe, keyImage } from "../io.github.soyjxck.nocue.sdPlugin/keys.mjs";

const plugin = new URL("../io.github.soyjxck.nocue.sdPlugin/", import.meta.url);
const manifest = JSON.parse(readFileSync(new URL("manifest.json", plugin)));
const state = {
  sensors: [
    { key: "cpu.temperature", name: "CPU", kind: "temperature", value: 45.5 },
    { key: "sensor-cedc112334abcdef", name: "Fan", kind: "speed", value: 0 },
  ],
  scenes: [{ id: "café", name: "Coffee", active: true }],
  profile: "max",
  controls: {
    profiles: [{ id: "quiet", name: "Quiet" }, { id: "max", name: "Max" }],
    effects: [{ id: "colorWave", name: "Colour wave" }, { id: "static", name: "Static" }],
    lights: true, brightness: 64, effect: "static", profile: "quiet",
  },
};

test("manifest, entry points, icons and key defaults are packaged together", () => {
  assert.ok(plugin.href.endsWith("/" + manifest.UUID + ".sdPlugin/"));
  assert.equal(manifest.Nodejs.Version, "24");
  assert.equal(manifest.Software.MinimumVersion, "7.1");
  const file = name => readFileSync(new URL(name, plugin));
  for (const path of [manifest.CodePath, manifest.PropertyInspectorPath, "ui/inspector.css", "ui/inspector.js", "LICENSE"]) {
    assert.ok(file(path).length > 0);
  }
  const png = file(manifest.Icon + ".png");
  const high = file(manifest.Icon + "@2x.png");
  assert.equal(png.readUInt32BE(16), 256);
  assert.equal(png.readUInt32BE(20), 256);
  assert.equal(high.readUInt32BE(16), 512);
  assert.equal(high.readUInt32BE(20), 512);
  assert.match(file(manifest.CategoryIcon + ".svg").toString(), /viewBox=/);
  assert.deepEqual(manifest.Actions.map(a => a.UUID), ["sensor", "scene", "profile", "lighting"].map(k => manifest.UUID + "." + k));
  for (const action of manifest.Actions) {
    assert.deepEqual(action.Controllers, ["Keypad"]);
    assert.equal(action.States[0].ShowTitle, false);
    for (const path of [action.Icon, action.States[0].Image]) assert.match(file(path + ".svg").toString(), /viewBox=/);
  }
});

// All HTTP and Stream Deck traffic stays in memory. Never bind or dial a port.
function httpReply(content, statusCode = 200, type = "application/json") {
  const calls = [];
  function send(options, respond) {
    const req = new EventEmitter();
    req.end = body => {
      calls.push({ ...options, body });
      const bytes = Buffer.from(content);
      const res = Readable.from([bytes.subarray(0, 4), bytes.subarray(4)]);
      res.statusCode = statusCode;
      res.headers = { "content-type": type };
      respond(res);
    };
    return req;
  }
  return { send, calls };
}

test("GET and UTF-8 JSON writes match the fixed loopback API", async () => {
  const get = httpReply(JSON.stringify(state));
  assert.deepEqual(await readState(get.send), state);
  const [request] = get.calls;
  assert.equal(request.method, "GET");
  assert.equal(request.path, "/api/state");
  assert.equal(request.body, undefined);
  assert.deepEqual(request.headers, {});
  const post = httpReply('{"ok":true}');
  for (const command of [{ id: "café" }, { id: null }, { lights: false }, { brightness: 0 }, { effect: "colorWave" }, { profile: "max" }]) {
    await applyChange(command, post.send);
    const call = post.calls.at(-1);
    const endpoint = "id" in command ? "scene" : "control";
    assert.equal(call.method, "POST");
    assert.equal(call.path, "/api/" + endpoint);
    assert.deepEqual(call.headers, {
      "Content-Type": "application/json", "Content-Length": Buffer.byteLength(JSON.stringify(command)),
      Origin: "http://127.0.0.1:6744", "X-noCUE": endpoint,
    });
    assert.deepEqual(JSON.parse(call.body), command);
  }
  for (const call of [...post.calls, request]) {
    assert.equal(call.host, "127.0.0.1");
    assert.equal(call.port, 6744);
    assert.equal(call.agent, false);
    assert.ok(call.signal instanceof AbortSignal);
  }
  await assert.rejects(applyChange({ id: "é".repeat(253) }, post.send), /too large/);
  assert.equal(post.calls.length, 6);
});

test("reject stale snapshots, redirects, invalid or unbounded data and unconfirmed writes", async () => {
  for (const reply of [
    httpReply("{}", 503), httpReply("{}", 302), httpReply("{"), httpReply("{}"),
    httpReply(JSON.stringify({ ...state, sensors: [null] })),
    httpReply(JSON.stringify({ ...state, sensors: [{ ...state.sensors[0], kind: {} }] })),
    httpReply(JSON.stringify({ ...state, scenes: [{ ...state.scenes[0], active: "false" }] })),
    httpReply(JSON.stringify(state), 200, "text/html"), httpReply(" ".repeat(2097153)),
  ]) await assert.rejects(readState(reply.send));
  for (const reply of [httpReply("{}", 409), httpReply('{"ok":false}')]) {
    await assert.rejects(applyChange({ lights: true }, reply.send));
    assert.equal(reply.calls.length, 1);
  }
  const partial = { ...state, controls: null };
  assert.deepEqual(await readState(httpReply(JSON.stringify(partial)).send), partial);
  assert.equal(describe("scene", { mode: "clear" }, partial).change, undefined);
});

test("a stalled API request has a finite deadline and is never replayed", async t => {
  const deadlines = [];
  t.mock.method(AbortSignal, "timeout", ms => {
    deadlines.push(ms);
    const controller = new AbortController();
    queueMicrotask(() => controller.abort(new Error("Timed out")));
    return controller.signal;
  });
  function stall({ signal }) {
    const req = new EventEmitter();
    req.end = () => signal.addEventListener("abort", () => req.emit("error", signal.reason));
    return req;
  }
  await assert.rejects(readState(stall), /Timed out/);
  await assert.rejects(applyChange({ lights: true }, stall), /Timed out/);
  assert.deepEqual(deadlines, [2000, 4000]);
});

test("readings preserve zero and units, and never substitute another sensor", () => {
  const [cpu, fan] = state.sensors;
  const reading = (sensor, unit) => describe("sensor", { sensor: sensor.key, unit }, { sensors: [sensor] });
  assert.deepEqual(reading(cpu, "F"), { title: "CPU", value: "113.9", detail: "°F" });
  assert.equal(reading(cpu).detail, "°C");
  assert.deepEqual(reading(fan), { title: "Fan", value: "0", detail: "RPM" });
  for (const [kind, detail, value] of [
    ["voltage", "V", "1.00"], ["current", "A", "1.00"], ["power", "W", "1"], ["clock", "MHz", "1"],
    ["load", "%", "1"], ["battery", "%", "1"], ["switch", "Switch", "On"],
  ]) assert.deepEqual(reading({ ...fan, kind, value: 1 }), { title: "Fan", value, detail });
  for (const value of [null, NaN, Infinity, "0"]) assert.equal(reading({ ...fan, value }).value, "—");
  assert.equal(describe("sensor", { sensor: fan.key }, { sensors: [cpu] }).detail, "Missing");
  assert.equal(describe("sensor", { sensor: cpu.key }, null).value, "Offline");
  const svg = decode(keyImage("sensor", reading({ ...cpu, name: "<b>&" })));
  assert.match(svg, /&lt;b&gt;&amp;/);
  assert.doesNotMatch(svg, /<b>/);
});

test("configured commands use one current ID or an exact typed value", () => {
  function change(kind, settings) { return describe(kind, settings, state).change; }
  assert.deepEqual(change("scene", { mode: "select", scene: "café" }), { id: "café" });
  assert.deepEqual(change("scene", { mode: "clear" }), { id: null });
  assert.deepEqual(change("profile", { profile: "quiet" }), { profile: "quiet" });
  assert.equal(describe("profile", { profile: "quiet" }, state).detail, "Base");
  assert.equal(describe("profile", { profile: "max" }, state).detail, "Running");
  assert.deepEqual(change("lighting", { mode: "effect", effect: "colorWave" }), { effect: "colorWave" });
  for (const mode of ["on", "off", "toggle"]) assert.deepEqual(change("lighting", { mode }), { lights: mode === "on" });
  for (const brightness of [0, 100]) assert.deepEqual(change("lighting", { mode: "brightness", brightness }), { brightness });
  for (const brightness of [null, "40", 5.5, -1, 101, NaN]) assert.equal(change("lighting", { mode: "brightness", brightness }), undefined);
  for (const kind of ["sensor", "scene", "profile", "lighting"]) assert.equal(change(kind, {}), undefined);
  assert.equal(change("scene", { mode: "select", scene: "old" }), undefined);
  assert.equal(change("profile", { profile: "old" }), undefined);
  assert.equal(change("lighting", { mode: "effect", effect: "old" }), undefined);
});

function decode(data) {
  assert.ok(data.startsWith("data:image/svg+xml;base64,"));
  return Buffer.from(data.split(",")[1], "base64").toString();
}

const args = ["-info", "{}", "-port", "12345", "-pluginUUID", "registration", "-registerEvent", "registerPlugin"];
class Socket {
  static OPEN = 1;
  sent = [];
  readyState = 1;
  constructor(url) { this.url = url; }
  send(text) { this.sent.push(JSON.parse(text)); }
  emit(event, kind, context, settings, device = "deck") {
    return this.onmessage({ data: JSON.stringify({
      event, action: manifest.UUID + "." + kind, context, device,
      payload: event === "sendToPlugin" ? { request: "choices" } : { settings },
    }) });
  }
  last(event, context) { return this.sent.findLast(x => x.event === event && x.context === context); }
  image(id) { return decode(this.last("setImage", id).payload.image); }
}

function session(read, write) {
  const clock = {
    clearTimeout() { this.tick = undefined; },
    setTimeout(task, interval) { assert.equal(interval, 1000); this.tick = task; },
  };
  const socket = connect(args, Socket, read, write ?? (async () => assert.fail("Unexpected write")), clock);
  socket.onopen();
  return { socket, clock };
}

test("register, share a poll, refresh settings and stop when hidden", async () => {
  let reads = 0;
  const { socket, clock } = session(async () => { reads++; return state; });
  assert.equal(socket.url, "ws://127.0.0.1:12345");
  assert.deepEqual(socket.sent, [{ event: "registerPlugin", uuid: "registration" }]);
  assert.throws(() => connect(["-port", "0"], Socket));
  socket.emit("willAppear", "sensor", "a", { sensor: "cpu.temperature" });
  socket.emit("willAppear", "profile", "b", { profile: "quiet" });
  socket.emit("sendToPlugin", "sensor", "a");
  await settle();
  assert.equal(reads, 1);
  assert.match(socket.image("a"), />45.5</);
  assert.match(socket.image("b"), />Base</);
  const choices = socket.last("sendToPropertyInspector", "a").payload;
  assert.deepEqual(choices.items[0], { id: "cpu.temperature", name: "CPU" });
  const count = socket.sent.length;
  await clock.tick();
  assert.equal(reads, 2);
  assert.equal(socket.sent.length, count);
  socket.emit("didReceiveSettings", "sensor", "a", { sensor: state.sensors[1].key, label: "Radiator" });
  assert.match(socket.image("a"), />Radiator</);
  assert.match(socket.image("a"), />0</);
  await socket.emit("keyDown", "sensor", "a");
  assert.equal(reads, 3);
  socket.emit("propertyInspectorDidDisappear", "sensor", "a");
  socket.emit("willDisappear", "sensor", "a");
  assert.ok(clock.tick);
  socket.emit("deviceDidDisconnect");
  assert.equal(clock.tick, undefined);
});

test("an offline press is discarded and readings automatically return", async () => {
  let offline = false;
  const writes = [];
  const { socket, clock } = session(async () => {
    if (offline) throw new Error("503");
    return state;
  }, async change => writes.push(change));
  socket.emit("willAppear", "lighting", "x", { mode: "toggle" });
  await settle();
  offline = true;
  await clock.tick();
  assert.match(socket.image("x"), />Offline</);
  await socket.emit("keyDown", "lighting", "x");
  assert.ok(socket.last("showAlert", "x"));
  offline = false;
  await clock.tick();
  assert.match(socket.image("x"), />Now on</);
  assert.deepEqual(writes, []);
  socket.onclose();
  assert.equal(clock.tick, undefined);
});

test("toggle rechecks state and rejects overlapping writes or a failed acknowledgement", async () => {
  const writes = [];
  let lights = true;
  const wait = Promise.withResolvers();
  const { socket } = session(async () => ({ ...state, controls: { ...state.controls, lights } }), async change => {
    writes.push(change);
    if (writes.length === 1) await wait.promise;
    else throw new Error("409");
  });
  socket.emit("willAppear", "lighting", "x", { mode: "toggle" });
  await settle();
  lights = false;
  const first = socket.emit("keyDown", "lighting", "x");
  await settle();
  await socket.emit("keyDown", "lighting", "x");
  assert.ok(socket.last("showAlert", "x"));
  wait.resolve();
  await first;
  await settle();
  assert.deepEqual(writes, [{ lights: true }]);
  assert.ok(socket.last("showOk", "x"));
  await socket.emit("keyDown", "lighting", "x");
  await settle();
  assert.equal(writes.length, 2);
  assert.equal(socket.sent.filter(m => m.event === "showOk").length, 1);
  assert.equal(socket.sent.filter(m => m.event === "showAlert").length, 2);
});

test("a removed scene or a key edited, hidden or disconnected mid-read cannot trigger a change", async () => {
  for (const event of ["removed", "didReceiveSettings", "willDisappear", "close"]) {
    let now = state;
    const writes = [];
    const { socket } = session(async () => now, async change => writes.push(change));
    socket.emit("willAppear", "scene", "s", { mode: "select", scene: "café" });
    await settle();
    if (event === "removed") now = { ...state, scenes: [] };
    const press = socket.emit("keyDown", "scene", "s");
    if (event === "close") socket.onclose();
    else if (event !== "removed") socket.emit(event, "scene", "s", { mode: "clear" });
    await press;
    await settle();
    assert.deepEqual(writes, []);
  }
});
