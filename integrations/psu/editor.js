// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const byId = id => document.getElementById(id);
const number = id => byId(id).valueAsNumber;
const show = (id, text) => { byId(id).textContent = text; };
const percent = value => value === null ? "—" : value + "%";
const example = "30:40,45:70,60:100";

let curve = [], fitted = [], rows = [];
let base = fanDefaults;
let active = false;
let revision = 0;

function plot(hot, target, request) {
  const svg = byId("plot");
  svg.replaceChildren();
  function draw(tag, attributes, text) {
    const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
    if (text) node.textContent = text;
    svg.append(node);
  }
  const max = Math.max(80, hot || 0, curve.at(-1)?.c || 0);
  const step = Math.ceil(max / 40) * 10;
  const x = c => 54 + c * 466 / (step * 4);
  const y = speed => 205 - (speed - 30) * 2.65;
  for (const d of [30, 50, 75, 100]) {
    draw("line", {x1: 54, x2: 520, y1: y(d), y2: y(d)});
    draw("text", {x: 44, y: y(d) + 5, "text-anchor": "end"}, d + "%");
  }
  for (let c = 0; c <= 4 * step; c += step) {
    draw("text", {x: x(c), y: 231, "text-anchor": "middle"}, c + "°");
  }
  if (!curve.length) return;
  function line(points, name) {
    const path = [{c: 1, percent: points[0].percent}, ...points, {c: Math.min(150, step * 4), percent: 100}];
    draw("polyline", {points: path.map(p => x(p.c) + "," + y(p.percent)).join(" "), class: name});
  }
  line(curve, "psu");
  line(fitted, "case");
  for (const point of curve) draw("circle", {cx: x(point.c), cy: y(point.percent), r: 5});
  if (target !== null) {
    draw("line", {x1: x(hot), x2: x(hot), y1: y(30), y2: y(target), class: "guide"});
    draw("circle", {cx: x(hot), cy: y(target), r: 7, class: "current"});
    draw("circle", {cx: x(hot), cy: y(request), r: 10, class: "demand"});
  }
}

function sample() {
  return {
    pid: byId("model").value, manual: byId("mode").value === "manual",
    vrm: number("vrm"), air: number("air"), rpm: number("rpm"), duty: number("fixed"),
    recheck: byId("recheck").checked ? {vrm: number("vrm2"), air: number("air2")} : null,
    fault: byId("fault").value
  };
}

function preview() {
  const input = sample();
  const {hot, target, next, ready, message} = simulate(curve, input, active);
  const emergency = input.fault === "critical";
  const request = fitted.length ? airflow(fitted, hot, emergency) : null;
  show("hot", hot === null ? "—" : hot + " °C");
  show("target", percent(target));
  show("case-target", percent(request));
  show("probe-note", hot === null ? "Fan Control requests full case airflow without both probes. Use a VRM reading of 1–150 °C and a case reading of 1–125 °C." :
    emergency ? "A critical alert sends the case fan request to 100%." :
    "The hotter probe sets the target. A fraction rounds up to the next whole percent.");
  plot(hot, target, request);
  byId("mode-field").hidden = byId("mode").disabled = input.pid === "AXi";
  byId("manual").hidden = !input.manual || input.pid === "AXi";
  byId("second").hidden = !input.recheck;
  byId("start").disabled = !ready;
  byId("start").hidden = active;
  byId("step").hidden = byId("stop").hidden = !active;
  show("tracking", active ? "Tracking" : "Off");
  show("result-label", active ? "Request after next poll" : "Existing request");
  show("next", percent(next));
  show("reason", message);
}

function clearSession() {
  active = false;
  byId("history").replaceChildren();
}

function reset() {
  clearSession();
  const initial = {vrm: 40, air: 34, vrm2: 35, air2: 30, model: "1C0D", mode: "auto", fixed: 50, rpm: 968, fault: "none"};
  for (const [id, value] of Object.entries(initial)) byId(id).value = value;
  byId("recheck").checked = false;
  for (const id of ["vrm", "air"]) byId(id + "-slider").value = initial[id];
  preview();
}

function record(message) {
  const log = byId("history");
  const item = document.createElement("li");
  item.textContent = message;
  log.prepend(item);
  if (log.children.length > 4) log.lastElementChild.remove();
}

function advance() {
  if (!active) return;
  const result = simulate(curve, sample(), true);
  const title = result.hot === null ? "No reading" : result.hot + " °C";
  record(title + " · Request " + percent(result.next) + " · " + result.message);
  byId("fixed").value = result.next ?? "";
  active = result.active;
  preview();
}

function edit(text, redraw = true) {
  revision++;
  clearSession();
  let error = "";
  try {
    curve = parseCurve(text);
  } catch (problem) {
    error = problem.message;
    curve = [];
  }
  fitted = caseCurve(curve);
  if (byId("text").value !== text) byId("text").value = text;
  byId("text").setAttribute("aria-invalid", String(!!error));
  show("curve-error", error || (!curve.length ? "Curve cleared. Load the example or enter points to start again." : ""));
  byId("copy").disabled = byId("export").disabled = !curve.length;
  byId("save").disabled = !!error;
  byId("add").disabled = !curve.length || curve.length >= 8;
  show("file-status", "");
  show("export-status", "");
  show("case-points", curveText(fitted));
  show("fit", !curve.length ? "Enter a valid curve to prepare a profile." :
    fitted === curve ? "All four points fit the plugin exactly." :
    "Fitted to four points ending at 100% by 70 °C. The dashed curve can request more airflow. Check it before saving.");
  describeProfile();
  if (redraw) drawRows();
  preview();
}

function describeProfile() {
  show("base", (base === fanDefaults ? "Built-in" : "Imported") + " coolant curve · " +
    base.holdSeconds + " s hold · " + base.fanFloor + "% minimum for the highest fan request.");
}

function drawRows() {
  const panel = byId("points");
  panel.replaceChildren();
  rows = curve.map((point, i) => {
    const row = document.createElement("div");
    row.className = "point";
    const label = document.createElement("span");
    label.textContent = String(i + 1);
    row.append(label);
    function field(name, value, min, max) {
      const input = document.createElement("input");
      input.type = "number";
      input.value = value;
      input.min = min;
      input.max = max;
      input.required = true;
      input.setAttribute("aria-label", "Point " + (i + 1) + " " + name);
      input.addEventListener("input", () => {
        const text = rows.map(fields => fields.c.value + ":" + fields.percent.value).join(",");
        edit(text, false);
      });
      row.append(input);
      return input;
    }
    const c = field("temperature in °C", point.c, 1, 125);
    const speed = field("duty in percent", point.percent, 30, 100);
    speed.readOnly = i === curve.length - 1;
    const remove = document.createElement("button");
    remove.type = "button";
    remove.textContent = "−";
    remove.disabled = curve.length <= 2;
    remove.setAttribute("aria-label", "Remove point " + (i + 1));
    remove.addEventListener("click", () => {
      const remaining = rows.filter((_, index) => index !== i);
      const text = remaining.map((r, j) => r.c.value + ":" + (j === remaining.length - 1 ? 100 : r.percent.value));
      edit(text.join(","));
    });
    row.append(remove);
    panel.append(row);
    return {c, percent: speed};
  });
}

function addPoint() {
  if (!curve.length || curve.length >= 8) return;
  let gap = 1, c = null;
  for (let i = 1; i < curve.length; i++) {
    const span = curve[i].c - curve[i - 1].c;
    if (span > gap) {
      gap = span;
      c = curve[i - 1].c + Math.floor(span / 2);
    }
  }
  // Consecutive temperatures still leave room at one of the endpoints.
  if (c === null) c = curve[0].c > 1 ? curve[0].c - 1 : curve.at(-1).c + 1;
  const points = [...curve, {c, percent: duty(curve, c)}].sort((a, b) => a.c - b.c);
  edit(curveText(points));
  rows[points.findIndex(p => p.c === c)].c.focus();
}

function save(name, data) {
  const link = document.createElement("a");
  link.download = name;
  link.href = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], {type: "application/json"}));
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 30000);
}

async function load(event) {
  const file = event.target.files[0];
  if (!file) return;
  event.target.value = "";
  const current = ++revision;
  const onlyBase = event.target === byId("base-file");
  if (!onlyBase) {
    clearSession();
    preview();
  }
  try {
    if (file.size > 4096) throw new Error();
    const raw = await file.text();
    if (current !== revision) return;
    const {text, profile} = openProfile(raw);
    if (onlyBase && !profile) throw new Error();
    if (profile) base = profile;
    if (onlyBase) {
      describeProfile();
      show("export-status", "Kept the profile’s coolant curve, hold and fan minimum. Your PSU curve is unchanged.");
      return;
    }
    edit(text);
    show("file-status", profile ? "Opened the Fan Control profile." : "Opened the noCUE curve.");
  } catch {
    if (current !== revision) return;
    if (onlyBase) show("export-status", "Could not read the profile. Choose a Fan Control JSON file up to 4 KB.");
    else show("file-status", "Could not open this file. Select a curve or Fan Control JSON profile up to 4 KB.");
  }
}

for (const [pid, model] of Object.entries(models)) {
  const option = document.createElement("option");
  option.value = pid;
  option.textContent = (pid === "AXi" ? model : model + " · " + pid) + (eligible(pid) ? "" : " · Preview only");
  byId("model").append(option);
}
for (const id of ["vrm", "air"]) {
  const slider = byId(id + "-slider"), field = byId(id);
  slider.addEventListener("input", () => { field.value = slider.value; preview(); });
  field.addEventListener("input", () => {
    if (Number.isFinite(field.valueAsNumber)) slider.value = field.value;
    preview();
  });
}
for (const id of ["model", "mode", "fixed", "rpm", "recheck", "vrm2", "air2", "fault"]) {
  byId(id).addEventListener("input", () => {
    if (["model", "mode", "fixed"].includes(id)) clearSession();
    if (byId("model").value === "AXi") byId("mode").value = "auto";
    preview();
  });
}
byId("start").addEventListener("click", () => {
  if (active || !simulate(curve, sample()).ready) return;
  clearSession();
  active = true;
  record("Started with a read-only check. Request stays at " + percent(number("fixed")) + ".");
  preview();
  byId("step").focus();
});
byId("step").addEventListener("click", advance);
byId("stop").addEventListener("click", () => {
  active = false;
  record("Stopped. The last manual request stays in place.");
  preview();
});
byId("text").addEventListener("input", event => edit(event.target.value));
byId("reset").addEventListener("click", reset);
byId("example").addEventListener("click", () => edit(example));
byId("add").addEventListener("click", addPoint);
byId("open").addEventListener("click", () => byId("file").click());
byId("file").addEventListener("change", load);
byId("import-base").addEventListener("click", () => byId("base-file").click());
byId("base-file").addEventListener("change", load);
byId("copy").addEventListener("click", async () => {
  if (!curve.length) return;
  try {
    await navigator.clipboard.writeText(byId("text").value);
    show("file-status", "Copied the curve for noCUE.");
  } catch {
    byId("text").select();
    show("file-status", "Press Ctrl+C to copy the selected curve.");
  }
});
byId("save").addEventListener("click", () => {
  if (byId("save").disabled) return;
  save("noCUE-PSU.json", setting(byId("text").value));
  show("file-status", "Reopen noCUE-PSU.json here to reuse this setting.");
});
byId("export").addEventListener("click", () => {
  if (!fitted.length) return;
  save("FanControl.NoCue.json", {...base, psu: fitted});
  show("export-status", "Check your downloads. Open the setup steps below to use the profile.");
});

reset();
edit(example);
