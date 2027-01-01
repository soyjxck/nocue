// SPDX-License-Identifier: GPL-3.0-or-later
// Run with node --test integrations/displays/edge.test.cjs. No browser or network required.
"use strict";
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {test} = require("node:test");
const {runInNewContext} = require("node:vm");

const dashboard = readFileSync(join(__dirname, "widgets.js"), "utf8")+"\n"+
  readFileSync(join(__dirname, "../../crates/app/src/integrations/dashboard.js"), "utf8");
function element() {
  const parts = new Map();
  return {
    hidden: true, style: {setProperty(k,v) { this[k]=v; }}, dataset: {}, children: [],
    querySelector(name) {
      if (!parts.has(name)) parts.set(name, element());
      return parts.get(name);
    },
    append(...children) { this.children.push(...children); },
    prepend(...children) { this.children.unshift(...children); },
    setAttribute() {}, replaceChildren(...children) { this.children=children; }
  };
}

async function fixture(saved = {}) {
  const root = element();
  const byId = name => root.querySelector(name);
  byId("tile").content = {firstElementChild: {cloneNode: element}};
  const state = {
    preset: "cooling", edge: {brightness: 30, contrast: 115, columns: "3", charts: false},
    alerts: [{message: "Hot"}], cooling: "critical", sensors: [], scenes: []
  };
  const window = {innerWidth: 2560};
  const context = {
    window, document: {getElementById: byId, createElement:element},
    localStorage:{getItem:key=>saved[key], setItem:(key,value)=>saved[key]=value},
    Option: class {constructor(name,value) { this.name=name; this.value=value; }}, AbortSignal: {timeout() {}},
    fetch: async () => ({ok: true, json: async () => state}),
    setTimeout() {}
  };
  runInNewContext(dashboard, context);
  await new Promise(resolve => setImmediate(resolve));
  return {state, window, byId, grid: byId("grid"), layout: byId("layout"), context};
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

test("Custom EDGE statistics require valid readings and keep real zeros", async () => {
  const {context} = await fixture();
  const {sources,detail} = context.edgeWidgets;
  const data = {sensors:[
    {key:"cpu.power",value:0}, {key:"gpu.power",value:87}, {key:"cpu.temperature",value:12},
    {kind:"battery",value:0}, {kind:"battery",value:-1}
  ],channels:[{name:"Case",kind:"fan",rpm:0,duty:22},{name:"Cooler",kind:"pump",rpm:2300,duty:110}]};
  const get = key => sources(data).find(w => w.key === "widget."+key);
  assert.equal(get("power").value,87);
  assert.equal(get("hottest").value,null);
  assert.equal(get("battery").value,0);
  assert.equal(get("slowest").value,0);
  assert.equal(get("duty.fan.Case").value,22);
  assert.equal(get("duty.pump.Cooler").value,null);
  data.channels.reverse();
  assert.equal(get("duty.fan.Case").value,22);
  data.channels.push({name:"Case",kind:"fan",duty:88});
  assert.equal(get("duty.fan.Case"),undefined);
  data.sensors.push({key:"gpu.temperature",value:35});
  data.sensors[0].value = NaN;
  assert.equal(get("power").value,null);
  assert.equal(get("hottest").value,35);
  assert.equal(detail("Range",[35,10],get("hottest"),true),"Min 50.0 · Max 95.0");
  assert.equal(detail("Average",[0,10],get("hottest"),false),"Avg 5.0");
  assert.equal(detail("Average",[],get("hottest"),true),"");
  assert.equal(detail("Range",[0,1],{kind:"switch"},false),"");
});

test("EDGE custom widgets, colour and statistics update in place and reset on layout changes", async () => {
  const saved = {tile0:"widget.scenes",tile1:"widget.power",tile2:"widget.devices",tile3:"widget.profile",
    "edge.widgets.v1":JSON.stringify({tone:"Warm",tiles:[{color:"invalid"},{style:"Range",color:"#2211cc"}]})};
  const {state,context,grid,byId,layout} = await fixture(saved);
  state.preset = "custom";
  state.scenes = [{active:true,name:"<script>test</script>"}];
  state.profile = "quiet";
  state.controls = {profiles:[{name:"Quiet",id:"quiet"}]};
  state.devices = [{connected:true},{connected:false}];
  state.sensors = [{key:"cpu.power",value:27},{key:"gpu.power",value:41}];
  await context.refresh();
  const [scenes,power,devices,profile] = grid.children;
  assert.equal(scenes.querySelector("strong").textContent,"<script>test</script>");
  assert.equal(scenes.querySelector("strong").style.color,"var(--accent)");
  assert.equal(devices.querySelector("strong").textContent,"1 / 2");
  assert.equal(profile.querySelector("strong").textContent,"Quiet");
  assert.equal(power.querySelector("strong").textContent,"68");
  assert.equal(power.querySelector("small").textContent,"W");
  assert.equal(power.children[0].textContent,"Min 68.0 · Max 68.0");
  assert.equal(scenes.style["--accent"],"#7ce6cc");
  assert.equal(power.style["--accent"],"#2211cc");
  assert.equal(grid.style.filter,"contrast(115%) brightness(30%) sepia(30%)");
  assert.equal(byId("alert").style.filter,undefined);
  assert.equal(byId("more").children.length,1);
  const settings = byId("more").children[0];
  const tone = settings.children[1].children[1];
  tone.value = "Monochrome";
  tone.onchange();
  assert.equal(JSON.parse(saved["edge.widgets.v1"]).tone,"Monochrome");
  assert.equal(grid.style.filter,"contrast(115%) brightness(30%) grayscale(100%)");
  state.sensors[0].value = null;
  await context.refresh();
  assert.equal(power.children[0].hidden,true);
  assert.equal(power.querySelector("strong").textContent,"—");
  layout.value="system";
  layout.onchange();
  assert.equal(settings.hidden,true);
  assert.equal(grid.style.filter,"");
  assert.equal(scenes.style["--accent"],"");
  assert.equal(scenes.querySelector("strong").style.fontSize,"");
  assert.equal(scenes.querySelector("strong").style.color,"");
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
