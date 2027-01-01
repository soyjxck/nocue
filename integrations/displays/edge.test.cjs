// SPDX-License-Identifier: GPL-3.0-or-later
// Run with node --test integrations/displays/edge.test.cjs. No browser or network required.
"use strict";
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {test} = require("node:test");
const {runInNewContext} = require("node:vm");

const dashboard = readFileSync(join(__dirname, "../../crates/app/src/integrations/dashboard.js"), "utf8");
function element() {
  const parts = new Map();
  return {
    hidden: true, style: {}, dataset: {}, children: [],
    querySelector(name) {
      if (!parts.has(name)) parts.set(name, element());
      return parts.get(name);
    },
    append(child) { this.children.push(child); },
    setAttribute() {}, replaceChildren() {}
  };
}

async function fixture() {
  const root = element();
  const byId = name => root.querySelector(name);
  byId("tile").content = {firstElementChild: {cloneNode: element}};
  const state = {
    preset: "cooling", edge: {brightness: 30, contrast: 115, columns: "3", charts: false},
    alerts: [{message: "Hot"}], cooling: "critical", sensors: [], scenes: []
  };
  const window = {innerWidth: 2560};
  const context = {
    window, document: {getElementById: byId},
    Option: class {}, AbortSignal: {timeout() {}},
    fetch: async () => ({ok: true, json: async () => state}),
    setTimeout() {}
  };
  runInNewContext(dashboard, context);
  await new Promise(resolve => setImmediate(resolve));
  return {state, window, byId, grid: byId("grid"), layout: byId("layout")};
}

test("Following EDGE affects only the grid and resets when the user selects a layout", async () => {
  const {byId, grid, layout} = await fixture();
  assert.equal(grid.children.length, 6);
  assert.equal(grid.style.filter, "contrast(115%) brightness(30%)");
  assert.equal(grid.style.gridTemplateColumns, "repeat(3,minmax(0,1fr))");
  assert.equal(byId("alert").textContent, "Hot");
  assert.equal(byId("alert").style.filter, undefined);
  assert.equal(byId("controls").style.filter, undefined);
  assert.ok(grid.children.every(tile => tile.querySelector("svg").style.display === "none"));
  layout.value = "performance";
  layout.onchange();
  assert.equal(grid.style.filter, "");
  assert.equal(grid.style.gridTemplateColumns, "");
  for (const tile of grid.children) {
    assert.equal(tile.style.minHeight, "");
    assert.equal(tile.querySelector("strong").style.fontSize, "");
    assert.equal(tile.querySelector("svg").style.display, "");
  }
});

test("EDGE layout changes, smaller windows and unplugging restore the responsive grid", async () => {
  const {state, window, grid, layout} = await fixture();
  for (const count of ["2", "6"]) {
    state.edge.columns = count;
    layout.onchange();
    assert.equal(grid.style.gridTemplateColumns, "repeat(" + count + ",minmax(0,1fr))");
  }
  window.innerWidth = 420;
  layout.onchange();
  assert.equal(grid.style.gridTemplateColumns, "");
  state.preset = null;
  layout.onchange();
  assert.equal(grid.style.filter, "");
  assert.ok(grid.children.every(tile => tile.querySelector("svg").style.display === ""));
});
