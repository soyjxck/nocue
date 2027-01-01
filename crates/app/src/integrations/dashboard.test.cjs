// SPDX-License-Identifier: GPL-3.0-or-later
// Offline DOM and HTTP substitutes. No browser, listener or service.
"use strict";
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {test} = require("node:test");
const {runInNewContext} = require("node:vm");

const read = file => readFileSync(join(__dirname, file), "utf8");
const code = read("../../../../integrations/displays/widgets.js") + "\n" + read("dashboard.js");
const html = read("index.html");
const zone = "z0123456789abcdef";

function element() {
  const parts = new Map();
  return {
    hidden: false, style: {}, dataset: {}, children: [], value: "",
    set innerHTML(_) { throw Error("Never parse text as markup"); },
    querySelector(key) {
      if (!parts.has(key)) parts.set(key, element());
      return parts.get(key);
    },
    querySelectorAll() { return []; },
    replaceChildren(...children) {
      this.children = children;
      this.value = children[0]?.value || "";
    },
    append(...items) { this.children.push(...items); },
    scrollIntoView() {}, setAttribute() {}
  };
}

async function fixture() {
  const elements = new Map();
  function get(id) {
    assert.ok(html.includes('id="' + id + '"'), id);
    if (!elements.has(id)) elements.set(id, element());
    return elements.get(id);
  }
  get("tile").content = {firstElementChild:{cloneNode:element}};
  get("more").hidden = true;
  const state = {
    ...JSON.parse(read("../../../../integrations/home-assistant/tests/state.json")),
    settings:{fahrenheit:true, speed:42, hasSpeed:false, hasDirection:false, reverse:false, colors:["#000000"]},
    lcd:{enabled:true, brightness:80, rotation:90, clock24:true, face:"design", overrides:1},
    zones:[{id:zone, name:"<b>Fan</b>", leds:8, effect:null, inherited:"static"}]
  };
  const posts = [];
  const profiles = [{
    name:"<script>profile</script>", builtIn:false, groupRules:2, overrides:1,
    fans:{kind:"rpm", targetRpm:1210},
    pump:{kind:"curve", sensor:"cpu.temperature", points:[{temperature:43,percent:75}]}
  }];
  const context = {
    window:{innerWidth:1200}, document:{getElementById:get,createElement:element},
    Option:class {constructor(text,value) { this.text=text; this.value=value; }},
    AbortSignal:{timeout() {}}, setTimeout() {},
    fetch:async(path, options) => {
      if (options.method === "POST") {
        assert.equal(options.headers["Content-Type"],"application/json");
        assert.equal(path,"/api/"+options.headers["X-noCUE"]);
        posts.push([path,JSON.parse(options.body)]);
        return {ok:!state.reject};
      }
      assert.ok(["/api/state","/api/profiles"].includes(path));
      return {ok:!state.offline, json:async()=>path==="/api/state" ? state : profiles};
    }
  };
  runInNewContext(code,context);
  await new Promise(resolve=>setImmediate(resolve));
  get("details").onclick();
  return {state,get,posts,context};
}

test("the dashboard displays base settings and profile rules as text", async()=>{
  const {state,get,context} = await fixture();
  assert.equal(get("lcdFace").value,"design");
  assert.equal(get("lcdFace").children.at(-1).disabled,true);
  assert.equal(get("speedField").hidden,true);
  assert.equal(get("reverseField").hidden,true);
  assert.equal(get("zone").children[0].text,"<b>Fan</b> · 8 LEDs");
  assert.equal(get("zoneEffect").children[0].text,"Inherit · Static");
  assert.match(get("effective").textContent,/Performance/);
  get("catalog").open=true;
  await get("catalog").ontoggle();
  const row=get("rules").children[0].children.map(c=>c.textContent);
  assert.match(row[0],/<script>profile<\/script>/);
  assert.match(row[1],/CPU temperature · 43°C → 75%/);
  assert.match(row[2],/1210 RPM/);
  state.settings.hasSpeed=true;
  state.settings.hasDirection=true;
  state.zones=[];
  await context.refresh();
  assert.equal(get("speedField").hidden,false);
  assert.equal(get("reverseField").hidden,false);
  assert.equal(get("zonePanel").hidden,true);
});

test("each change sends one typed field or a specific zone action", async()=>{
  const {get,posts} = await fixture();
  for (const [key,value] of [
    ["lcd",false],["lcdBrightness",0],["lcdFace","dual"],["lcdRotation",270],["lcdClock24",false],
    ["color","#ff8800"],["reverse",true],["speed",34],["fahrenheit",false]
  ]) {
    await get(key).onchange({target:{value:String(value)}});
    assert.deepEqual(posts.pop(),["/api/control",{[key]:value}]);
  }
  await get("identify").onclick();
  await get("zoneEffect").onchange({target:{value:"rainbowWave"}});
  await get("zoneEffect").onchange({target:{value:""}});
  assert.deepEqual(posts,[
    ["/api/zone",{action:"identify",id:zone}],
    ["/api/zone",{action:"set",id:zone,effect:"rainbowWave"}],
    ["/api/zone",{action:"inherit",id:zone}]
  ]);
});

test("rejected changes revert and stale controls cannot submit", async()=>{
  const {state,get,posts,context} = await fixture();
  state.reject=true;
  get("lcdRotation").value="180";
  await get("lcdRotation").onchange({target:get("lcdRotation")});
  await context.refresh();
  assert.match(get("alert").textContent,/save that change/);
  assert.equal(get("lcdRotation").value,"90");
  state.offline=true;
  await context.refresh();
  assert.equal(get("controls").hidden,true);
  assert.equal(get("display").hidden,true);
  assert.equal(get("zonePanel").hidden,true);
  await get("identify").onclick();
  assert.equal(posts.length,1);
});
