// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
const {test} = require("node:test");
const assert = require("node:assert/strict");
const {parse, select, matrix} = require("./report.js");
const d = {
  kind:"cooler", observedPid:null, firmware:"2.0.19", child:false, problem:false, cooling:"normal",
  coolantC:32, maxPsuC:null, keys:0, options:4,
  channels:[{kind:"fan",index:1,rpm:900,duty:50,target:null}], zones:[{shape:"ring",count:8}]
};
const input = {format:"noCUE observations 1",appVersion:"0.4.0",source:"service",devices:[d,{...d,firmware:"9.9.99"}]};
const generate = (obj=input, result="pass") => select(parse(JSON.stringify(obj)),0,"0c32","internal",[{test:"telemetry",result}]);

test("single device only, all values preserved, no implicit verification", () => {
  const r = generate();
  assert.equal(r.pid,"0C32");
  assert.deepEqual(r.device,d);
  assert(!JSON.stringify(r).includes("9.9.99"));
  assert.deepEqual(parse("\uFEFF" + JSON.stringify(r),true), r);
  assert.throws(() => parse(JSON.stringify(input),true));
  assert.throws(() => generate({...input,source:"verified"}));
  assert.throws(() => generate({...input,devices:[{...d,serial:"private"}]}));
  assert.throws(() => parse(JSON.stringify({...r,verified:true}),true));
});
test("repeated fields cannot reclassify a simulation or hide a failed result", () => {
  const text = JSON.stringify(generate());
  assert.throws(() => parse(text.replace('"source":','"source":"simulation","source":'),true));
  assert.throws(() => parse(text.replace('"result":','"re\\u0073ult":"fail","result":'),true));
  const list = JSON.stringify(input);
  assert.throws(() => parse(list.replace('"rpm":','"rpm":0,"rpm":')));
});
test("the report byte limit also applies when pasting into the selection list", () => {
  const text = JSON.stringify(generate());
  assert.deepEqual(parse(text.padEnd(65536)),generate());
  assert.throws(() => parse(text.padEnd(65537)));
  assert.throws(() => parse("\uFEFF" + text.padEnd(65534),true));
});
test("bad versions, injected fields and oversized or ambiguous layouts fail", () => {
  for (const firmware of ["3.8","3.08","3.29","2.0","255.255"]) {
    assert.equal(generate({...input,devices:[{...d,firmware}]}).device.firmware, firmware);
  }
  for (const changes of [
    {firmware:"0.00"},{firmware:"3.08 PRIVATE"},{firmware:"USB 3.08"},{firmware:"256.1"},{firmware:"1.000"},
    {observedPid:"1BAC"},{coolantC:500},{coolantC:"12"},{kind:"wibble"},
    {keys:-1},{firmware:"01.2.3"},{firmware:"0.0.0"},{firmware:"1.2.65536"},
    {channels:[d.channels[0],d.channels[0]]},{channels:[{...d.channels[0],duty:101}]},
    {zones:[{shape:"dot",count:1,location:"hidden"}]},{zones:Array(513).fill(d.zones[0])}
  ]) assert.throws(() => generate({...input,devices:[{...d,...changes}]}));
  assert.throws(() => parse(" ".repeat(1048577)));
  assert.throws(() => select(input,0,"FFFF","usb",[]));
  assert.throws(() => select(input,0,"0C32","usb",[]));
  assert.throws(() => select(input,0,"0C32","usb",[{test:"keys",result:"pass"},{test:"keys",result:"fail"}]));
});
test("collector keeps contradictory reports and separates versions, links and simulations", () => {
  const r = generate();
  const rows = matrix([r,generate(),generate(input,"fail"),generate({...input,source:"simulation"}),
    {...r,connection:"usb"},{...r,appVersion:"0.4.1"},{...r,device:{...d,firmware:null}}]);
  assert.equal(rows.length,5);
  const conflict = rows.find(row=>row.fail);
  assert.equal(conflict.pass,1);
  assert.equal(conflict.group[4],"service");
  assert.equal(rows.find(row => row.group[4] === "simulation").fail,0);
});

// Exercise the local page handlers without a browser, clipboard or download.
function page() {
  const fs = require("node:fs");
  const read = name => fs.readFileSync(require("node:path").join(__dirname,name),"utf8");
  const fields = new Map();
  class Element {
    constructor() { this.children = []; this.value = ""; this.selectedIndex = 0; }
    set id(value) { fields.set(value, this); }
    set textContent(value) { this.text = value; this.children = []; this.selectedIndex = 0; }
    get textContent() { return this.text || ""; }
    add(option) { this.children.push(option); }
    append(...items) { this.children.push(...items); }
    replaceChildren(...items) { this.children = items; }
    focus() {}
  }
  for (const [,id] of read("index.html").matchAll(/\bid="([^"]+)"/g)) fields.set(id,new Element());
  const get = id => { assert(fields.has(id),id); return fields.get(id); };
  const context = require("node:vm").createContext({
    TextEncoder,
    document:{getElementById:get,createElement:()=>new Element()},
    Option:class { constructor(text,value) { this.value = value; this.text = text; } }
  });
  for (const [, name] of read("index.html").matchAll(/<script defer src="([^"]+)"/g)) {
    require("node:vm").runInContext(read(name),context);
  }
  return get;
}
test("switching devices clears checks, invalid edits invalidate the preview, and samples retain their label", () => {
  const get = page();
  get("example").onclick();
  assert.equal(parse(get("preview").textContent,true).source,"simulation");
  get("input").value = JSON.stringify(input);
  get("input").oninput();
  assert(get("save").disabled);
  get("load").onclick();
  get("connection").value = "internal";
  get("pid").value = "0C32";
  get("check-detection").value = "pass";
  get("checks").oninput();
  assert.equal(parse(get("preview").textContent,true).device.firmware,"2.0.19");
  get("device").selectedIndex = 1;
  get("device").onchange();
  assert.equal(get("check-detection").value,"");
  assert.equal(get("preview").textContent,"");
  assert(get("save").disabled);
  get("clear").onclick();
  assert(get("editor").hidden);
});
test("a late read cannot replace a newer selection and failed comparisons clear the old table",async () => {
  const get = page();
  let resolve;
  get("file").files = [{size:100,text:()=>new Promise(done=>{ resolve = done; })}];
  const old = get("file").onchange();
  get("example").onclick();
  resolve(JSON.stringify(generate()));
  await old;
  assert.equal(parse(get("preview").textContent,true).source,"simulation");
  const compare = async value => {
    get("files").files = [{size:100,text:async () => JSON.stringify(value)}];
    await get("files").onchange();
  };
  await compare(generate());
  assert.equal(get("results").children.length,1);
  await compare(input);
  assert.equal(get("results").children.length,0);
  assert(get("table").hidden);
});
