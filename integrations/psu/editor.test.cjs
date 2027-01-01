// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const {test} = require("node:test");
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {runInNewContext} = require("node:vm");
const fan = require("../fan-control/profile.js");
const {openProfile} = require("./simulation.js");

const source = file => readFileSync(join(__dirname, file), "utf8");
const html = source("index.html");

class Element {
  children = [];
  listeners = {};
  value = "";
  get valueAsNumber() { return this.value === "" ? NaN : Number(this.value); }
  get lastElementChild() { return this.children.at(-1); }
  append(child) { child.parent = this; this.children.push(child); }
  prepend(child) { child.parent = this; this.children.unshift(child); }
  remove() { this.parent.children.splice(this.parent.children.indexOf(this), 1); }
  replaceChildren() { this.children = []; }
  setAttribute(name, value) { this[name] = value; }
  addEventListener(name, listener) { this.listeners[name] = listener; }
  click() { if (!this.disabled) return this.listeners.click?.(); }
  input(value) { this.value = String(value); this.listeners.input({target: this}); }
  select() { this.selected = true; }
  focus() { this.focused = true; }
}

function editor() {
  const nodes = {};
  for (const [, id] of html.matchAll(/\bid="([^"]+)"/g)) {
    assert.ok(!nodes[id], "Duplicate ID " + id);
    nodes[id] = new Element();
  }
  const get = id => {
    assert.ok(nodes[id], "Unknown element " + id);
    return nodes[id];
  };
  const downloads = [];
  let blob;
  const document = {
    getElementById: get,
    createElementNS: () => new Element(),
    createElement(name) {
      const node = new Element();
      if (name === "a") node.click = () => downloads.push({name: node.download, blob});
      return node;
    }
  };
  const context = {
    document, Blob, navigator: {}, setTimeout() {},
    URL: {createObjectURL(data) { blob = data; return "blob:demo"; }}
  };
  for (const [, file] of html.matchAll(/<script src="([^"]+)" defer>/g)) runInNewContext(source(file), context);
  const load = (file, id = "file") => {
    get(id).files = [file];
    return get(id).listeners.change({target: get(id)});
  };
  return {get, load, downloads};
}

test("Page references only local files and has no network permission", () => {
  assert.match(html, /default-src 'none'/);
  assert.doesNotMatch(html, /connect-src|https?:|on(click|input|error)=/i);
  for (const [, path] of html.matchAll(/(?:src|href)="([^"]+)"/g)) assert.ok(source(path).length > 0, path);
  const ids = new Set(Array.from(html.matchAll(/\bid="([^"]+)"/g), m => m[1]));
  for (const [, id] of html.matchAll(/(?:for|aria-labelledby|aria-describedby)="([^"]+)"/g))
    assert.ok(ids.has(id), "Missing label or control " + id);
});

test("Editing points, adding, removing, invalidating and clearing always update the preview and exports", async () => {
  const {get, downloads, load} = editor();
  assert.equal(get("hot").textContent, "40 °C");
  assert.equal(get("target").textContent, "60%");
  assert.equal(get("case-target").textContent, "60%");
  assert.equal(get("start").disabled, true);
  assert.equal(get("plot").children.filter(node => node.points).length, 2);
  get("fault").input("critical");
  assert.equal(get("case-target").textContent, "100%");
  assert.equal(get("target").textContent, "60%");
  const marker = name => get("plot").children.find(node => node.class === name);
  assert.ok(marker("demand").cy < marker("current").cy);
  get("fault").input("none");
  get("air-slider").input(48.25);
  assert.equal(get("target").textContent, "77%");
  get("points").children[1].children[1].input(20);
  assert.ok(get("curve-error").textContent);
  assert.equal(get("target").textContent, "—");
  for (const id of ["save", "add", "copy", "export"]) assert.equal(get(id).disabled, true);
  get("points").children[1].children[1].input(45);
  assert.equal(get("curve-error").textContent, "");
  get("text").input("1:30,2:100");
  for (let i = 0; i < 6; i++) get("add").click();
  assert.equal(get("points").children.length, 8);
  assert.equal(get("add").disabled, true);
  get("points").children[7].children[3].click();
  assert.equal(get("points").children.length, 7);
  assert.equal(get("points").children.at(-1).children[2].readOnly, true);
  await get("copy").click();
  assert.equal(get("text").selected, true, "selectable fallback when clipboard access is unavailable");
  const edited = get("text").value;
  get("save").click();
  assert.equal(downloads[0].name, "noCUE-PSU.json");
  assert.equal(openProfile(await downloads[0].blob.text()).text, edited);
  get("text").input("");
  assert.equal(get("export").disabled, true);
  assert.equal(get("target").textContent, "—");
  get("save").click();
  assert.deepEqual(openProfile(await downloads[1].blob.text()), {text: ""});
  await load(downloads[0].blob);
  assert.equal(get("text").value, edited);
});

test("One click starts read-only. Polls retain increases, stop on faults and never reactivate on recovery", () => {
  const {get} = editor();
  const input = (id, value) => get(id).input(value);
  input("mode", "manual");
  get("start").click();
  assert.equal(get("tracking").textContent, "Tracking");
  assert.equal(get("fixed").valueAsNumber, 50);
  assert.equal(get("next").textContent, "60%");
  get("step").click();
  assert.equal(get("fixed").valueAsNumber, 60);
  input("vrm", 25);
  get("step").click();
  assert.equal(get("target").textContent, "48%");
  assert.equal(get("fixed").valueAsNumber, 60);
  input("fault", "vrm");
  assert.equal(get("target").textContent, "—");
  assert.equal(get("case-target").textContent, "100%");
  get("step").click();
  assert.equal(get("tracking").textContent, "Off");
  input("fault", "none");
  input("air", 60);
  assert.equal(get("tracking").textContent, "Off");
  get("start").click();
  get("step").click();
  assert.equal(get("fixed").valueAsNumber, 100);
  assert.equal(get("tracking").textContent, "Off");
  get("reset").click();
  input("mode", "manual");
  get("start").click();
  input("fault", "readback");
  get("step").click();
  assert.equal(get("fixed").value, "");
  assert.equal(get("start").disabled, true);
  assert.match(get("history").children[0].textContent, /unconfirmed/);
  input("model", "AXi");
  assert.equal(get("mode").disabled, true);
  assert.equal(get("start").disabled, true);
});

test("Late file reads cannot replace a newer profile, edits or import status", async () => {
  const {get, load} = editor();
  const previous = JSON.stringify({...fan.defaults, holdSeconds: 10});
  let complete;
  const slowRead = () => load({size: previous.length, text: () => new Promise(resolve => { complete = resolve; })});
  const pending = slowRead();
  get("text").input("13:45,42:100");
  complete(previous);
  await pending;
  assert.equal(get("text").value, "13:45,42:100");
  assert.match(get("base").textContent, /Built-in/);
  const superseded = slowRead();
  await load(new Blob([JSON.stringify({...fan.defaults, holdSeconds: 19})]), "base-file");
  complete(previous);
  await superseded;
  assert.match(get("base").textContent, /19 s/);
  assert.equal(get("text").value, "13:45,42:100");
  const failed = slowRead();
  await load(new Blob([previous]));
  complete("invalid");
  await failed;
  assert.match(get("file-status").textContent, /Opened/);
});

test("Imported profiles, edits, invalid files and second checks do not restore boost permission", async () => {
  const {get, load, downloads} = editor();
  const profile = structuredClone(fan.defaults);
  profile.coolant[1].percent = 60;
  profile.holdSeconds = 17;
  profile.fanFloor = 37;
  get("mode").input("manual");
  get("start").click();
  get("recheck").checked = true;
  get("recheck").listeners.input();
  assert.equal(get("next").textContent, "50%");
  get("text").input("bad");
  assert.equal(get("tracking").textContent, "Off");
  assert.equal(get("start").disabled, true);
  get("example").click();
  get("start").click();
  await load(new Blob([JSON.stringify(profile)]));
  assert.equal(get("tracking").textContent, "Off");
  assert.equal(get("text").value, "32:35,45:50,58:75,70:100");
  get("text").input("12:40,42:70,84:100");
  profile.holdSeconds = 21;
  await load(new Blob([JSON.stringify(profile)]), "base-file");
  assert.equal(get("text").value, "12:40,42:70,84:100");
  assert.match(get("base").textContent, /21 s/);
  get("export").click();
  assert.equal(downloads[0].name, "FanControl.NoCue.json");
  const saved = fan.parse(await downloads[0].blob.text());
  assert.deepEqual({...saved, psu: profile.psu}, profile);
  assert.equal(saved.psu.length, 4);
  assert.ok(saved.psu.at(-1).c <= 70);
  get("start").click();
  assert.equal(get("tracking").textContent, "Tracking");
  for (const data of ["x".repeat(4097), "{", '{"psu.fanAction":{"choice":"keep"}}']) {
    await load(new Blob([data]));
    assert.match(get("file-status").textContent, /Could not open/);
    assert.equal(get("tracking").textContent, "Off");
    assert.equal(get("text").value, "12:40,42:70,84:100");
  }
});
