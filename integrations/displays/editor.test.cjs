// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {test} = require("node:test");
const {runInNewContext} = require("node:vm");
require("./profiles.js");
const n = globalThis.nexusProfiles;
const sample = "N1|Workstation|#090f1a|2n,#4be2ce,cpu.temp,CPU|2n,#bfa0ff,gpu.temp,GPU|1n,#65bfff,time,|";
const desk = {name:"Workstation",tiles:[
  {type:"sensor",source:"cpu",label:"CPU",width:2},
  {type:"sensor",source:"gpu",label:"GPU",width:2},
  {type:"clock",label:"",width:1}
]};

test("OpenLinkHub screens, standalone and in a device profile, produce the code consumed by the Rust tests", () => {
  assert.equal(n.code(n.example()),sample);
  for (const profile of [desk,{LCDMode:"custom-123",screens:{"custom-123":desk}}]) {
    const {catalog,omitted} = n.read(JSON.stringify(profile));
    assert.deepEqual(omitted,[]);
    assert.equal(n.code(catalog[0].page),sample);
    assert.deepEqual(n.parse(sample),catalog[0].page);
  }
  const page = {name:"Lab/desk|~",background:"#102030",tiles:[
    {...n.part("temp",0,2,"Flow, in"),source:"block/water",style:"g",color:"#0011ff"},
    {...n.part("time"),style:"l",color:"#de1234"}
  ]};
  const code = n.code(page);
  assert.equal(code,"N1|Lab~2desk~1~0|#102030|2g,#0011ff,temp@block~2water,Flow~3 in|1l,#de1234,time,|");
  assert.deepEqual(n.parse(code),page);
  for (const kind of n.widgets.keys()) {
    const tile = n.part(kind);
    if (n.custom.has(kind)) tile.source="device@port/reading";
    const page = {...n.example(),tiles:[tile]};
    assert.deepEqual(n.parse(n.code(page)),page);
  }
});

test("Import drops actions, paths and unmapped sources and reports unsupported screens", () => {
  const doc = {screens:{
    fail:{name:"Wrong width",tiles:[{type:"clock",width:-1}]},
    work:{name:"Office ☀",tiles:[
      {type:"button",label:"Play",width:1,action:"macro",target:"SECRET"},
      {type:"sensor",source:"SECRET;0;rpm",width:3},
      {type:"track",width:2,action:"screen",target:"SECRET"},
      {type:"battery",source:"SECRET",width:1}
    ]},
    unknown:{name:"Unknown",tiles:[{type:"program",width:1}]}
  }};
  const report = n.read(JSON.stringify(doc));
  assert.equal(report.catalog.length,1);
  assert.equal(report.omitted.length,2);
  assert.equal(report.catalog[0].page.name,"Office ?");
  assert.ok(report.catalog[0].page.tiles.every(t => t.kind === "text"));
  assert.equal(report.catalog[0].warnings.length,6);
  assert.ok(!JSON.stringify(report).includes("SECRET"));
  const data = {profiles:{
    default:{name:"Default",buttons:{}},
    "cpu-info":{name:"Processor",buttons:{}},
    "time-info":{name:"Time",buttons:{}},
    "media-control":{name:"Media",background:"SECRET",fontPath:"SECRET",buttons:{
      1:{text:"Vol +",actionCode:1,icon:"SECRET"},0:{text:"Vol -",actionCode:2,textColor:{red:242,green:67,blue:0}}
    }}
  }};
  const {catalog} = n.read(JSON.stringify(data));
  assert.equal(catalog.length,3);
  assert.deepEqual(catalog[1].page.tiles.map(t=>t.kind),["date","time"]);
  assert.deepEqual(catalog[2].page.tiles.map(t=>t.label),["Vol -","Vol +"]);
  assert.equal(catalog[2].page.tiles[0].color,"#f24300");
  assert.ok(!JSON.stringify(catalog).includes("SECRET"));
});

test("Bad or oversized profiles and codes stay out of the editor", () => {
  for (const data of ["{", "[]", "{}", " ".repeat(1048577), JSON.stringify({...desk,tiles:Array(7).fill(desk.tiles[0])}),
    JSON.stringify({screens:Object.fromEntries(Array.from({length:67},(_,i)=>[i,desk]))})]) {
    assert.throws(() => n.read(data));
  }
  const page = {...n.example(),tiles:Array(6).fill(n.part("text",0,1,"x".repeat(32)))};
  assert.throws(() => n.code(page),/Shorten/);
  for (const text of ["N1|",sample.slice(0,-1),sample.replace("CPU","/"),sample.replace("CPU","~9"),
    sample.replace("CPU","λ"),sample.replace("2n","4g"),sample.replace("cpu.temp","macro"),
    sample.replace("cpu.temp","temp@"),sample.replace("time","time@device"),sample.repeat(3)]) {
    assert.throws(() => n.parse(text));
  }
});

// Only enough DOM to exercise the real file, editing, clipboard and PNG handlers offline.
function editor() {
  const draws = [], colors = [], downloads = [], ids = new Map();
  const context = {fillRect(){},fillText(text){ draws.push(text); colors.push(this.fillStyle); }};
  function element() {
    return {children:[],value:"",dataset:{},append(...items){ this.children.push(...items); },
      replaceChildren(...items){ this.children=items; },getContext:()=>context,setAttribute(){},
      select(){ this.selected=true; },click(){ downloads.push(this.download); },
      toDataURL(type){ assert.equal(type,"image/png"); return "data:image/png;base64,"; }};
  }
  const html = readFileSync(join(__dirname,"index.html"),"utf8");
  for (const match of html.matchAll(/<[^>]*\bid="([^"]+)"[^>]*>/g)) {
    const el = element();
    el.value = match[0].match(/value="([^"]*)"/)?.[1] || "";
    ids.set(match[1],el);
  }
  const get = id => { assert.ok(ids.has(id),id); return ids.get(id); };
  const document = {getElementById:get,createElement:element};
  const env = {document,structuredClone,Option:class {},nexusProfiles:n};
  runInNewContext(readFileSync(join(__dirname,"editor.js"),"utf8"),env);
  return {get,draws,colors,downloads};
}

test("Preview uses the device's contrast threshold and short default labels", () => {
  const {get,draws,colors} = editor();
  const tiles = [n.part("cpu.temp"),{...n.part("fan12"),style:"g"},n.part("text"),n.part("next"),n.part("page2"),
    n.part("memory4",1,1,"Custom")];
  for (const [background,ink] of [["#ffffff","#090f1a"],["#969696","#f5f8ff"],["#00ff05","#090f1a"]]) {
    get("paste").value = n.code({name:"Lab",background,tiles});
    get("load").onclick();
    assert.deepEqual(draws.slice(-9),["CPU","42°C","F12 RPM","1240","text","next","page2","Custom","42°C"]);
    assert.deepEqual(colors.slice(-9),[tiles[0].color,ink,tiles[1].color,ink,tiles[2].color,tiles[3].color,
      tiles[4].color,tiles[5].color,ink]);
  }
});

test("A slow profile cannot overwrite edits made while the file is being read", async () => {
  for (const edit of [get => get("name").oninput({target:{value:"Edited"}}),
    get => get("background").oninput({target:{value:"#ffffff"}}), get => get("add").onclick()]) {
    const {get} = editor();
    let finish;
    const file = {size:200,text:()=>new Promise(resolve=>{finish=resolve;})};
    const pending = get("profile").onchange({target:{files:[file]}});
    edit(get);
    const edited = get("code").value;
    assert.notEqual(edited,sample);
    finish(JSON.stringify({...desk,name:"Late"}));
    await pending;
    assert.equal(get("code").value,edited);
  }
});

test("Editing, pasting, clipboard fallback, invalid imports and drawing stay local", async () => {
  const {get,draws} = editor();
  assert.equal(get("code").value,sample);
  for (let i=0; i<3; i++) get("add").onclick();
  assert.equal(get("tiles").children.length,6);
  assert.equal(get("add").disabled,true);
  get("paste").value = sample;
  get("load").onclick();
  assert.equal(get("tiles").children.length,3);
  await get("copy").onclick();
  assert.equal(get("code").selected,true);
  const upload = file => get("profile").onchange({target:{files:[file]}});
  await upload({size:1048577,text:()=>assert.fail("read an oversized file")});
  assert.match(get("importError").textContent,/1 MiB/);
  await upload({size:2,text:async()=>"{}"});
  assert.equal(get("code").value,sample);
  await upload({size:200,text:async()=>JSON.stringify({screens:{a:desk,b:{...desk,name:"Second"}}})});
  assert.equal(get("choose").hidden,false);
  get("catalog").selectedIndex=1;
  get("catalog").onchange();
  assert.equal(get("name").value,"Second");
  get("name").oninput({target:{value:""}});
  assert.equal(get("copy").disabled,true);
  assert.equal(get("code").value,"");
  assert.ok(draws.includes("CPU"));
});

test("Keyboard artwork uses the requested size and rejects invalid canvas dimensions", () => {
  const {get,draws,downloads} = editor();
  get("title").value = "Quiet";
  get("width").value = "320";
  get("height").value = "160";
  get("fields").oninput();
  assert.ok(draws.includes("Quiet"));
  get("png").onclick();
  assert.deepEqual(downloads,["noCUE-label-320x160.png"]);
  for (const width of ["", "31", "-100", "100.5", "1025", "Infinity"]) {
    get("width").value = width;
    get("fields").oninput();
    assert.equal(get("png").disabled,true);
    assert.equal(get("art").width,320);
  }
});
