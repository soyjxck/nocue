// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
(() => {
  const get = id => document.getElementById(id);
  const outcomes = [["","Not tested"],["pass","Passed"],["partial","Partial"],["fail","Failed"]];
  let input = null, generation = 0, batch = 0;

  for (const [key,title] of Object.entries(Community.tests)) {
    const label = document.createElement("label");
    const choice = document.createElement("select");
    choice.id = "check-" + key;
    for (const [value,text] of outcomes) choice.add(new Option(text,value));
    label.append(title, choice);
    get("checks").append(label);
  }

  function reset() {
    generation++;
    input = null;
    get("editor").hidden = true;
    get("save").disabled = true;
    for (const id of ["error","preview","readout","source","status","device"]) get(id).textContent = "";
    get("pid").value = get("connection").value = "";
    for (const key of Object.keys(Community.tests)) get("check-" + key).value = "";
  }
  function current() {
    const checks = [];
    for (const test of Object.keys(Community.tests)) {
      const result = get("check-" + test).value;
      if (result) checks.push({test,result});
    }
    return Community.select(input, get("device").selectedIndex, get("pid").value, get("connection").value, checks);
  }
  function update() {
    get("save").disabled = true;
    get("preview").textContent = "";
    if (!input) return;
    try {
      if (!get("connection").value) throw new Error("Choose a connection before saving.");
      const r = current();
      const text = JSON.stringify(r,null,2);
      get("preview").textContent = text.length <= Community.reportLimit ? text : JSON.stringify(r);
      get("status").textContent = r.source === "simulation" ? "Simulation only. Keep this file separate from hardware results." :
        "The product, firmware and port layout may identify an unusual setup. Check before sharing.";
      get("save").disabled = false;
    } catch (e) {
      get("status").textContent = e.message;
    }
  }
  function choose() {
    const d = input.devices ? input.devices[get("device").selectedIndex] : input.device;
    const locked = Boolean(d.observedPid);
    get("pid").value = d.observedPid || input.pid || "";
    get("pid").readOnly = locked;
    get("connection").value = locked ? "usb" : input.connection || "";
    get("connection").disabled = locked;
    for (const test of Object.keys(Community.tests)) {
      get("check-" + test).value = input.checks?.find(c => c.test === test)?.result || "";
    }
    const lines = [
      "Firmware " + (d.firmware ?? "unknown"),
      d.zones.length + " zones · " + d.keys + " keys · " + d.options + " options",
      ...d.channels.map(c => c.kind + " " + c.index + " · " + (c.rpm === null ? "unknown RPM" : c.rpm + " RPM"))
    ];
    if (d.coolantC !== null) lines.push("Coolant " + d.coolantC + " °C");
    if (d.maxPsuC !== null) lines.push("PSU maximum " + d.maxPsuC + " °C");
    if (d.problem) lines.push("Device reported a problem");
    get("readout").replaceChildren(...lines.map(line => {
      const row = document.createElement("div");
      row.textContent = line;
      return row;
    }));
    update();
  }
  function load(text) {
    reset();
    try {
      input = Community.parse(text);
      const devices = input.devices ?? [input.device];
      devices.forEach((d,i) => get("device").add(new Option(
        (i + 1) + " · " + d.kind + (d.observedPid ? " " + d.observedPid : "") +
        (d.child ? " · child" : "") + " · " + d.channels.length + " motors",i)));
      get("source").textContent = (input.source === "simulation" ? "Simulation" : "Service readings") + " · noCUE " + input.appVersion;
      get("editor").hidden = false;
      get("input").value = "";
      choose();
      get("device").focus();
    } catch (e) {
      reset();
      get("error").textContent = e.message;
    }
  }

  get("input").oninput = reset;
  get("load").onclick = () => load(get("input").value);
  get("clear").onclick = () => {
    reset();
    get("input").value = get("file").value = "";
  };
  get("file").onchange = async () => {
    const file = get("file").files[0];
    reset();
    get("input").value = "";
    const ticket = generation;
    if (!file) return;
    get("file").value = "";
    try {
      if (file.size > Community.listLimit) throw new Error();
      const text = await file.text();
      if (ticket === generation) load(text);
    } catch {
      if (ticket === generation) get("error").textContent = "Choose a readable noCUE file up to 1 MiB.";
    }
  };
  get("example").onclick = () => load(JSON.stringify({
    format:"noCUE report 1", source:"simulation", appVersion:"0.4.0", pid:"0C32", connection:"internal",
    device:{kind:"cooler",firmware:null,observedPid:null,child:false,problem:false,cooling:"normal",
      coolantC:34.5,maxPsuC:null,keys:0,options:0,zones:[{shape:"ring",count:12}],
      channels:[2350,1100,1100,1100,850,850,850].map((rpm,index) =>
        ({kind:index ? "fan" : "pump",index,rpm,duty:index ? (index < 4 ? 45 : 35) : 70,target:null}))},
    checks:[{test:"detection",result:"pass"},{test:"telemetry",result:"pass"}]
  }));
  get("device").onchange = choose;
  for (const id of ["pid","connection","checks"]) get(id).oninput = update;
  get("save").onclick = () => {
    if (!input) return;
    update();
    if (get("save").disabled) return;
    const r = current();
    const url = URL.createObjectURL(new Blob([get("preview").textContent], {type:"application/json"}));
    const a = document.createElement("a");
    a.href = url;
    a.download = "nocue-" + r.source + "-" + r.pid + ".json";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 2000);
  };

  get("files").onchange = async () => {
    const files = [...get("files").files];
    const ticket = ++batch;
    get("results").replaceChildren();
    get("table").hidden = true;
    get("summary").textContent = "";
    if (!files.length) return;
    try {
      if (files.length > 100 || files.some(f => f.size > Community.reportLimit)) throw new Error("Choose up to 100 single-device reports of 64 KiB each.");
      const reports = await Promise.all(files.map(async f => Community.parse(await f.text(),true)));
      if (ticket !== batch) return;
      const rows = Community.matrix(reports);
      for (const {group:[pid,fw,link,app,source,test],pass,partial,fail} of rows) {
        const tr = document.createElement("tr");
        for (const value of [pid,fw,link,app,source === "simulation" ? "Simulated" : "Community",Community.tests[test],pass,partial,fail]) {
          const cell = document.createElement("td");
          cell.textContent = value;
          tr.append(cell);
        }
        get("results").append(tr);
      }
      get("summary").textContent = files.length + " files loaded. Identical reports count once.";
      get("table").hidden = false;
    } catch {
      if (ticket === batch) get("summary").textContent = "Could not compare the batch. Use up to 100 valid single-device reports, each up to 64 KiB.";
    }
  };
})();
