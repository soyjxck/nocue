// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
const byId = id => document.getElementById(id);
const load = (key, fallback) => { try { return localStorage.getItem(key) || fallback; } catch { return fallback; } };
const save = (key, value) => { try { localStorage.setItem(key, value); } catch { /* Private browsing */ } };
const profiles = {
  system: ["cooler.coolant","cpu.temperature","gpu.temperature","cooler.pump.rpm","cpu.load","memory.load"],
  cooling: ["cooler.coolant","cooler.pump.rpm","fan0","fan1","fan2","fan3"],
  performance: ["cpu.load","gpu.load","memory.load","cpu.power","gpu.power","gpu.clock"]
};
const units = {temperature:"°C",load:"%",speed:"RPM",power:"W",clock:"MHz",voltage:"V",current:"A",battery:"%"};
const view = byId("layout"), scene = byId("scene"), statusLine = byId("status");
let data = null, lastOptions = "", lastScenes = "", changing = false;
let fahrenheit = load("units","C") === "F";
let notice = "";
let previousControls = "";
view.value = load("layout","auto");
if (!view.value) view.value = "auto";
const tiles = profiles.system.map((key, i) => {
  const el = byId("tile").content.firstElementChild.cloneNode(true);
  const pick = el.querySelector("select");
  pick.setAttribute("aria-label", "Reading " + (i + 1));
  pick.onchange = () => { save("tile"+i,pick.value); draw(); };
  byId("grid").append(el);
  return {el,pick,key,points:[],previous:""};
});
function reading(sensor) {
  if (!Number.isFinite(sensor?.value)) return ["—",""];
  if (sensor.kind === "switch") return [sensor.value ? "On" : "Off",""];
  const degrees = sensor.kind === "temperature";
  const us = degrees && fahrenheit;
  const precision = ["voltage","current"].includes(sensor.kind) ? 2 : degrees ? 1 : 0;
  return [(us ? sensor.value * 1.8 + 32 : sensor.value).toFixed(precision), us ? "°F" : units[sensor.kind] || ""];
}
function table(id, rows) {
  byId(id).replaceChildren(...(rows.length ? rows : [["None connected",""]]).map(row => {
    const el = document.createElement("div");
    el.className = "row";
    for (const text of row) {
      const span = document.createElement("span");
      span.textContent = text;
      el.append(span);
    }
    return el;
  }));
}
function describeRule(rule) {
  if (rule.kind === "rpm") return (rule.targetRpm ?? "—") + " RPM";
  if (rule.kind === "fixed") return rule.percent + "%";
  const sensor = data?.sensors.find(s => s.key === rule.sensor)?.name || rule.sensor;
  const points = rule.points.map(p => p.temperature + "°C → " + p.percent + "%");
  return sensor + " · " + points.join(" / ");
}
async function loadProfiles() {
  const catalog = byId("catalog");
  if (!catalog.open) return;
  byId("rules").textContent = "Loading profiles…";
  try {
    const response = await fetch("/api/profiles", {signal:AbortSignal.timeout(3000)});
    if (!response.ok) throw new Error();
    const rows = await response.json();
    if (!data || !catalog.open) return;
    table("rules",rows.map(p => [
      p.name + (p.builtIn ? " · Built in" : " · Custom") + " · Group rules " + p.groupRules + " · Overrides " + p.overrides,
      "Pump · " + describeRule(p.pump), "Fans · " + describeRule(p.fans)
    ]));
  } catch { byId("rules").textContent = "Couldn’t load profiles. Close and reopen to try again."; }
}
function drawZone() {
  const zone = data?.zones?.find(z => z.id === byId("zone").value);
  if (!zone) return;
  const effects = data.controls.effects;
  const inherited = effects.find(e => e.id === zone.inherited)?.name || zone.inherited;
  const list = byId("zoneEffect");
  list.replaceChildren(new Option("Inherit · " + inherited,""),...effects.map(e => new Option(e.name,e.id)));
  list.value = zone.effect || "";
}
function drawSettings() {
  const {controls, lcd, settings, zones} = data;
  const effective = controls.profiles.find(p => p.id === data.profile)?.name || data.profile || "—";
  byId("effective").textContent = "Active profile · " + effective +
    " · Scenes and zone effects can override your defaults. The app’s unit is separate from this browser.";
  for (const key of ["profile","effect"]) {
    byId(key).replaceChildren(...controls[key+"s"].map(item=>new Option(item.name,item.id)));
  }
  for (const key of ["profile","lights","effect","brightness"]) byId(key).value=String(controls[key]);
  byId("level").value=controls.brightness+"%";
  for (const key of ["fahrenheit","speed","reverse"]) byId(key).value = String(settings[key]);
  byId("color").value = settings.colors[0] || "#ffffff";
  byId("speedLevel").value = settings.speed+"%";
  byId("speedField").hidden = !settings.hasSpeed;
  byId("reverseField").hidden = !settings.hasDirection;
  byId("display").hidden = false;
  byId("overrides").textContent = "Screens with individual settings keep them · " + lcd.overrides;
  const faces = new Map([["gauge","Gauge"],["dual","Dual reading"],["clock","Clock"]]);
  const face = byId("lcdFace");
  face.replaceChildren(...Array.from(faces,([key,label]) => new Option(label,key)));
  if (!faces.has(lcd.face)) {
    const other = new Option("From app · " + lcd.face, lcd.face);
    other.disabled = true;
    face.append(other);
  }
  face.value = lcd.face;
  byId("lcd").value = String(lcd.enabled);
  byId("lcdClock24").value = String(lcd.clock24);
  byId("lcdRotation").value = String(lcd.rotation);
  byId("lcdBrightness").value = String(lcd.brightness);
  byId("lcdLevel").value = lcd.brightness + "%";
  byId("zonePanel").hidden = !zones.length;
  const picker = byId("zone"), current = picker.value;
  picker.replaceChildren(...zones.map(z => new Option(z.name + " · " + z.leds + " LEDs", z.id)));
  if (zones.some(z => z.id === current)) picker.value = current;
  drawZone();
}
// The EDGE is a Windows monitor. Only the readings grid follows its appearance settings.
// Keep warnings, controls and the layout picker legible at every brightness.
function applyEdge(edge) {
  const grid = byId("grid");
  grid.style.filter = edge ? "contrast(" + (edge.contrast ?? 100) + "%) brightness(" + (edge.brightness ?? 100) + "%)" : "";
  const requested = Number(edge?.columns);
  const columns = [2,3,6].includes(requested) && window.innerWidth >= requested * 180 ? requested : 0;
  grid.style.gridTemplateColumns = columns ? "repeat(" + columns + ",minmax(0,1fr))" : "";
  // The wide-screen stylesheet normally gives each tile a full row's height.
  const rows = columns ? tiles.length / columns : 1;
  const compact = rows > 1;
  for (const {el} of tiles) {
    el.style.minHeight = compact ? "max(140px,calc((100dvh - 140px - 6 * var(--gap)) / " + rows + "))" : "";
    el.style.padding = compact ? "clamp(8px,1.5vh,18px)" : "";
    el.querySelector("strong").style.fontSize = compact ? "clamp(2rem,min(14cqw," + (18 / rows) + "vh),5rem)" : "";
    const chart = el.querySelector("svg");
    chart.style.height = compact ? "max(24px," + (12 / rows) + "vh)" : "";
    chart.style.display = edge?.charts === false ? "none" : "";
  }
}
function draw(sample = false) {
  byId("clock").textContent = new Date().toLocaleTimeString([], {hour:"2-digit",minute:"2-digit"});
  byId("units").textContent = fahrenheit ? "°F" : "°C";
  const cooling = data?.cooling;
  statusLine.textContent = !data ? "Offline" : cooling === "normal" ? "Cooling normally" :
    cooling === "disconnected" ? "No cooler" : "Cooling " + cooling;
  statusLine.dataset.warning = !data || ["critical","failsafe","blocked"].includes(cooling);
  const alert = byId("alert");
  alert.textContent = !data ? "Waiting for noCUE. Check Dashboard and API in Settings." :
    [notice,...data.alerts.map(a=>a.message)].filter(Boolean).join(" · ");
  alert.hidden = !alert.textContent;
  const layout = view.value === "auto" ? (data?.preset || "system") : view.value;
  applyEdge(view.value === "auto" && data?.preset ? data.edge : null);
  const custom = layout === "custom";
  const sensors = [...(data?.sensors || [])];
  for (const [i,c] of (data?.channels || []).filter(c=>c.kind==="fan").entries()) {
    sensors.push({key:"fan"+i,name:c.name,kind:"speed",value:c.rpm});
  }
  if (custom && data) sensors.push(...(globalThis.edgeWidgets?.sources(data) || []));
  const lookup = new Map(sensors.map(s=>[s.key,s]));
  const options = JSON.stringify(sensors.map(s=>[s.key,s.name]));
  const preset = Object.hasOwn(profiles, layout) ? profiles[layout] : profiles.system;
  const selected = preset.map((key,i)=>custom ? load("tile"+i,key) : key);
  const spare = sensors.filter(s=>!selected.includes(s.key) && Number.isFinite(s.value));
  tiles.forEach(({el,pick,key,points},i)=>{
    const id = selected[i];
    const sensor = lookup.get(id) || (!custom && spare.shift());
    const current = sensor?.key || id;
    if (options !== lastOptions) {
      pick.replaceChildren(...sensors.map(s=>new Option(s.name,s.key)));
    }
    if (tiles[i].previous !== current) points.length = 0;
    tiles[i].previous = current;
    const title = el.querySelector("h2");
    title.hidden = custom && !!data;
    title.textContent = sensor?.name || (data ? "No reading" : "Offline");
    pick.hidden = !title.hidden;
    if (pick.value !== current) pick.value = current;
    const [value,unit] = reading(sensor);
    el.querySelector("strong").textContent=value;
    el.querySelector("small").textContent=unit;
    if (!Number.isFinite(sensor?.value)) points.length=0;
    else if (sample) {
      points.push(sensor.value);
      if (points.length>60) points.shift();
    }
    const lo=Math.min(...points), span=Math.max(1,Math.max(...points)-lo);
    el.querySelector("polyline").setAttribute("points",points.map((n,j)=>
      (300-(points.length-j-1)*300/59)+","+(60-(n-lo)*55/span)).join(" "));
  });
  lastOptions=options;
  globalThis.edgeWidgets?.apply({tiles, layout, fahrenheit, data, draw});
  const nextScenes=JSON.stringify(data?.scenes);
  if (!changing && lastScenes!==nextScenes) {
    lastScenes=nextScenes;
    scene.hidden=!data?.scenes.length;
    scene.replaceChildren(new Option("No scene",""),...(data?.scenes || []).map(s=>new Option(s.name,s.id)));
    scene.value=data?.scenes.findLast(s=>s.active)?.id || "";
  }
  if (!byId("more").hidden) {
    const controls=data?.controls;
    byId("controls").hidden=!controls;
    const signature=JSON.stringify([controls,data?.profile,data?.lcd,data?.settings,data?.zones]);
    if (!controls) {
      byId("display").hidden = byId("zonePanel").hidden = true;
      byId("catalog").open = false;
      previousControls = "";
    }
    if (controls && !changing && previousControls!==signature) {
      previousControls=signature;
      drawSettings();
    }
    table("channels",(data?.channels || []).map(c=>[c.name,(c.rpm??"—")+" RPM · "+(c.duty??"—")+"%"]));
    table("devices",(data?.devices || []).map(d=>[d.name,d.connected ? d.firmware || "Connected" : "Offline"]));
    table("sensors",(data?.sensors || []).map(s=>[s.name,reading(s).join(" ")]));
  }
}
async function refresh() {
  try {
    const res=await fetch("/api/state",{signal:AbortSignal.timeout(3000)});
    data=res.ok ? await res.json() : null;
  } catch { data=null; }
  draw(true);
  setTimeout(refresh,1000);
}
view.onchange=()=>{save("layout",view.value);draw();};
byId("units").onclick=()=>{fahrenheit=!fahrenheit;save("units",fahrenheit?"F":"C");draw();};
byId("details").onclick=()=>{
  const more=byId("more");
  more.hidden=!more.hidden;
  byId("details").setAttribute("aria-expanded",String(!more.hidden));
  draw();
  if (!more.hidden) more.scrollIntoView({block:"nearest"});
};
byId("expand").onclick=async()=>{
  try { if (document.fullscreenElement) await document.exitFullscreen(); else await document.documentElement.requestFullscreen(); }
  catch { notice="Use your browser’s full screen command."; draw(); }
};
document.onfullscreenchange=()=>{byId("expand").textContent=document.fullscreenElement?"Exit full screen":"Full screen";};
async function change(endpoint,body) {
  if (changing || !data?.controls) return;
  changing=true;
  scene.disabled=true;
  const elements=byId("more").querySelectorAll("select, input, button");
  elements.forEach(el=>el.disabled=true);
  try {
    const response=await fetch("/api/"+endpoint,{method:"POST",signal:AbortSignal.timeout(4000),
      headers:{"Content-Type":"application/json","X-noCUE":endpoint},body:JSON.stringify(body)});
    if (!response.ok) throw new Error();
    notice="";
  } catch { notice="Couldn’t save that change. Check the service and try again."; }
  changing=false;
  scene.disabled=false;
  elements.forEach(el=>el.disabled=false);
  lastScenes="";
  previousControls="";
}
scene.onchange=()=>change("scene",{id:scene.value || null});
byId("catalog").ontoggle=loadProfiles;
byId("profile").onchange=e=>change("control",{profile:e.target.value});
byId("effect").onchange=e=>change("control",{effect:e.target.value});
for (const key of ["lights","lcd","lcdClock24","reverse","fahrenheit"]) {
  byId(key).onchange=e=>change("control",{[key]:e.target.value==="true"});
}
for (const [key,output] of [["brightness","level"],["speed","speedLevel"],["lcdBrightness","lcdLevel"]]) {
  byId(key).oninput=e=>{byId(output).value=e.target.value+"%";};
  byId(key).onchange=e=>change("control",{[key]:Number(e.target.value)});
}
byId("lcdRotation").onchange=e=>change("control",{lcdRotation:Number(e.target.value)});
byId("lcdFace").onchange=e=>change("control",{lcdFace:e.target.value});
byId("color").onchange=e=>change("control",{color:e.target.value});
byId("zone").onchange=drawZone;
byId("identify").onclick=()=>change("zone",{action:"identify",id:byId("zone").value});
byId("zoneEffect").onchange=e=>{
  const effect=e.target.value, id=byId("zone").value;
  return change("zone",effect ? {action:"set",id,effect} : {action:"inherit",id});
};
refresh();
