// SPDX-License-Identifier: GPL-3.0-or-later
// Run with node --test crates/app/src/integrations/studio/test.cjs. No HTTP,
// devices, browser permissions or real timers are used.
"use strict";
const {test} = require("node:test");
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const vm = require("node:vm");
const Studio = require("./core.js");
const asset = name => readFileSync(join(__dirname,name),"utf8");
const zone = (id,leds = 3) => ({id,name:"Strip " + id,leds});
const data = () => new Uint8ClampedArray(4*Studio.width*Studio.height);
const solid = from => Studio.layer({kind:"solid",from});
const positions = z => ({...z, positions:Studio.points(z)});
const inventory = () => ({zones:[zone("a"),zone("b",2)],lights:true,brightness:80});

test("Geometry maps strips, rings, grids, rotation and reversed order",() => {
  const [z] = Studio.arrange([zone("a")],[]);
  assert.equal(z.x,50);
  assert.equal(z.y,50);
  z.size = 30;
  assert.deepEqual(Studio.points(z),[{x:.35,y:.5},{x:.5,y:.5},{x:.65,y:.5}]);
  z.reverse = true;
  assert.deepEqual(Studio.points(z), Studio.points({...z,reverse:false}).reverse());
  const rotated = Studio.points({...z,angle:90});
  assert.ok(rotated[0].y > rotated[2].y);
  z.shape = "ring";
  const ring = Studio.points({...z,leds:4,reverse:false});
  assert.ok(ring[0].y < ring[2].y && ring[1].x > ring[3].x);
  const grid = Studio.points({...z,shape:"grid",leds:15,reverse:false});
  assert.ok(grid[0].x < grid[1].x && grid[0].y < grid[14].y);
  for (const shape of ["strip","ring","grid"]) {
    for (const leds of [1,2,14,4096]) {
      const points = Studio.points({...z,x:100,y:0,shape,leds,size:85,angle:47});
      assert.equal(points.length,leds);
      assert.ok(points.every(({x,y}) => x>=0 && x<=1 && y>=0 && y<=1));
    }
  }
});

test("Layouts bind to stable zones, reject changed counts and survive invalid saved data",() => {
  assert.equal(Studio.restore("bad").layers.length,1);
  assert.equal(Studio.restore('{"layers":[null]}').layers[0].kind,"wave");
  const saved = Studio.restore(JSON.stringify({layers:[{kind:"constructor",from:"red",opacity:-4}],
    layout:[null,{id:"b",leds:2,x:301,angle:825,shape:"evil"},{id:"a",leds:4,x:13}]}));
  assert.equal(saved.layers[0].from,"#57ead2");
  assert.equal(saved.layers[0].opacity,0);
  assert.equal(saved.layers[0].kind,"wave");
  const [b,a] = Studio.arrange(inventory().zones.reverse(),saved.layout);
  assert.equal(b.shape,"strip");
  assert.equal(b.angle,360);
  assert.equal(b.x,100);
  assert.notEqual(a.x,13);
});

test("Bounds reject oversized inventories, duplicate keys, and excessive per-frame traffic",() => {
  const doc = inventory();
  const check = zones => Studio.inventory({...doc,zones});
  for (const invalid of [[zone("x",0)],[zone("x",4097)],[zone("x",1.2)],
    [zone("a"),zone("a")], [zone("")], [null], Array(257).fill(zone("a"))]) {
    assert.throws(() => check(invalid));
  }
  const max = Array.from({length:64},(_,i) => zone("z"+i,256));
  const arranged = Studio.arrange(check(max).zones,[]).map(positions);
  const packet = Studio.packet(data(),arranged);
  assert.ok(JSON.stringify(packet).length < 128*1024);
  assert.equal(packet.zones.length,64);
  assert.throws(() => Studio.packet(data(), [...arranged,arranged[0]]));
  const big = Studio.arrange(Array.from({length:6},(_,i) => zone("z"+i,4096)),[]);
  assert.equal(big.filter(z=>z.included).length,4);
  const saved = big.slice(1).map(z => ({...z,included:true}));
  assert.deepEqual(Studio.arrange(big,saved).filter(z=>z.included).map(z=>z.id),["z1","z2","z3","z4"]);
  assert.throws(() => Studio.packet(data(),big.map(positions)));
  assert.throws(() => Studio.packet(data(),[]));
});

test("Opacity, ordering, visibility and all blend modes produce exact RGB bytes",() => {
  const frame = data();
  const under = solid("#802000"), above = solid("#407fff");
  const result = (...layers) => {
    Studio.paint(frame,layers,0);
    return Array.from(frame.slice(0,3));
  };
  assert.deepEqual(result(under,above),[64,127,255]);
  assert.deepEqual(result(above,under),[128,32,0]);
  assert.deepEqual(result(under,{...above,visible:false}),[128,32,0]);
  assert.deepEqual(result(under,{...above,opacity:50}),[96,80,128]);
  assert.deepEqual(result(under,{...above,blend:"add"}),[192,159,255]);
  assert.deepEqual(result(under,{...above,blend:"multiply"}),[32,16,0]);
  assert.deepEqual(result(under,{...above,blend:"screen"}),[160,143,255]);
});

test("LED packet follows the gradient including both endpoints, wave and pulse respond to time",() => {
  const frame = data();
  const lights = [{id:"z1",leds:2,positions:[{x:0,y:0},{x:1,y:1}]}];
  const gradient = Studio.layer({kind:"gradient",from:"#ff2211",to:"#115599",angle:0});
  Studio.paint(frame,[gradient],0);
  assert.deepEqual(Studio.packet(frame,lights),{zones:[{id:"z1",rgb:"ff2211115599"}]});
  for (const kind of ["pulse","wave"]) {
    const layer = {...gradient,kind,speed:15};
    Studio.paint(frame,[layer],0);
    const first = Studio.packet(frame,lights);
    Studio.paint(frame,[layer],1);
    assert.notDeepEqual(Studio.packet(frame,lights),first);
  }
});

test("Capture colours stay spatial, audio bands scale from real FFT bins, missing inputs are transparent",() => {
  const screen = Studio.layer({kind:"screen"}), low = Studio.layer({kind:"bass",from:"#ff0000"});
  const bars = Studio.layer({kind:"spectrum",from:"#00ff00"});
  const frame = data();
  Studio.paint(frame,[solid("#123456"),screen,low,bars],0);
  assert.deepEqual(Array.from(frame.slice(0,3)),[18,52,86]);
  const captured = data();
  captured.set([2,3,4,255],Studio.pixel(1,1));
  Studio.paint(frame,[screen],0,captured);
  assert.deepEqual(Array.from(frame.slice(-4)),[2,3,4,255]);
  const bins = new Uint8Array(1024);
  bins[2] = 255;
  const bands = Studio.analyse(bins,48000);
  assert.equal(bands[0],1);
  assert.equal(bands.at(-1),0);
  Studio.paint(frame,[low],0,null,bands);
  assert.equal(frame[0],255);
  Studio.paint(frame,[bars],0,null,bands);
  assert.equal(frame[Studio.pixel(0,1)+1],255);
  assert.equal(frame[Studio.pixel(1,1)+1],0);
  assert.deepEqual(Studio.needs([screen,{...bars,visible:false}]),{any:true,screen:true,audio:false});
});

// Exercise the actual browser controller against the IDs declared in index.html.
// Keep all external inputs fake, including clocks, media tracks and the API.
const next = () => new Promise(resolve => setImmediate(resolve));
function fakeStream(audio = true) {
  const tracks = Array.from({length:audio ? 2 : 1}, () => ({stop() { this.stopped = true; }}));
  return {getTracks:() => tracks, getAudioTracks:() => tracks.slice(1)};
}
function harness({background = false} = {}) {
  const ids = new Map(), listeners = {}, intervals = {};
  const api = {current:inventory(), writes:[], requests:[], stream:fakeStream(), saved:"", now:120, reads:0};
  const noop = () => {};
  const drawing = {
    canvas:{}, createImageData:() => ({data:data()}), getImageData:() => ({data:data().fill(0x33)}),
    drawImage:noop,putImageData:noop,clearRect:noop,fillRect:noop,beginPath:noop,arc:noop,fill:noop,stroke:noop,fillText:noop
  };
  function element() {
    return {
      children:[], dataset:{}, width:960,height:540,clientWidth:960,
      append(...items){this.children.push(...items);}, replaceChildren(...items){this.children=items;},
      setAttribute(key,value){this[key]=value;}, getContext:()=>drawing, play:()=>Promise.resolve(),
      getBoundingClientRect:()=>({left:0,top:0,width:960,height:540}),setPointerCapture:noop,
      querySelector:()=>({focus:noop}),parentElement:{querySelector:()=>({})}
    };
  }
  for (const match of asset("index.html").matchAll(/<[^>]*\bid="([^"]+)"[^>]*>/g)) {
    const el = element();
    el.type = match[0].match(/type="([^"]+)"/)?.[1];
    assert.ok(!ids.has(match[1]));
    ids.set(match[1], el);
  }
  const byId = id => { assert.ok(ids.has(id),"Missing "+id); return ids.get(id); };
  const globals = {
    AbortController,
    performance:{now:()=>api.now},
    document:{getElementById:byId,createElement:element,addEventListener:(what,handler)=>{listeners[what]=handler;}},
    window:{matchMedia:()=>({matches:false}),addEventListener:(what,handler)=>{listeners[what]=handler;}},
    navigator:{mediaDevices:{getDisplayMedia:opts=>{api.requests.push(opts);return api.stream;}}},
    AudioContext:class {
      sampleRate=48000;
      createAnalyser(){return {frequencyBinCount:1024,getByteFrequencyData:bytes=>bytes.fill(255)};}
      createMediaStreamSource(){return {connect:noop};}
      async resume(){}
      async close(){api.closed=true;}
    },
    localStorage:{getItem:()=>null,setItem:(_,value)=>{api.saved=value;}},
    setTimeout:noop,clearTimeout:noop,setInterval:(cb,ms)=>{intervals[ms]=cb;},
    Option:class {constructor(name,value){this.name=name;this.value=value;}},
    fetch:async (url,req) => {
      assert.equal(url,"/api/studio");
      if (req.method === "POST") {
        api.writes.push(req);
        if (api.reply) return api.reply;
        return {ok:true,json:async()=>({ok:true})};
      }
      api.reads++;
      return {ok:!!api.current,json:async()=>api.current};
    }
  };
  if (background) {
    globals.Worker = class {
      constructor(path) {
        api.worker = this;
        this.path = path;
        this.scope = {postMessage:() => this.onmessage()};
        vm.runInNewContext(asset("clock.js"),{self:this.scope,setInterval:(cb,ms)=>{this.fire=cb;this.ms=ms;}});
      }
      postMessage() { this.scope.onmessage(); }
      terminate() { this.terminated = true; }
    };
    globals.navigator.locks = {async request(name,options,hold) {
      api.locked = true;
      await hold();
      api.locked = false;
    }};
  }
  vm.runInNewContext(asset("core.js")+"\n"+asset("studio.js"),globals);
  const input = (id,value) => {
    const target = byId(id);
    if (target.type === "checkbox") target.checked = value;
    else target.value = value;
    target.oninput({target});
  };
  return {api,byId,input,click:id=>byId(id).onclick(),tick:intervals[84],poll:intervals[3500],listeners};
}

test("Live worker drives frames and inventory without page timers and releases its lock on stop", async () => {
  const {api,byId,click,tick,poll} = harness({background:true});
  await next();
  assert.equal(api.worker,undefined);
  click("live");
  const worker = api.worker;
  assert.equal(worker.path,"/studio/clock.js");
  assert.equal(worker.ms,84);
  assert.equal(api.locked,true);
  tick();
  await poll();
  assert.equal(api.writes.length,0);
  assert.equal(api.reads,1);
  // No page intervals run in the background.
  for (let i=0; i<5; i++) {
    api.now += 1000;
    worker.fire();
    await next();
  }
  assert.equal(api.writes.length,4);
  assert.equal(api.reads,2);
  assert.equal(byId("state").textContent,"Live");
  click("live");
  await next();
  assert.equal(api.locked,false);
  assert.equal(worker.terminated,true);
  worker.fire();
  assert.equal(api.writes.length,4);
});

test("A worker loading error falls back to page timers without competing with a late worker", async () => {
  const {api,click,tick,listeners} = harness({background:true});
  await next();
  click("live");
  const worker = api.worker;
  worker.onerror();
  assert.equal(worker.terminated,true);
  worker.fire();
  assert.equal(api.writes.length,0);
  tick();
  await next();
  assert.equal(api.writes.length,1);
  listeners.pagehide();
  await next();
  assert.equal(api.locked,false);
});

test("Expired output stays stopped when a hidden tab returns or a delayed tick arrives", async () => {
  for (const action of ["visibility","worker","fallback"]) {
    const {api,byId,click,tick,listeners} = harness({background:action !== "fallback"});
    await next();
    click("live");
    const fire = api.worker?.fire ?? tick;
    fire();
    await next();
    assert.equal(api.writes.length,1);
    api.now += 60000;
    if (action === "visibility") listeners.visibilitychange();
    else fire();
    assert.equal(byId("state").textContent,"Preview");
    assert.match(byId("notice").textContent,/interrupted/);
    fire();
    tick();
    await next();
    assert.equal(api.writes.length,1);
    assert.ok(!api.locked);
    click("live");
    (api.worker?.fire ?? tick)();
    await next();
    assert.equal(api.writes.length,2);
    listeners.pagehide();
    await next();
    assert.ok(!api.locked);
  }
});

test("The live clock does not build a queue while the page is frozen", () => {
  let fire, messages = 0;
  const self = {postMessage:()=>messages++};
  vm.runInNewContext(asset("clock.js"),{self,setInterval:cb=>{fire=cb;}});
  for (let i=0; i<1000; i++) fire();
  assert.equal(messages,1);
  self.onmessage();
  fire();
  assert.equal(messages,2);
});

test("Preview, keyboard and pointer mapping, layer edits and source selection make no writes",async () => {
  const {api,byId,click,input,tick} = harness();
  await next();
  byId("stage").onkeydown({key:"ArrowRight",shiftKey:true,preventDefault(){}});
  assert.equal(byId("x").value,30);
  const down = {pointerId:1,isPrimary:true,button:0,clientX:288,clientY:270};
  byId("stage").onpointerdown(down);
  byId("stage").onpointermove({...down,clientX:384,clientY:324});
  assert.equal(byId("x").value,40);
  assert.equal(byId("y").value,60);
  byId("effect").value = "gradient";
  click("add");
  input("opacity",33);
  click("lower");
  assert.equal(JSON.parse(api.saved).layers[0].opacity,33);
  click("raise");
  click("remove");
  input("kind","screen");
  tick();
  assert.equal(api.writes.length,0);
  assert.equal(api.requests.length,0);
  assert.equal(byId("live").disabled,true);
});

test("One frame in flight, selected zones only and stop on any topology change",async () => {
  const {api,click,input,tick,poll,byId} = harness();
  await next();
  input("included",false);
  input("kind","solid");
  input("from","#112233");
  let done;
  api.reply = new Promise(resolve=>{done=resolve;});
  click("live");
  tick();
  tick();
  assert.equal(api.writes.length,1);
  const req = api.writes[0];
  assert.equal(req.headers["X-noCUE"],"studio");
  assert.equal(req.headers["Content-Type"],"application/json");
  assert.deepEqual(JSON.parse(req.body),{zones:[{id:"b",rgb:"112233112233"}]});
  api.current.zones.reverse();
  await poll();
  assert.equal(byId("live")["aria-pressed"],"true");
  done({ok:true,json:()=>({ok:true})});
  await next();
  tick();
  assert.equal(api.writes.length,1);
  assert.equal(byId("live")["aria-pressed"],"false");
});

test("Muted or absent lights block output, lost service clears mapping, no automatic restart",async () => {
  const {api,byId,click,tick,poll} = harness();
  await next();
  for (const doc of [{...inventory(),lights:false},{...inventory(),brightness:0},{...inventory(),zones:[]}]) {
    api.current = doc;
    await poll();
    assert.equal(byId("live").disabled,true);
  }
  api.current = inventory();
  await poll();
  click("live");
  tick();
  await next();
  api.current = null;
  await poll();
  assert.equal(byId("live").disabled,true);
  api.current = inventory();
  await poll();
  tick();
  assert.equal(api.writes.length,1);
  assert.equal(byId("live")["aria-pressed"],"false");
});

test("Captured frames remain private and sharing ends on cancellation, track end or page exit",async () => {
  for (const action of ["late","ended","exit","cancel"]) {
    const {api,byId,input,click,listeners,tick} = harness();
    await next();
    input("kind","screen");
    const stream = api.stream;
    if (action === "late") {
      let resolve;
      api.stream = new Promise(r=>{resolve=r;});
      const pending = click("share");
      await click("share");
      resolve(stream);
      await pending;
    } else {
      await click("share");
      assert.equal(api.requests[0].audio,false);
      assert.equal(api.writes.length,0);
      click("live");
      tick();
      await next();
      assert.deepEqual(JSON.parse(api.writes[0].body),{zones:[
        {id:"a",rgb:"333333333333333333"},{id:"b",rgb:"333333333333"}
      ]});
      if (action === "ended") stream.getTracks()[0].onended();
      if (action === "exit") listeners.pagehide();
      if (action === "cancel") await click("share");
    }
    assert.ok(stream.getTracks().every(t=>t.stopped));
    assert.equal(byId("live").disabled,true);
    assert.ok(!api.saved.includes("333333"));
  }
});

test("Missing shared audio, denied capture and rejected writes release all media",async () => {
  for (const action of ["mute","denied","write"]) {
    const {api,input,click,byId,tick} = harness();
    await next();
    input("kind","bass");
    const stream = fakeStream(action !== "mute");
    api.stream = action === "denied" ? Promise.reject(Error("cancelled")) : stream;
    await click("share");
    assert.equal(api.requests[0].audio,true);
    if (action === "write") {
      api.reply = {ok:false};
      click("live");
      tick();
      await next();
    }
    assert.equal(byId("live").disabled,true);
    assert.equal(api.closed,true);
    if (action !== "denied") assert.ok(stream.getTracks().every(t=>t.stopped));
  }
});
