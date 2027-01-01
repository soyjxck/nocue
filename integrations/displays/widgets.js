// SPDX-License-Identifier: GPL-3.0-or-later
// Included before the dashboard script. Use only its existing public snapshot and history.
"use strict";
globalThis.edgeWidgets = (() => {
  const text = (id, name, value) => ({key: "widget." + id, name, kind: "text", text: value, value: null});
  const number = (id, name, kind, value) => ({key: "widget." + id, name, kind, value});
  function sources(data, now = new Date()) {
    const sensors = data.sensors || [];
    const both = (metric, calc) => {
      const values = ["cpu.", "gpu."].map(prefix => sensors.find(s => s.key === prefix + metric)?.value);
      if (!values.every(Number.isFinite)) return null;
      const result = calc(...values);
      return Number.isFinite(result) ? result : null;
    };
    const battery = sensors.filter(s => s.kind === "battery" && Number.isFinite(s.value) && s.value >= 0 && s.value <= 100);
    const fans = (data.channels || []).filter(c => c.kind === "fan" && Number.isFinite(c.rpm) && c.rpm >= 0);
    const devices = data.devices || [];
    const scenes = (data.scenes || []).filter(s => s.active);
    // The public channel list has no device IDs. Never carry a chart across
    // different fans just because one disappeared and changed the list order.
    const duties = new Map();
    for (const c of data.channels || []) {
      if (!["fan","pump"].includes(c.kind) || !c.name) continue;
      const key = "duty."+c.kind+"."+c.name;
      duties.set(key, duties.has(key) ? null : number(key, c.name + " duty", "load",
        Number.isFinite(c.duty) && c.duty >= 0 && c.duty <= 100 ? c.duty : null));
    }
    return [
      text("clock", "Local time", now.toLocaleTimeString([], {hour:"2-digit", minute:"2-digit", second:"2-digit", hour12:false})),
      text("date", "Today", now.toLocaleDateString([], {weekday:"short", day:"numeric", month:"short"})),
      text("devices", "Connected devices", devices.filter(d => d.connected).length + " / " + devices.length),
      text("scenes", "Active scenes", scenes.map(s => s.name).join(" · ") || "None"),
      text("profile", "Cooling profile", data.controls?.profiles?.find(p => p.id === data.profile)?.name || data.profile || "—"),
      number("power", "CPU + GPU power", "power", both("power", (a,b) => a+b)),
      number("hottest", "Hottest processor", "temperature", both("temperature", Math.max)),
      number("battery", "Lowest battery", "battery", battery.length ? Math.min(...battery.map(s => s.value)) : null),
      number("slowest", "Slowest fan", "speed", fans.length ? Math.min(...fans.map(c => c.rpm)) : null),
      ...Array.from(duties.values()).filter(Boolean)
    ];
  }

  const tones = {Neutral:"", Warm:"sepia(30%)", Cool:"sepia(30%) hue-rotate(155deg)", Monochrome:"grayscale(100%)"};
  const styles = ["Reading", "Range", "Average", "No chart"];
  const settings = {tone:"Neutral", tiles:[]};
  try {
    const saved = JSON.parse(localStorage.getItem("edge.widgets.v1"));
    if (Object.hasOwn(tones, saved?.tone)) settings.tone = saved.tone;
    if (Array.isArray(saved?.tiles)) settings.tiles = saved.tiles.slice(0,6);
  } catch { /* Storage is optional. */ }
  let controls;

  function panel(tiles, draw) {
    const section = document.createElement("section");
    section.style.gridColumn = "1 / -1";
    const title = document.createElement("h2");
    title.textContent = "Custom dashboard · grid only";
    section.append(title);
    const change = () => {
      try { localStorage.setItem("edge.widgets.v1", JSON.stringify(settings)); } catch { /* This session only. */ }
      draw();
    };
    function select(items, selected, name, onChange) {
      const box = document.createElement("select");
      box.setAttribute("aria-label", name);
      box.append(...items.map(item => new Option(item,item)));
      box.value = selected;
      box.onchange = () => { onChange(box.value); change(); };
      return box;
    }
    const line = (label, ...fields) => {
      const row = document.createElement("div");
      row.className = "row";
      row.style.flexWrap = "wrap";
      row.append(label,...fields);
      section.append(row);
    };
    line("Colour tone", select(Object.keys(tones), settings.tone, "Colour tone", v => settings.tone = v));
    const summaries = tiles.map(({el},i) => {
      const saved = settings.tiles[i];
      const pref = settings.tiles[i] = {
        style: styles.includes(saved?.style) ? saved.style : styles[0],
        color: /^#[0-9a-f]{6}$/i.test(saved?.color) ? saved.color : ["#7ce6cc","#9dbfff","#efba8b"][i%3]
      };
      const color = document.createElement("input");
      color.type = "color";
      color.value = pref.color;
      color.setAttribute("aria-label", "Tile " + (i+1) + " accent");
      color.onchange = () => { pref.color = color.value; change(); };
      line("Tile " + (i+1), select(styles, pref.style, "Tile " + (i+1) + " detail", v => pref.style = v), color);
      const summary = document.createElement("output");
      summary.style.color = "var(--accent)";
      el.append(summary);
      return summary;
    });
    document.getElementById("more").prepend(section);
    return {section, summaries};
  }

  function detail(style, points, sensor, fahrenheit) {
    if (!points.length || sensor?.kind === "switch" || !["Average","Range"].includes(style)) return "";
    const us = sensor?.kind === "temperature" && fahrenheit;
    const format = v => (us ? v*1.8+32 : v).toFixed(["current","voltage"].includes(sensor?.kind) ? 2 : 1);
    return style === "Average" ? "Avg " + format(points.reduce((sum,n) => sum+n,0)/points.length) :
      "Min " + format(Math.min(...points)) + " · Max " + format(Math.max(...points));
  }

  function apply({tiles,layout,fahrenheit,data,draw}) {
    const custom = layout === "custom";
    if (custom && !controls) controls = panel(tiles, draw);
    if (!controls) return;
    controls.section.hidden = !custom;
    // The dashboard has already restored the grid filter, chart visibility and value sizes.
    const grid = document.getElementById("grid");
    if (custom && tones[settings.tone]) grid.style.filter = (grid.style.filter + " " + tones[settings.tone]).trim();
    const widgets = custom && data ? sources(data) : [];
    tiles.forEach(({el,previous,points},i) => {
      const pref = settings.tiles[i];
      const summary = controls.summaries[i];
      const value = el.querySelector("strong");
      value.style.overflowWrap = "";
      value.style.color = "";
      el.style.setProperty("--accent", custom ? pref.color : "");
      summary.hidden = true;
      if (!custom) return;
      const sensor = widgets.find(w => w.key === previous) || data?.sensors?.find(s => s.key === previous);
      if (sensor?.kind === "text") {
        value.textContent = sensor.text;
        value.style.color = "var(--accent)";
        value.style.fontSize = "clamp(1.2rem, min(10cqw, 7vh), 4rem)";
        value.style.overflowWrap = "anywhere";
      }
      if (sensor?.kind === "text" || pref.style === "No chart") el.querySelector("svg").style.display = "none";
      summary.textContent = detail(pref.style, points, sensor, fahrenheit);
      summary.hidden = !summary.textContent;
    });
  }
  return {sources, apply, detail};
})();
