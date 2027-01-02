// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
(() => {
  const byId = id => document.getElementById(id);
  const stage = byId("stage"), ctx = stage.getContext("2d", {alpha:false});
  const W = stage.width, H = stage.height;
  function surface() {
    const canvas = document.createElement("canvas");
    canvas.width = Studio.width;
    canvas.height = Studio.height;
    return canvas.getContext("2d", {alpha:false, willReadFrequently:true});
  }
  const field = surface(), sample = surface();
  const image = field.createImageData(Studio.width, Studio.height);
  const storageKey = "noCUE.studio.v1";
  let remembered;
  try { remembered = localStorage.getItem(storageKey); } catch { /* Private browsing */ }
  let {layers, layout} = Studio.restore(remembered);
  let selected = layers.length - 1, current = 0, zones = [], active = [];
  let devices = null, topology = "", drag = null;
  let live = false, source = null, sending = null, checking = null;
  let clock = null, releaseLock = null, lastFrame = 0;
  let queuedRefresh = null;
  let motion = !window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  let elapsed = 0, last = performance.now(), dirty = true;

  function save() {
    const connected = new Set(zones.map(z => z.id));
    // Remember unplugged devices, without any names, frames or permissions.
    const positions = zones.map(({id, leds, shape, included, reverse, size, angle, x, y}) =>
      ({id, leds, shape, included, reverse, size, angle, x, y}));
    layout = [...positions, ...layout.filter(z => !connected.has(z?.id))].slice(0,256);
    try { localStorage.setItem(storageKey, JSON.stringify({layers, layout})); }
    catch { byId("storage").textContent = "This browser could not save edits. Keep this tab open."; }
    dirty = true;
  }

  function notice(message) {
    byId("notice").hidden = !message;
    byId("notice").textContent = message;
  }

  function unavailable() {
    const needs = Studio.needs(layers);
    if (!devices) return "Enable Dashboard and API in noCUE to connect.";
    if (!devices.lights || !devices.brightness) return "Turn on lights and raise the brightness in the dashboard.";
    if (!active.length) return "Include at least one connected zone to start.";
    if (active.length > Studio.maxZones || active.reduce((sum,z) => sum + z.leds,0) > Studio.maxPixels)
      return "Select up to 64 zones and 16,384 LEDs for live lighting.";
    if (!needs.any) return "Show a layer with opacity above zero.";
    if ((needs.audio || needs.screen) && !source?.ready) return "Choose a source for your reactive layers.";
    return "";
  }

  function status() {
    const needs = Studio.needs(layers);
    const reason = unavailable();
    if (reason && live) stopOutput();
    byId("live").disabled = !live && !!(reason || sending);
    byId("live").textContent = live ? "Stop live lighting" : "Start live lighting";
    byId("live").setAttribute("aria-pressed",String(live));
    byId("state").textContent = live ? "Live" : "Preview";
    byId("state").dataset.live = String(live);
    const lights = active.reduce((sum,z) => sum+z.leds,0);
    byId("summary").textContent = active.length + (active.length === 1 ? " zone" : " zones") +
      " · " + lights.toLocaleString() + (lights === 1 ? " LED" : " LEDs");
    byId("brightness").textContent = !devices ? "" : devices.lights ? devices.brightness + "% brightness" : "Lights off";
    byId("message").textContent = reason || (live ? "Changes are live on the selected zones." :
      "Preview only. Start live lighting to send colours to the selected zones.");
    byId("source").hidden = !needs.audio && !needs.screen;
    byId("source").dataset.on = String(!!source?.ready);
    byId("share").textContent = source ? (source.ready ? "Stop sharing" : "Cancel") : "Choose source";
    byId("sourceTitle").textContent = !source ? "Share a tab, window or display" :
      source.ready ? "Sharing " + (needs.audio ? needs.screen ? "screen and audio" : "audio" : "screen") : "Waiting for permission…";
    byId("sourceDetails").textContent = (needs.audio && !source ? "Choose a tab and enable Share audio. " : "") +
      (!needs.screen ? "Your browser also asks for video. Only audio is analysed. " : "") +
      "The browser processes your selection locally. Only LED colours go to noCUE.";
    byId("pause").textContent = motion ? "Pause motion" : "Resume motion";
    byId("pause").disabled = !hasMotion();
  }

  // Hold a Web Lock only during output to discourage the browser freezing this tab.
  async function holdLiveLock() {
    try {
      if (!navigator.locks) return;
      const held = new Promise(resolve => { releaseLock = resolve; });
      await navigator.locks.request("noCUE-studio-live",{mode:"shared"},() => held);
    } catch { /* Storage permissions may also block Web Locks. */ }
  }

  function startClock() {
    lastFrame = performance.now();
    holdLiveLock();
    // A dedicated timer avoids the long gaps between background page timers.
    try {
      const worker = new Worker("/studio/clock.js");
      clock = worker;
      let polled = lastFrame;
      worker.onmessage = () => {
        if (clock !== worker) return;
        const now = performance.now();
        if (now - polled >= 3500) { polled = now; refresh(); }
        tick();
        if (clock === worker) worker.postMessage(null);
      };
      worker.onerror = () => {
        if (clock !== worker) return;
        worker.terminate();
        clock = null;
      };
    } catch { /* Page timers still work in a visible tab without workers. */ }
  }

  function checkLease() {
    if (live && performance.now() - lastFrame >= 3000) {
      stop("Live lighting was interrupted. Check the connected zones and start live lighting again.");
    }
  }

  function stopOutput() {
    live = false;
    clock?.terminate();
    clock = null;
    releaseLock?.();
    releaseLock = null;
    sending?.abort();
  }

  function stopSharing() {
    if (!source) return;
    const previous = source;
    source = null;
    previous.stream?.getTracks().forEach(track => track.stop());
    if (previous.video) {
      previous.video.srcObject = null;
      sample.clearRect(0,0,Studio.width,Studio.height);
    }
    if (previous.context) previous.context.close().catch(() => {});
    dirty = true;
  }

  function stop(message) {
    stopOutput();
    stopSharing();
    notice(message);
    status();
  }

  // The picker is called only inside the button's click handler. If a request
  // resolves after cancellation or a page change, immediately release its tracks.
  byId("share").onclick = async () => {
    if (source) { stop(""); return; }
    const needs = Studio.needs(layers);
    if (!needs.screen && !needs.audio) return;
    if (!navigator.mediaDevices?.getDisplayMedia) {
      notice("This browser cannot share a display. Try a recent version of Chrome or Edge.");
      return;
    }
    const s = {needs, ready:false};
    source = s;
    notice("");
    status();
    try {
      if (needs.audio) s.context = new AudioContext();
      const stream = await navigator.mediaDevices.getDisplayMedia({video:true, audio:needs.audio});
      if (source !== s) { stream.getTracks().forEach(t => t.stop()); return; }
      s.stream = stream;
      for (const track of stream.getTracks()) {
        track.onended = () => { if (source === s) stop("Sharing ended. Choose a source to resume."); };
      }
      if (needs.audio && !stream.getAudioTracks().length) {
        stop("No sound was shared. Choose a tab with Share audio switched on.");
        return;
      }
      if (needs.screen) {
        s.video = document.createElement("video");
        s.video.muted = true;
        s.video.playsInline = true;
        s.video.srcObject = stream;
        await s.video.play();
        if (source !== s) return;
      }
      if (needs.audio) {
        s.analyser = s.context.createAnalyser();
        s.analyser.fftSize = 2048;
        s.analyser.smoothingTimeConstant = 0.77;
        s.bytes = new Uint8Array(s.analyser.frequencyBinCount);
        s.input = s.context.createMediaStreamSource(stream);
        s.input.connect(s.analyser);
        await s.context.resume();
        if (source !== s) return;
      }
      s.ready = true;
      status();
    } catch {
      if (source === s) stop("Sharing did not start. Check your browser permissions or choose another source.");
    }
  };

  function upload() {
    if (!live || checking || sending || unavailable()) return;
    lastFrame = performance.now();
    const controller = new AbortController();
    sending = controller;
    const timer = setTimeout(() => controller.abort(), 2200);
    (async () => {
      try {
        const response = await fetch("/api/studio", {
          method:"POST", signal:controller.signal, redirect:"error",
          headers:{"Content-Type":"application/json","X-noCUE":"studio"},
          body:JSON.stringify(Studio.packet(image.data, active))
        });
        if (!response.ok || (await response.json()).ok !== true) throw Error("Frame rejected");
      } catch {
        if (live) stop("Live lighting stopped. Check noCUE and refresh the connected zones.");
      } finally {
        clearTimeout(timer);
        sending = null;
        if (!live) status();
        if (queuedRefresh !== null) {
          const manual = queuedRefresh;
          queuedRefresh = null;
          refresh(manual);
        }
      }
    })();
  }

  byId("live").onclick = () => {
    if (live) { stop(""); return; }
    if (unavailable() || sending) return;
    notice("");
    live = true;
    startClock();
    dirty = true;
    status();
  };
  byId("pause").onclick = () => { motion = !motion; status(); };
  window.addEventListener("pagehide", () => {
    queuedRefresh = null;
    checking?.abort();
    stop("");
  });

  function mapZones() {
    active = zones.filter(z => z.included);
    for (const z of active) z.positions ??= Studio.points(z);
    dirty = true;
    status();
  }

  async function refresh(manual = false) {
    if (checking) return;
    if (sending) { queuedRefresh = manual || !!queuedRefresh; return; }
    const controller = new AbortController();
    checking = controller;
    byId("refresh").disabled = true;
    const timer = setTimeout(() => controller.abort(), 2500);
    try {
      const response = await fetch("/api/studio", {signal:controller.signal, redirect:"error"});
      if (!response.ok) throw Error("Disconnected");
      const next = Studio.inventory(await response.json());
      const key = JSON.stringify(next.zones.map(z => [z.id,z.leds,z.name]));
      if (!devices || manual) notice("");
      if (key !== topology) {
        if (live) stop("The connected zones changed. Check the map before restarting.");
        const previous = zones[current]?.id;
        zones = Studio.arrange(next.zones,layout);
        current = Math.max(0,zones.findIndex(z => z.id === previous));
        topology = key;
        drag = null;
        zoneList();
        mapZones();
      }
      devices = next;
      if (live && (!devices.lights || !devices.brightness)) stop("Lighting was disabled in noCUE.");
      byId("empty").textContent = "No controllable lighting zones are connected.";
    } catch {
      devices = null;
      topology = "";
      zones = active = [];
      drag = null;
      stop("Waiting for noCUE. Check Dashboard and API in Settings.");
      byId("empty").textContent = "The lighting service is unavailable.";
      zoneList();
      dirty = true;
    } finally {
      clearTimeout(timer);
      checking = null;
      byId("refresh").disabled = false;
      status();
    }
  }

  function setSlider(id, value, unit) {
    const slider = byId(id);
    slider.value = value;
    slider.parentElement.querySelector("output").value = value + unit;
  }

  function zoneList() {
    byId("zoneEditor").hidden = !zones.length;
    byId("empty").hidden = !!zones.length;
    byId("zone").replaceChildren(...zones.map((z,i) => new Option(
      (i+1) + " · " + z.name + " · " + z.leds + (z.leds === 1 ? " LED" : " LEDs") +
        (z.included ? "" : " · Off"), i)));
    selectZone(current);
  }

  function selectZone(i) {
    current = i;
    dirty = true;
    const z = zones[i];
    if (!z) return;
    byId("zone").value = String(i);
    byId("shape").value = z.shape;
    byId("reverse").checked = z.reverse;
    byId("included").checked = z.included;
    for (const key of ["size","x","y"]) setSlider(key,z[key],"%");
    setSlider("rotation",z.angle,"°");
  }
  byId("zone").onchange = e => selectZone(Number(e.target.value));
  for (const id of ["shape","rotation","x","y","size","included","reverse"]) {
    byId(id).oninput = ({target}) => {
      const z = zones[current];
      if (!z) return;
      if (id === "included" && target.checked && !z.included &&
          (active.length >= Studio.maxZones || active.reduce((n,item) => n+item.leds,z.leds) > Studio.maxPixels)) {
        target.checked = false;
        notice("A frame can contain up to 64 zones and 16,384 LEDs. Exclude another zone first.");
        return;
      }
      if (id === "included") notice("");
      z[id === "rotation" ? "angle" : id] = target.type === "checkbox" ? target.checked :
        id === "shape" ? target.value : Number(target.value);
      z.positions = Studio.points(z);
      if (id === "included") { zoneList(); mapZones(); }
      else selectZone(current);
      save();
    };
  }
  function move(x, y) {
    const z = zones[current];
    z.x = Math.max(0, Math.min(100, Math.round(x)));
    z.y = Math.max(0, Math.min(100, Math.round(y)));
    z.positions = Studio.points(z);
    selectZone(current);
    save();
  }
  function pointer(e) {
    const bounds = stage.getBoundingClientRect();
    return [(e.clientX - bounds.left) * 100 / bounds.width, (e.clientY - bounds.top) * 100 / bounds.height];
  }
  stage.onpointerdown = e => {
    if (!e.isPrimary || e.button !== 0 || !zones.length) return;
    const [x,y] = pointer(e);
    let nearest = -1, best = 24 * 100 / stage.clientWidth;
    zones.forEach((z,i) => {
      const d = Math.hypot(z.x - x,(z.y - y) * H/W);
      if ((z.included || i === current) && d <= best) { best = d; nearest = i; }
    });
    if (nearest === -1) return;
    selectZone(nearest);
    drag = {id:e.pointerId, dx:zones[nearest].x-x, dy:zones[nearest].y-y};
    stage.setPointerCapture(e.pointerId);
  };
  stage.onpointermove = e => {
    if (drag?.id !== e.pointerId) return;
    const [x,y] = pointer(e);
    move(x + drag.dx, y + drag.dy);
  };
  stage.onlostpointercapture = () => { drag = null; };
  stage.onkeydown = e => {
    const z = zones[current];
    if (!z || !["ArrowUp","ArrowDown","ArrowLeft","ArrowRight"].includes(e.key)) return;
    e.preventDefault();
    const n = e.shiftKey ? 5 : 1;
    move(z.x + (e.key === "ArrowRight" ? n : e.key === "ArrowLeft" ? -n : 0),
      z.y + (e.key === "ArrowDown" ? n : e.key === "ArrowUp" ? -n : 0));
  };

  function drawZone(z, index, picked) {
    z.positions ??= Studio.points(z);
    const size = Math.min(30, Math.max(15, 13 * W / stage.clientWidth));
    if (z.included) {
      const r = Math.min(11, Math.max(3, W * z.size / 100 / z.leds * (z.shape === "strip" ? 0.45 : 1.2)));
      // A dense strip can have thousands of LEDs. Decimate only the drawn
      // markers. The packet still samples and transmits every position.
      const stride = Math.ceil(z.positions.length / 384);
      for (let i = 0; i < z.positions.length; i+=stride) {
        const point = z.positions[i];
        const offset = Studio.pixel(point.x, point.y);
        const rgb = image.data;
        ctx.fillStyle = "rgb(" + rgb[offset] + "," + rgb[offset+1] + "," + rgb[offset+2] + ")";
        ctx.strokeStyle = "#10141bdd";
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        ctx.arc(point.x * W, point.y * H, r, 0, 2*Math.PI);
        ctx.fill();
        ctx.stroke();
      }
    }
    const x = Math.max(size+2,Math.min(W-size-2,z.x * W/100));
    const y = Math.max(size+2,Math.min(H-size-2,z.y * H/100));
    ctx.beginPath();
    ctx.arc(x, y, size, 0, 2*Math.PI);
    ctx.fillStyle = picked ? "#7ce6cc" : "#121923";
    ctx.strokeStyle = picked ? "#10141b" : "#f4f7fa77";
    ctx.lineWidth = 2;
    ctx.fill();
    ctx.stroke();
    ctx.font = "bold " + Math.round(size * 0.88) + "px Segoe UI, sans-serif";
    ctx.textBaseline = "middle";
    ctx.textAlign = "center";
    ctx.fillStyle = picked ? "#10141b" : "#f4f7fa";
    ctx.fillText(String(index+1),x,y);
  }

  function draw() {
    let screen, bands;
    if (source?.ready) {
      if (source.video) {
        sample.drawImage(source.video,0,0,Studio.width,Studio.height);
        screen = sample.getImageData(0,0,Studio.width,Studio.height).data;
      }
      if (source.analyser) {
        source.analyser.getByteFrequencyData(source.bytes);
        bands = Studio.analyse(source.bytes, source.context.sampleRate);
      }
    }
    Studio.paint(image.data, layers, elapsed, screen, bands);
    field.putImageData(image,0,0);
    ctx.drawImage(field.canvas,0,0,W,H);
    ctx.fillStyle = "#080d17a0";
    ctx.fillRect(0,0,W,H);
    ctx.fillStyle = "#ffffff30";
    for (let x=30; x<W; x+=30) for (let y=30; y<H; y+=30) ctx.fillRect(x,y,2,2);
    zones.forEach((z,i) => { if (i !== current && z.included) drawZone(z,i,false); });
    if (zones[current]) drawZone(zones[current],current,true);
    dirty = false;
  }

  function edit() {
    if (source) {
      const changed = Studio.needs(layers);
      if (changed.screen !== source.needs.screen || changed.audio !== source.needs.audio) {
        stop("Capture requirements changed. Choose a source again if needed.");
      }
    }
    save();
    status();
  }
  function stack(focus = false) {
    const n = layers.length;
    byId("count").textContent = n + " of " + Studio.maxLayers;
    byId("add").disabled = n >= Studio.maxLayers;
    byId("raise").disabled = selected >= n-1;
    byId("lower").disabled = selected === 0;
    byId("remove").disabled = n <= 1;
    const rows = layers.map((l,i) => {
      const row = document.createElement("div");
      row.className = "layer";
      row.dataset.selected = String(i === selected);
      const toggle = document.createElement("input");
      toggle.type = "checkbox";
      toggle.checked = l.visible;
      toggle.setAttribute("aria-label","Show " + Studio.effects[l.kind] + ", layer " + (i+1));
      toggle.onchange = () => { l.visible = toggle.checked; edit(); };
      const choose = document.createElement("button");
      choose.textContent = (i+1) + " · " + Studio.effects[l.kind];
      choose.setAttribute("aria-pressed",String(i === selected));
      choose.onclick = () => { selected = i; stack(true); };
      const opacity = document.createElement("small");
      opacity.textContent = l.opacity + "%";
      row.append(toggle,choose,opacity);
      return row;
    });
    byId("stack").replaceChildren(...rows.reverse());
    if (focus) byId("stack").querySelector("[aria-pressed=true]").focus();
    const l = layers[selected];
    for (const id of ["kind","blend","from","to"]) byId(id).value = l[id];
    for (const id of ["opacity","angle","speed"]) setSlider(id,l[id],id === "angle" ? "°" : id === "opacity" ? "%" : "");
    byId("palette").hidden = l.kind === "screen";
    byId("to").parentElement.hidden = ["solid","bass"].includes(l.kind);
    byId("speed").parentElement.hidden = !["wave","pulse"].includes(l.kind);
    byId("angle").parentElement.hidden = !["wave","gradient"].includes(l.kind);
  }

  for (const [id,title] of Object.entries(Studio.effects)) {
    byId("kind").append(new Option(title,id));
    byId("effect").append(new Option(title,id));
  }
  for (const id of ["kind","blend","from","to","opacity","speed","angle"]) {
    byId(id).oninput = ({target}) => {
      layers[selected][id] = target.type === "range" ? Number(target.value) : target.value;
      if (id === "kind") stack();
      if (target.type === "range") {
        setSlider(id,target.value,id === "angle" ? "°" : id === "opacity" ? "%" : "");
        if (id === "opacity") byId("stack").querySelector("[data-selected=true] small").textContent = target.value + "%";
      }
      edit();
    };
  }
  byId("add").onclick = () => {
    if (layers.length >= Studio.maxLayers) return;
    const kind = byId("effect").value;
    layers.push(Studio.layer({kind,opacity:["screen","spectrum","bass"].includes(kind) ? 100 : 60}));
    selected = layers.length - 1;
    stack();
    edit();
  };
  byId("remove").onclick = () => {
    if (layers.length <= 1) return;
    layers.splice(selected,1);
    selected = Math.min(selected, layers.length - 1);
    stack();
    edit();
  };
  for (const [id,delta] of [["raise",1],["lower",-1]]) {
    byId(id).onclick = () => {
      const next = selected + delta;
      if (!layers[next]) return;
      [layers[next],layers[selected]] = [layers[selected],layers[next]];
      selected = next;
      stack();
      edit();
    };
  }

  function hasMotion() {
    return layers.some(l => l.visible && l.opacity && ["pulse","wave"].includes(l.kind));
  }

  // One write at a time. A slow service drops frames rather than queuing them.
  function tick() {
    checkLease();
    const now = performance.now();
    const animated = motion && hasMotion();
    if (animated) elapsed += Math.min(0.25,(now-last)/1000);
    last = now;
    if (dirty || animated || source?.ready) {
      try { draw(); }
      catch { stop("The preview stopped. Check the shared source and try again."); return; }
    }
    upload();
  }
  stack();
  status();
  refresh();
  byId("refresh").onclick = () => refresh(true);
  window.addEventListener("resize", () => { dirty = true; });
  document.addEventListener("visibilitychange",checkLease);
  setInterval(() => { if (!clock) tick(); },84);
  setInterval(() => { if (!clock) return refresh(); checkLease(); },3500);
  tick();
})();
