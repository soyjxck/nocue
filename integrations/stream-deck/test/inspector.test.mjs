// SPDX-License-Identifier: GPL-3.0-or-later
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const ui = new URL("../io.github.soyjxck.nocue.sdPlugin/ui/", import.meta.url);
const html = readFileSync(new URL("inspector.html", ui), "utf8");
const js = readFileSync(new URL("inspector.js", ui), "utf8");

function inspect(kind, settings = {}) {
  const fields = {};
  for (const [, id] of html.matchAll(/id="(\w+)"/g)) {
    fields[id] = { value: "", replaceChildren(...options) { this.options = options; } };
  }
  const window = {};
  const sent = [];
  let socket;
  class MockSocket {
    static OPEN = 1;
    readyState = 1;
    constructor(url) { socket = this; assert.equal(url, "ws://127.0.0.1:12345"); }
    send(data) { sent.push(JSON.parse(data)); }
  }
  runInNewContext(js, {
    window, WebSocket: MockSocket, document: { getElementById: id => fields[id] },
    Option: class { constructor(text, value) { this.text = text; this.value = value; } },
  });
  const action = "io.github.soyjxck.nocue." + kind;
  const context = "key-instance";
  const info = JSON.stringify({ action, context, payload: { settings } });
  window.connectElgatoStreamDeckSocket("12345", "ui-id", "registerPropertyInspector", "{}", info);
  socket.onopen();
  assert.deepEqual(sent, [
    { event: "registerPropertyInspector", uuid: "ui-id" },
    { event: "sendToPlugin", action, context, payload: { request: "choices" } },
  ]);
  function update(items, online = true) {
    socket.onmessage({ data: JSON.stringify({
      event: "sendToPropertyInspector", action, context, payload: { items, online, configured: true },
    }) });
  }
  return { fields, sent, update, socket };
}

test("the inspector keeps an offline choice and disambiguates duplicate names by ID", () => {
  const { fields, sent, update, socket } = inspect("sensor", { sensor: "sensor-a", unit: "F" });
  update([], false);
  assert.equal(fields.choice.value, "sensor-a");
  assert.match(fields.status.textContent, /Dashboard and API/);
  assert.equal(fields.choice.disabled, true);
  update([{ name: "Fan", id: "sensor-a" }, { name: "Fan", id: "sensor-b" }]);
  assert.equal(fields.choice.disabled, false);
  assert.equal(fields.unit.value, "F");
  assert.match(fields.choice.options[2].text, /sensor-b/);
  assert.equal(sent.length, 2);
  fields.choice.value = "sensor-b";
  fields.choice.onchange();
  assert.deepEqual(sent.at(-1), {
    event: "setSettings", action: "io.github.soyjxck.nocue.sensor", context: "key-instance",
    payload: { sensor: "sensor-b", unit: "F", label: "" },
  });
  socket.onclose();
  assert.equal(fields.settings.disabled, true);
});

test("scene selection and manual clearing use distinct modes", () => {
  const { fields, sent, update } = inspect("scene");
  update([{ name: "Work", id: "work" }]);
  fields.choice.value = "work";
  fields.choice.onchange();
  assert.deepEqual(sent.at(-1).payload, { scene: "work", mode: "select", label: "" });
  fields.mode.value = "clear";
  fields.mode.onchange();
  assert.equal(sent.at(-1).payload.mode, "clear");
  assert.equal(fields.choiceRow.hidden, true);
});

test("the lighting inspector saves numeric zero and disarms invalid brightness", () => {
  const { fields, sent, update } = inspect("lighting");
  update([{ name: "Static", id: "static" }]);
  fields.mode.value = "effect";
  fields.mode.onchange();
  fields.choice.value = "static";
  fields.choice.onchange();
  assert.equal(sent.at(-1).payload.effect, "static");
  fields.mode.value = "brightness";
  fields.brightness.validity = { valid: true };
  fields.brightness.valueAsNumber = 0;
  fields.mode.onchange();
  assert.equal(sent.at(-1).payload.brightness, 0);
  fields.brightness.validity.valid = false;
  fields.brightness.oninput();
  assert.equal(sent.at(-1).payload.brightness, null);
  assert.match(fields.status.textContent, /whole number/);
});
