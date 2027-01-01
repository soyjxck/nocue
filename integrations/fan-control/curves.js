// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const {defaults, error, curveError, parse, preview} = FanProfile;

function draw(svg, points, sample, result, max) {
  svg.replaceChildren();
  function add(tag, props, text) {
    const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [name, value] of Object.entries(props)) node.setAttribute(name, value);
    if (text) node.textContent = text;
    svg.append(node);
  }
  const x = c => 48 + 326 * c / max;
  const y = percent => 145 - (percent - 30) * 1.85;
  for (const percent of [30, 50, 75, 100]) {
    add("line", {x1: 48, x2: 374, y1: y(percent), y2: y(percent)});
    add("text", {x: 39, y: y(percent) + 5, "text-anchor": "end"}, percent + "%");
  }
  for (let c = 0; c <= max; c += max === 50 ? 10 : 20) {
    add("text", {x: x(c), y: 168, "text-anchor": "middle"}, c + "°");
  }
  if (points) {
    const path = [{c: 0, percent: points[0].percent}, ...points, {c: max, percent: 100}];
    add("polyline", {points: path.map(p => x(p.c) + "," + y(p.percent)).join(" ")});
    for (const p of points) add("circle", {cx: x(p.c), cy: y(p.percent), r: 4});
  }
  add("line", {x1: x(sample), x2: x(sample), y1: y(30), y2: y(result), class: "hairline"});
  add("circle", {cx: x(sample), cy: y(result), r: 7, class: "marker"});
}

function init() {
  let revision = 0;
  const byId = id => document.getElementById(id);
  const cards = [["coolant", "Coolant", 45, 50, 34], ["psu", "Power supply", 70, 80, 52]].map(
    ([key, title, limit, range, test]) => {
      const panel = byId("curve").content.firstElementChild.cloneNode(true);
      const find = selector => panel.querySelector(selector);
      find("h3").textContent = title;
      find(".result").setAttribute("aria-label", title + " request");
      const slider = find("input[type=range]");
      slider.max = range;
      slider.value = test;
      slider.setAttribute("aria-label", title + " test temperature in °C");
      function field(row, name, min, max, i) {
        const input = document.createElement("input");
        input.type = "number";
        input.min = min;
        input.max = max;
        input.required = true;
        input.setAttribute("aria-label", title + " point " + (i + 1) + " " + name);
        find(row).append(input);
        return input;
      }
      const points = defaults[key].map((_, i) => {
        const c = field(".temps", "temperature in °C", 1, limit, i);
        const percent = field(".speeds", "request in percent", 30, 100, i);
        percent.readOnly = i === 3;
        return {c, percent};
      });
      byId("curves").append(panel);
      return {key, limit, range, slider, points, find};
    });

  function read() {
    const profile = {version: 1, holdSeconds: byId("hold").valueAsNumber, fanFloor: byId("floor").valueAsNumber};
    for (const card of cards) {
      profile[card.key] = card.points.map(p => ({c: p.c.valueAsNumber, percent: p.percent.valueAsNumber}));
    }
    return profile;
  }

  function update() {
    revision++;
    const profile = read();
    const problem = error(profile);
    const lost = byId("fault").checked;
    const fan = byId("fan").valueAsNumber;
    const result = preview(profile, cards[0].slider.valueAsNumber, cards[1].slider.valueAsNumber, fan, lost);
    for (const card of cards) {
      const sample = card.slider.valueAsNumber;
      const points = profile[card.key];
      const invalid = curveError(points, card.limit);
      card.find(".error").textContent = invalid;
      card.find(".preview output").textContent = sample + " °C";
      card.find(".result").textContent = result[card.key] + "%";
      draw(card.find("svg"), invalid ? null : points, sample, result[card.key], card.range);
    }
    byId("fan-value").textContent = fan + "%";
    byId("fan-result").textContent = result.fan + "%";
    const names = {coolant: "Coolant", psu: "Power supply", fan: "Fan targets"};
    const active = Object.keys(names).filter(key => byId("include-" + key).checked);
    const automatic = active.length ? Math.max(...active.map(key => result[key])) : 100;
    const baseline = byId("baseline").valueAsNumber;
    byId("baseline-value").textContent = baseline + "%";
    byId("auto-result").textContent = automatic + "%";
    byId("mix-result").textContent = Math.max(automatic, baseline) + "%";
    const leaders = active.filter(key => result[key] === automatic).map(key => names[key]);
    byId("auto-detail").textContent = lost ? "Connection lost. Requesting full airflow." :
      problem ? "Check the profile. Requesting full airflow." :
      !active.length ? "No sources detected. Requesting full airflow." :
      "Highest demand from " + leaders.join(" and ") + ".";
    byId("save").disabled = !!problem;
    byId("invalid").textContent = problem;
    byId("status").textContent = "";
  }

  function load(profile) {
    byId("hold").value = profile.holdSeconds;
    byId("floor").value = profile.fanFloor;
    for (const card of cards) card.points.forEach((input, i) => {
      const point = profile[card.key][i];
      input.c.value = point.c;
      input.percent.value = point.percent;
    });
    byId("fault").checked = false;
    update();
  }

  document.addEventListener("input", update);
  byId("reset").addEventListener("click", () => load(defaults));
  byId("open").addEventListener("click", () => byId("file").click());
  byId("file").addEventListener("change", async event => {
    const file = event.target.files[0];
    if (!file) return;
    event.target.value = "";
    const current = ++revision;
    try {
      if (file.size > 4096) throw new Error();
      const text = await file.text();
      if (current !== revision) return;
      load(parse(text));
      byId("status").textContent = "Opened the profile for editing.";
    } catch {
      if (current !== revision) return;
      byId("status").textContent = "Could not read the profile. Choose a JSON file saved by this editor.";
    }
  });
  byId("save").addEventListener("click", () => {
    const profile = read();
    if (error(profile)) return;
    const link = document.createElement("a");
    link.download = "FanControl.NoCue.json";
    link.href = URL.createObjectURL(new Blob([JSON.stringify(profile, null, 2)], {type: "application/json"}));
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 30000);
    byId("status").textContent = "Check your downloads. Copy FanControl.NoCue.json into Plugins with Fan Control closed.";
  });
  load(defaults);
}

init();
