// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// Keep this list in step with crates/psu/src/data.rs and protocol/fan.rs.
const models = {
  "1C03": "HX550i", "1C04": "HX650i", "1C05": "HX750i", "1C06": "HX850i",
  "1C07": "HX1000i", "1C08": "HX1200i", "1C09": "RM550i", "1C0A": "RM650i",
  "1C0B": "RM750i", "1C0C": "RM850i", "1C0D": "RM1000i", "1C1E": "HX1000i (2022)",
  "1C1F": "HX1500i", "1C23": "HX1200i ATX 3.1", "1C27": "HX1200i ATX 3.1 #2",
  AXi: "AXi bridge"
};

function eligible(pid) {
  return /^(?:1C0[5-8A-D]|1C1[EF]|1C2[37])$/.test(pid);
}

function inRange(value, min, max) {
  return Number.isFinite(value) && value >= min && value <= max;
}

// Mirrors psu_curve in crates/core/src/option.rs, including spaces only
// around separators. Empty text is the driver's explicit clear operation.
function parseCurve(text) {
  if (text === "") return [];
  if (typeof text !== "string" || text.length > 80 || text.trim() !== text)
    throw new Error("Use at most 80 characters, with no spaces at either end.");
  const pairs = text.split(",");
  if (!inRange(pairs.length, 2, 8)) throw new Error("Enter 2 to 8 points.");
  let last = 0, floor = 30;
  const points = pairs.map((pair, i) => {
    const match = /^ *([0-9]{1,3}) *: *([0-9]{1,3}) *$/.exec(pair);
    if (!match) throw new Error("Use whole numbers at point " + (i + 1) + ", like 30:40.");
    const c = Number(match[1]), percent = Number(match[2]);
    if (!inRange(c, last + 1, 125)) throw new Error("Enter increasing temperatures from 1 to 125 °C.");
    if (!inRange(percent, floor, 100)) throw new Error("Keep duty level or rising from 30 to 100%.");
    last = c;
    floor = percent;
    return {c, percent};
  });
  if (floor !== 100) throw new Error("End the curve at 100%.");
  return points;
}

function curveText(points) {
  return points.map(p => p.c + ":" + p.percent).join(",");
}

// Round only after interpolation. A missing reading has no PSU target.
function duty(points, temperature) {
  if (!points.length || !inRange(temperature, 1, 150)) return null;
  let left = points[0];
  if (temperature <= left.c) return left.percent;
  for (const right of points.slice(1)) {
    if (temperature <= right.c) {
      const rise = (temperature - left.c) * (right.percent - left.percent) / (right.c - left.c);
      return Math.ceil(left.percent + rise);
    }
    left = right;
  }
  return left.percent;
}

function hotter(vrm, air) {
  return inRange(vrm, 1, 150) && inRange(air, 1, 125) ? Math.max(vrm, air) : null;
}

// A dry run of one poll. The caller must explicitly advance to the returned
// request. Neither loading a file nor changing a temperature can arm a boost.
function simulate(points, sample, active = false) {
  const {pid, vrm, air, manual, rpm, fault, recheck} = sample;
  const hot = ["vrm", "case", "lost"].includes(fault) ? null : hotter(vrm, air);
  const target = duty(points, hot);
  const fixed = manual && pid !== "AXi" && inRange(sample.duty, 0, 100) ? sample.duty : null;
  const stopped = (message, next = fixed) => ({hot, target, next, message, active: false, ready: false});
  if (fault === "lost") return stopped("Connection lost. The last manual request may persist.", null);
  if (!points.length) return stopped("Enter a valid curve to preview a target.");
  if (hot === null) return stopped("Both probes must report valid temperatures in the same poll.");
  if (!eligible(pid)) return stopped("This model supports preview only.");
  if (!manual) return stopped("The PSU controls its own fan. Zero RPM can be normal.");
  if (fixed === 100) return stopped("The manual request is already at 100%. Tracking ends here.");
  if (!Number.isInteger(fixed) || !inRange(fixed, 30, 99))
    return stopped("Boost needs an existing whole request from 30 to 99%.");
  if (fault === "identity") return stopped("A duplicate ID or mismatched product allows preview only.");
  if (fault === "changed") return stopped("Mode or duty changed. Check the new request first.", null);
  if (fault === "rpm" || !inRange(rpm, 0, 10000) || rpm === 0)
    return stopped("Both RPM checks need a spinning fan. Check again after spin-up.");
  if (fault === "short") return stopped("A full check needs at least 270 ms left in the poll. No increase.");
  if (fault === "gap") return stopped("More than five seconds elapsed. Start again with fresh readings.");

  // Starting is read-only. Later polls recheck only a proposed increase.
  const running = (message, next = fixed) => ({hot, target, next, message, active: next < 100, ready: false});
  if (active && target <= fixed) return running("Cooling cannot lower the confirmed request.");
  const second = recheck ? hotter(recheck.vrm, recheck.air) : hot;
  if (fault === "check" || second === null) return stopped("The second probe or fan check failed. No increase.");
  if (!active) return {hot, target, next: fixed, message: "Ready for a read-only start.", active: false, ready: true};

  const next = Math.min(target, duty(points, second));
  if (next <= fixed) return running("The second reading does not support an increase.");
  if (fault === "readback") return stopped("Change unconfirmed. The request may have changed. No retry or rollback.", null);
  return running(next === 100 ? "Full request reached. Tracking ends." :
    "Both samples support a rise to " + next + "%.", next);
}

// The optional Fan Control plugin accepts a narrower curve than noCUE.
// Keep exact four-point curves. Otherwise try sets of four temperatures
// drawn from the user's knots and the plugin's range and built-in knots.
function caseCurve(points) {
  if (!points.length) return [];
  if (points.length === 4 && points[3].c <= 70) return points;
  const temps = [...new Set([...points.map(p => p.c).filter(c => c <= 70), 70, 32, 45, 58, 69, 1])];
  let best = [], area = Infinity;
  function tryFit(chosen, start) {
    if (chosen.length < 4) {
      for (let i = start; i < temps.length; i++) tryFit([...chosen, temps[i]], i + 1);
      return;
    }
    const fit = chosen.sort((a, b) => a - b).map(c => ({c, percent: duty(points, c)}));
    fit[3].percent = 100;
    let cost = 2 * (70 - fit[3].c) * 100;
    // Work backwards. With the right endpoint fixed, raise the left
    // enough to cover every skipped knot. Both lines are straight between
    // knots, so the fitted curve cannot dip below the original there.
    for (let i = 2; i >= 0; i--) {
      const left = fit[i], right = fit[i + 1];
      const span = right.c - left.c;
      for (const p of points) {
        if (p.c <= left.c || p.c >= right.c) continue;
        const needed = (p.percent * span - right.percent * (p.c - left.c)) / (right.c - p.c);
        left.percent = Math.max(left.percent, Math.ceil(needed));
      }
      cost += span * (left.percent + right.percent);
    }
    cost += 2 * (fit[0].c - 1) * fit[0].percent;
    if (cost < area) { area = cost; best = fit; }
  }
  tryFit([], 0);
  return best;
}

// Single-supply, steady targets before the plugin's slowdown timer.
// The plugin reads a float, then rounds the interpolated rise upwards.
function airflow(points, hot, emergency) {
  if (emergency || !inRange(hot, 1, 150)) return 100;
  if (!points.length) return null;
  const temperature = Math.fround(hot);
  let left = points[0];
  if (temperature <= left.c) return left.percent;
  for (const right of points.slice(1)) {
    if (temperature <= right.c) {
      return left.percent + Math.ceil((temperature - left.c) * (right.percent - left.percent) / (right.c - left.c));
    }
    left = right;
  }
  return 100;
}

const fanDefaults = {
  version: 1, holdSeconds: 5, fanFloor: 35,
  coolant: [{c: 28, percent: 35}, {c: 35, percent: 50}, {c: 40, percent: 75}, {c: 45, percent: 100}]
};

function setting(text) {
  parseCurve(text);
  return {"psu.fanCurve": {choice: text}};
}

function openProfile(text) {
  const data = JSON.parse(text);
  // Both formats have ASCII keys and simple values. Reject duplicate keys,
  // extra fields and ambiguous encodings before reusing any settings.
  const compact = text.replace(/"[^"]*"|\s+/g, token => token.startsWith('"') ? token : "");
  if (compact !== JSON.stringify(data)) throw new Error("Check the JSON fields.");
  const keys = (value, names) => value && typeof value === "object" && !Array.isArray(value)
    && Object.keys(value).length === names.length && names.every(key => Object.hasOwn(value, key));
  const option = data?.["psu.fanCurve"];
  if (keys(data, ["psu.fanCurve"]) && keys(option, ["choice"])) {
    parseCurve(option.choice);
    return {text: option.choice};
  }
  const valid = (points, max) => Array.isArray(points) && points.length === 4 &&
    points.every(p => keys(p, ["c", "percent"]) && Number.isInteger(p.c) && p.c <= max && Number.isInteger(p.percent))
    && parseCurve(curveText(points)).length === 4;
  if (!keys(data, ["version", "fanFloor", "holdSeconds", "coolant", "psu"]) || data.version !== 1 ||
      !Number.isInteger(data.holdSeconds) || !inRange(data.holdSeconds, 1, 30) ||
      !Number.isInteger(data.fanFloor) || !inRange(data.fanFloor, 30, 100) ||
      !valid(data.coolant, 45) || !valid(data.psu, 70)) throw new Error("Check the profile.");
  return {text: curveText(data.psu), profile: data};
}

if (typeof module !== "undefined") module.exports = {
  models, eligible, parseCurve, curveText, duty, hotter, simulate, caseCurve, airflow, fanDefaults, setting, openProfile
};
