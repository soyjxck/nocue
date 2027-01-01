// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
const assert = require("node:assert/strict");
const {test} = require("node:test");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {runInNewContext} = require("node:vm");
const {inspect,timeline,gif,draw} = require("./elite.js");

const rgba = color => {
  const pixels = new Uint8ClampedArray(480*480*4);
  for (let i=0;i<pixels.length;i+=4) pixels.set(color,i);
  return pixels;
};
const red = rgba([255,0,0,255]), blue = rgba([0,0,255,255]);
const still = new Uint8Array([137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,1,224,0,0,1,224]);

function animation() {
  const out = gif(true);
  out.frame(red,4);
  out.frame(blue,257);
  return out.finish();
}

test("Check signatures, dimensions, frame bounds and truncated blocks before decode",async () => {
  assert.equal(inspect(still.buffer).type,"image/png");
  const jpeg = Uint8Array.from([255,216,255,224,0,4,1,2,255,194,0,8,8,2,0,2,0,1]);
  assert.equal(inspect(jpeg.buffer).type,"image/jpeg");
  const huge = still.slice();
  huge.set([0,0,32,0,0,0,32,0],16);
  assert.throws(()=>inspect(huge.buffer),/26 megapixels/);
  const good = await animation().arrayBuffer();
  assert.deepEqual(inspect(good),{type:"image/gif",delays:[4,257]});
  for (const data of [new ArrayBuffer(0),new TextEncoder().encode("<svg>").buffer,
    jpeg.buffer.slice(0,10),good.slice(0,11),good.slice(0,811),good.slice(0,-1)]) {
    assert.throws(()=>inspect(data),/Choose|Could not/);
  }
  const bad = good.slice(0);
  new DataView(bad).setUint16(6,479,true);
  assert.throws(()=>inspect(bad),/Could not/);
  new DataView(bad).setUint16(6,4097,true);
  assert.throws(()=>inspect(bad),/4096/);
  const descriptor = [44,0,0,0,0,1,0,1,0,0,2,1,0,0];
  for (const [size,count] of [[480,601],[4096,30]]) {
    const data = Uint8Array.from([...Buffer.from("GIF89a"),size&255,size>>8,size&255,size>>8,0,0,0,
      ...Array(count).fill(descriptor).flat(),59]);
    assert.throws(()=>inspect(data.buffer),/600 frames/);
  }
});

test("Rate limit, trimming and centisecond rounding preserve motion and variable delays",() => {
  assert.deepEqual(timeline([2,2,2,2,12,18],25,5),[{index:0,delay:4},{index:2,delay:4},{index:4,delay:12}]);
  assert.deepEqual(timeline([8,1],25,2),[{index:0,delay:5},{index:1,delay:4}]);
  assert.deepEqual(timeline([1,1],5,2),[{index:0,delay:20},{index:1,delay:20}]);
  assert.deepEqual(timeline([1,1],25,1),[{index:0,delay:4}]);
  for (const last of [0,1.5,NaN,3]) assert.throws(()=>timeline([4,5],25,last),/last frame/);
  assert.throws(()=>timeline([4,5],30,2),/frame rate/);
  for (const rate of [5,10,20,25]) {
    const delays = Array.from({length:200},(_,i)=>i%13+1).concat([65535,1]);
    const output = timeline(delays,rate,delays.length);
    assert.equal(output.reduce((sum,frame)=>sum+frame.delay,0),delays.reduce((a,b)=>a+b));
    assert.ok(output.every(frame=>frame.delay >= 100/rate && frame.delay <= 65535));
  }
});

test("The round preview and square export use the same centre, fit, crop, zoom and rotation",() => {
  const context = drawing();
  const source = {width:800,height:600};
  const opts = {fit:true,turn:0,zoom:100,x:0,y:0,matte:"#112233"};
  draw(context,"frame",source,opts);
  assert.equal(context.fillStyle,"#112233");
  assert.deepEqual(context.args,["frame",-192,-144,384,288]);
  assert.deepEqual(context.origin,[240,240]);
  draw(context,"frame",source,{...opts,fit:false,turn:90,zoom:200,y:100});
  assert.deepEqual(context.args,["frame",-640,-480,1280,960]);
  assert.deepEqual(context.origin,[240,640]);
  assert.equal(context.angle,Math.PI/2);
});

// Read GIF sub-blocks and expand codes independently of the writer. This also
// catches off-by-one errors when LZW gains a bit or exhausts its dictionary.
function decodePixels(bytes,start) {
  assert.equal(bytes[start++],8);
  const compressed = [];
  while (bytes[start]) {
    const size = bytes[start++];
    compressed.push(...bytes.subarray(start,start+size));
    start += size;
  }
  let bit = 0, size = 9, dictionary, prev;
  const pixels = [];
  while (bit < 8*compressed.length) {
    const i = bit>>3;
    const bits = compressed[i] | (compressed[i+1]<<8) | (compressed[i+2]<<16);
    const code = (bits >>> (bit&7)) & ((1<<size)-1);
    bit += size;
    if (code === 257) return pixels;
    if (code === 256) {
      dictionary = Array.from({length:258},(_,i)=>[i]);
      size = 9;
      prev = undefined;
      continue;
    }
    const sequence = code === dictionary.length ? prev.concat(prev[0]) : dictionary[code];
    assert.ok(sequence);
    pixels.push(...sequence);
    if (prev) dictionary.push(prev.concat(sequence[0]));
    if (dictionary.length === (1<<size) && size < 12) size++;
    prev = sequence;
  }
  assert.fail("Missing end of image");
}

function noisyFrame() {
  const noise = new Uint8ClampedArray(red.length);
  let seed = 73;
  for (let i=0;i<noise.length;i+=4) {
    seed = (Math.imul(seed,1664525)+1013904223) >>> 0;
    noise[i] = seed>>24 & 248;
    noise[i+1] = (seed>>16 & 7)*32;
    noise[i+3] = 255;
  }
  return noise;
}

test("GIF89a output is 480 × 480, uses local palettes, loops animations and decodes full frames",async () => {
  const loop = animation();
  assert.equal(loop.type,"image/gif");
  const bytes = Buffer.from(await loop.arrayBuffer());
  assert.equal(bytes.toString("ascii",0,6),"GIF89a");
  assert.equal(bytes.readUInt16LE(6),480);
  assert.equal(bytes.readUInt16LE(8),480);
  assert.equal(bytes.at(-1),59);
  assert.deepEqual([...bytes.subarray(13,16)],[255,0,0]);
  assert.ok(bytes.includes(Buffer.from("NETSCAPE2.0\x03\x01\x00\x00\x00")));
  assert.ok(bytes.includes(Buffer.from([44,0,0,0,0,224,1,224,1,135,0,0,255])));
  const noise = noisyFrame();
  const single = gif(false);
  single.frame(noise,10);
  const data = Buffer.from(await single.finish().arrayBuffer());
  assert.equal(data.includes("NETSCAPE"),false);
  const pixels = decodePixels(data,13+768+8+10);
  assert.equal(pixels.length,480*480);
  for (const [i,index] of pixels.entries()) {
    assert.equal(data[13+3*index],noise[4*i]);
    assert.equal(data[14+3*index],noise[4*i+1]);
  }
});

test("Stop at the first frame that would exceed Corsair’s 30 MB limit",() => {
  const pixels = noisyFrame(), sample = gif(true), output = gif(true);
  sample.frame(pixels,4);
  // Header and logical screen descriptor, loop extension and trailer.
  // Every frame has one palette, global for the first and local thereafter.
  const overhead = 13+19+1, frameBytes = sample.finish().size-overhead;
  const fits = Math.floor((30_000_000-overhead)/frameBytes);
  for (let i=0;i<fits;i++) output.frame(pixels,4);
  assert.throws(()=>output.frame(pixels,4),/exceeds 30 MB/);
  assert.throws(()=>output.finish(),/exceeds 30 MB/);
});

function drawing() {
  return {save(){},restore(){},clearRect(){},fillRect(){},
    translate(...xy){this.origin=xy;}, rotate(angle){this.angle=angle;},
    drawImage(...args){this.args=args;},getImageData(){return {data:this.args[0].pixels};}};
}

function editor({animated=true,failSecond=false}={}) {
  const ids = new Map(), files = new Map(), released = [], downloads = [];
  function element() {
    const ctx = drawing();
    return {dataset:{},getContext:()=>ctx,removeAttribute(name){delete this[name];},
      click(){ downloads.push(this.download); },toDataURL:()=>"data:image/png;base64,"};
  }
  const html = readFileSync(join(__dirname,"index.html"),"utf8");
  assert.match(html,/src="elite\.js"/);
  for (const [tag,id] of html.matchAll(/<[^>]*\bid="(elite[^"]+)"[^>]*>/g)) {
    const el = element();
    el.value = tag.match(/value="([^"]*)"/)?.[1] || "";
    ids.set(id,el);
  }
  function byId(id) { assert.ok(ids.has(id),id); return ids.get(id); }
  const get = name => byId("elite"+name);
  get("Rate").value = "25";
  get("Fit").value = "fill";
  const frame = n => ({width:480,height:480,displayWidth:480,displayHeight:480,
    pixels:n ? blue : red,close(){released.push(n);}});
  class Decoder {
    static isTypeSupported = async type => type === "image/gif";
    tracks = {ready:Promise.resolve(),selectedTrack:{frameCount:2}};
    async decode({frameIndex}) {
      if (failSecond && frameIndex === 1) throw new Error("Failed to decode frame.");
      return {image:frame(frameIndex)};
    }
    close(){released.push("decoder");}
  }
  let sequence = 0;
  const URL = {createObjectURL(file){const url = "blob:"+sequence++; files.set(url,file); return url;},
    revokeObjectURL(url){assert.ok(files.delete(url));}};
  const document = {getElementById:byId,createElement:element};
  const env = {document,URL,Blob,ImageDecoder:animated ? Decoder : undefined,setTimeout,createImageBitmap:async()=>frame(0)};
  runInNewContext(readFileSync(join(__dirname,"elite.js"),"utf8"),env);
  return {get,files,released,downloads,upload:file=>get("File").onchange({target:{files:[file]}})};
}

test("The editor exports a real GIF, can stop playback, and retires files on edits and replacement",async () => {
  const {get,upload,files,released,downloads} = editor();
  assert.equal(get("Make").disabled,true);
  await upload(animation());
  assert.equal(get("Motion").hidden,false);
  assert.equal(get("Last").value,"2");
  await get("Make").onclick();
  const url = get("Save").href;
  assert.deepEqual(inspect(await files.get(url).arrayBuffer()).delays,[4,257]);
  assert.deepEqual(released,[1]);
  get("Play").onclick();
  assert.equal(get("Result").src,url);
  get("Play").onclick();
  assert.equal(get("Preview").hidden,false);
  get("Last").value = "1";
  get("Settings").oninput();
  assert.equal(files.size,0);
  assert.equal(get("Save").hidden,true);
  await get("Make").onclick();
  assert.deepEqual(inspect(await files.get(get("Save").href).arrayBuffer()).delays,[4]);
  assert.equal(get("Play").hidden,true);
  await upload(new Blob([still]));
  assert.equal(get("Motion").hidden,true);
  assert.deepEqual(released,[1,0,"decoder"]);
  assert.equal(files.size,0);
  get("Png").onclick();
  assert.deepEqual(downloads,["noCUE-ELITE-480x480.png"]);
  await get("Make").onclick();
  assert.match(get("Status").textContent,/Still GIF/);
});

test("Cancelling or replacing the file during a conversion cannot publish a stale download",async () => {
  const {get,upload,files} = editor();
  await upload(animation());
  const first = get("Make").onclick();
  assert.equal(get("Settings").disabled,true);
  get("Cancel").onclick();
  await first;
  assert.equal(files.size,0);
  assert.equal(get("Status").textContent,"Cancelled.");
  const second = get("Make").onclick();
  await upload(new Blob([still]));
  await second;
  assert.equal(files.size,0);
  assert.equal(get("Save").hidden,true);
  assert.equal(get("Make").disabled,false);
});

test("Late file reads release their frames without replacing a newer preview",async () => {
  const {get,upload,released} = editor();
  let finish;
  const old = upload({size:5000,arrayBuffer:()=>new Promise(resolve=>{finish=resolve;})});
  await upload(new Blob([still]));
  finish(await animation().arrayBuffer());
  await old;
  assert.equal(get("Motion").hidden,true);
  assert.match(get("Info").textContent,/Still picture/);
  assert.deepEqual(released,[0,"decoder"]);
});

test("An unsupported animation, failed frame or oversized input never becomes a partial download", async () => {
  const {get,upload,files} = editor({failSecond:true});
  await upload(animation());
  await get("Make").onclick();
  assert.equal(files.size,0);
  assert.match(get("Status").textContent,/Failed to decode/);
  await upload({size:32*1024*1024+1,arrayBuffer(){assert.fail("read oversized input");}});
  assert.match(get("Status").textContent,/32 MiB/);
  assert.equal(get("Make").disabled,true);
  const unsupported = editor({animated:false});
  await unsupported.upload(animation());
  assert.match(unsupported.get("Status").textContent,/Edge or Chrome/);
  assert.equal(unsupported.get("Make").disabled,true);
  const broken = editor();
  broken.get("Preview").getContext("2d").drawImage = () => { throw new Error("bad preview"); };
  await broken.upload(animation());
  assert.match(broken.get("Status").textContent,/Could not preview/);
  assert.equal(broken.get("Make").disabled,true);
  assert.deepEqual(broken.released,[0,"decoder"]);
});
