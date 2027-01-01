// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const FanProfile = (() => {
  // The plugin validates this format independently. No sensor data is needed.
  const defaults = {
    version: 1, holdSeconds: 5, fanFloor: 35,
    coolant: [{c: 28, percent: 35}, {c: 35, percent: 50}, {c: 40, percent: 75}, {c: 45, percent: 100}],
    psu: [{c: 32, percent: 35}, {c: 45, percent: 50}, {c: 58, percent: 75}, {c: 70, percent: 100}]
  };

  function keys(value, names) {
    return value && typeof value === "object" && !Array.isArray(value) &&
      Object.keys(value).length === names.length && names.every(name => Object.hasOwn(value, name));
  }

  function within(number, low, high) {
    return Number.isInteger(number) && number >= low && number <= high;
  }

  function curveError(points, maximum) {
    if (!Array.isArray(points) || points.length !== 4) return "Enter four points.";
    let previous = 0, floor = 30;
    for (const point of points) {
      if (!keys(point, ["c", "percent"])) return "Check the curve format.";
      if (!within(point.c, previous + 1, maximum))
        return "Enter rising whole temperatures from 1 to " + maximum + " °C.";
      if (!within(point.percent, floor, 100))
        return "Use whole percentages from 30 to 100. Keep the speed level or rising.";
      previous = point.c;
      floor = point.percent;
    }
    return floor === 100 ? "" : "End the curve at 100%.";
  }

  function error(profile) {
    if (!keys(profile, Object.keys(defaults)) || profile.version !== 1) return "Use a version 1 noCUE fan profile.";
    if (!within(profile.fanFloor, 30, 100)) return "Set the minimum to a whole number from 30 to 100%.";
    if (!within(profile.holdSeconds, 1, 30)) return "Set the hold to a whole number from 1 to 30 seconds.";
    return curveError(profile.coolant, 45) || curveError(profile.psu, 70);
  }

  // Both the plugin profile and noCUE curve setting have ASCII fields,
  // integer values and no escapes. Keep spaces within curve text.
  function readJson(text) {
    const value = JSON.parse(text);
    const compact = text.replace(/"[^"]*"|\s+/g, token => token.startsWith('"') ? token : "");
    if (compact !== JSON.stringify(value)) throw new Error("Check the JSON fields.");
    return value;
  }

  function parse(text) {
    const value = readJson(text);
    if (error(value)) throw new Error("Incompatible fan profile.");
    return value;
  }

  function request(points, c) {
    if (!Number.isFinite(c) || c < 1) return 100;
    // AirflowProfile.Interpolate receives a float and computes the rise as a double.
    c = Math.fround(c);
    let start = points[0];
    if (c <= start.c) return start.percent;
    for (const end of points.slice(1)) {
      if (c <= end.c) return start.percent + Math.ceil((c - start.c) * (end.percent - start.percent) / (end.c - start.c));
      start = end;
    }
    return 100;
  }

  function preview(profile, coolant, psu, fan, lost) {
    if (lost || error(profile)) return {coolant: 100, psu: 100, fan: 100};
    return {coolant: request(profile.coolant, coolant), psu: request(profile.psu, psu),
      fan: within(fan, 0, 100) ? Math.max(fan, profile.fanFloor) : 100};
  }

  return {defaults, error, curveError, keys, parse, readJson, request, preview};
})();
if (typeof module !== "undefined") module.exports = FanProfile;
