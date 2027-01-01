// SPDX-License-Identifier: GPL-3.0-or-later
// Read a local selection list or a single report. Only finite fields with
// known meanings can cross the boundary into an exported report.
"use strict";
const Community = (() => {
  const readJson = typeof module === "undefined" ? parseUniqueJson : require("../json.js");
  const reportLimit = 65536, listLimit = 1048576;
  const tests = { detection: "Device appeared", telemetry: "Readings updated", lighting: "Lighting matched",
    keys: "Assigned keys worked", display: "Screen refreshed", reconnect: "Reconnected", audio: "Audio effect worked" };
  const connections = ["usb", "receiver", "bluetooth", "hub", "internal"];
  const fail = () => { throw new Error("Choose an unmodified noCUE file. Check the device, version and test fields."); };
  function fields(object, names) {
    if (!object || typeof object !== "object" || Array.isArray(object) ||
        Object.keys(object).length !== names.length || !names.every(k => Object.hasOwn(object, k))) fail();
  }
  function bounded(n, limit) {
    if (!Number.isInteger(n) || n < 0 || n > limit) fail();
  }
  function one(value, choices) {
    if (!choices.includes(value)) fail();
  }
  function list(a, limit) {
    if (!Array.isArray(a) || a.length > limit) fail();
  }
  function version(text) {
    if (typeof text !== "string" || !/^(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,4})$/.test(text) || text === "0.0.0") fail();
    text.split(".").forEach((v,i) => bounded(Number(v), i === 2 ? 65535 : 255));
  }
  function pid(text) {
    if (typeof text !== "string" || !/^[A-F0-9]{4}$/.test(text) || ["0000","FFFF"].includes(text)) {
      throw new Error("Enter the four hex digits after PID_ in the Corsair hardware ID.");
    }
  }
  function firmware(text) {
    if (typeof text !== "string" || !/^(0|[1-9]\d{0,2})\.(\d{1,2}|[1-9]\d{2})$/.test(text)) return version(text);
    const pair = text.split(".").map(Number);
    if (pair.every(n => n === 0)) fail();
    pair.forEach(n => bounded(n,255));
  }
  function device(d) {
    fields(d, ["kind","firmware","observedPid","child","problem","cooling","coolantC","maxPsuC","keys","options","channels","zones"]);
    one(d.kind, ["cooler","lights","screen","powerSupply","keyboard","mouse","headset","accessory"]);
    if (d.firmware !== null) firmware(d.firmware);
    if (d.observedPid !== null) {
      pid(d.observedPid);
      if (d.child) fail();
    }
    one(d.child, [false,true]);
    one(d.problem, [false,true]);
    one(d.cooling, [null,"normal","disconnected","failsafe","critical","blocked"]);
    for (const v of [d.coolantC,d.maxPsuC]) if (v !== null && (!Number.isFinite(v) || v < -50 || v > 150)) fail();
    bounded(d.keys,4096);
    bounded(d.options,4096);
    list(d.channels,256);
    const indices = new Set();
    for (const c of d.channels) {
      fields(c, ["index","kind","rpm","duty","target"]);
      bounded(c.index,255);
      if (indices.has(c.index)) fail();
      indices.add(c.index);
      one(c.kind,["pump","fan"]);
      if (c.rpm !== null) bounded(c.rpm,65535);
      for (const n of [c.duty,c.target]) if (n !== null) bounded(n,100);
    }
    list(d.zones,512);
    for (const z of d.zones) {
      fields(z,["shape","count"]);
      one(z.shape,["strip","ring","field","dot"]);
      bounded(z.count,65535);
    }
  }
  function header(r) {
    one(r.source,["simulation","service"]);
    version(r.appVersion);
  }
  function report(r) {
    fields(r,["format","appVersion","source","pid","connection","device","checks"]);
    one(r.format,["noCUE report 1"]);
    header(r);
    device(r.device);
    pid(r.pid);
    one(r.connection,connections);
    if (r.device.observedPid !== null && (r.device.observedPid !== r.pid || r.connection !== "usb")) fail();
    list(r.checks,Object.keys(tests).length);
    if (!r.checks.length) throw new Error("Mark at least one result you observed.");
    const seen = new Set();
    for (const c of r.checks) {
      fields(c,["test","result"]);
      one(c.test,Object.keys(tests));
      one(c.result,["pass","fail","partial"]);
      if (seen.has(c.test)) fail();
      seen.add(c.test);
    }
    if (JSON.stringify(r).length > reportLimit) fail();
    return r;
  }
  function parse(text, single = false) {
    const limit = single ? reportLimit : listLimit;
    if (typeof text !== "string" || text.length > limit) fail();
    const size = new TextEncoder().encode(text).length;
    if (size > limit) fail();
    let v;
    try { v = readJson(text.replace(/^\uFEFF/, "")); }
    catch { throw new Error("Paste the complete JSON from Copy readings or load a noCUE report."); }
    if (single || v?.format === "noCUE report 1") {
      if (size > reportLimit) fail();
      return report(v);
    }
    fields(v,["format","appVersion","source","devices"]);
    one(v.format,["noCUE observations 1"]);
    header(v);
    list(v.devices,128);
    if (!v.devices.length) fail();
    v.devices.forEach(device);
    return v;
  }
  function select(input, index, id, connection, checks) {
    const d = input.devices ? input.devices[index] : input.device;
    return report({format:"noCUE report 1", appVersion:input.appVersion, source:input.source,
      pid:id.trim().toUpperCase(), connection, device:d, checks});
  }
  // Imported claims never promote a model to verified. Keep simulations separate
  // and retain conflicting observations. Counts refer to reports, not to owners.
  function matrix(reports) {
    const groups = new Map();
    const unique = new Set();
    for (const r of reports) {
      report(r);
      const signature = JSON.stringify(r);
      if (unique.has(signature)) continue;
      unique.add(signature);
      for (const c of r.checks) {
        const group = [r.pid, r.device.firmware ?? "unknown", r.connection, r.appVersion, r.source, c.test];
        const key = group.join("/");
        if (!groups.has(key)) groups.set(key,{group,pass:0,fail:0,partial:0});
        groups.get(key)[c.result]++;
      }
    }
    return Array.from(groups.values()).sort((a,b) => a.group.join("/").localeCompare(b.group.join("/")));
  }
  return {parse,select,matrix,tests,reportLimit,listLimit};
})();
if (typeof module !== "undefined") module.exports = Community;
