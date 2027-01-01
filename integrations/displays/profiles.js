// SPDX-License-Identifier: GPL-3.0-or-later
// Import format from OpenLinkHub src/devices/nexus/nexus.go (DeviceProfile, ScreenCatalog,
// SaveDeviceScreen and LCDProfiles) and database/nexus/nexus.json, GPL-3.0-or-later.
"use strict";
globalThis.nexusProfiles = (() => {
  const widgets = new Map([
    ["cpu","CPU temperature and load"], ["gpu","GPU temperature and load"],
    ["cpu.temp","CPU temperature"], ["gpu.temp","GPU temperature"], ["cpu.load","CPU load"], ["gpu.load","GPU load"],
    ["cpu.gpu.power","CPU + GPU power"], ["hottest","Hottest processor"], ["coolant","Coolant"],
    ["coolant.delta","Coolant minus probe"], ["pump","Pump speed"], ["memory","Memory usage"], ["time","Time"],
    ["time12","12-hour clock"], ["date","Date"], ["probe","Temperature probe"], ["cpu.power","CPU power"],
    ["cpu.clock","CPU clock"], ["gpu.power","GPU power"], ["gpu.clock","GPU clock"], ["gpu.hotspot","GPU hotspot"],
    ["gpu.memory","GPU memory temperature"], ["gpu.fan","GPU fan"],
    ...Array.from({length:12}, (_,i) => ["fan"+(i+1), "Fan "+(i+1)]),
    ["fan.min","Slowest fan"], ["fan.max","Fastest fan"],
    ...Array.from({length:4}, (_,i) => ["memory"+(i+1), "Memory temperature "+(i+1)]),
    ["battery","Lowest battery"], ["text","Text only"], ["blank","Blank"], ["next","Next page"], ["prev","Previous page"],
    ...Array.from({length:6}, (_,i) => ["page"+(i+1), "Go to page "+(i+1)]),
    ["temp","Sensor ID · temperature"], ["rpm","Sensor ID · speed"], ["percent","Sensor ID · percent"],
    ["watts","Sensor ID · watts"], ["volts","Sensor ID · volts"], ["amps","Sensor ID · amps"]
  ]);
  const custom = new Set(["temp","rpm","percent","watts","volts","amps"]);
  const accents = ["#4be2ce","#bfa0ff","#65bfff","#5bddbb","#ffc066","#acc1de"];
  const part = (kind,i=0,width=1,label="") => ({kind,width,label,style:"n",color:accents[i],source:""});
  const example = () => ({name:"Workstation", background:"#090f1a", tiles:[
    part("cpu.temp",0,2,"CPU"), part("gpu.temp",1,2,"GPU"), part("time",2)
  ]});
  const check = (ok,message) => { if (!ok) throw new Error(message); };
  const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
  const rgb = value => typeof value === "string" && /^#[\da-f]{6}$/i.test(value);
  const ascii = (value,max) => typeof value === "string" && value.length <= max && !/[^ -~]/.test(value);
  const encode = s => s.replace(/[~|/,]/g, ch => "~" + "~|/,".indexOf(ch));
  const decode = s => {
    check(!/~(?![0-3])/.test(s),"Invalid escape in the page code.");
    return s.replace(/~([0-3])/g, (_,n) => "~|/,"[n]);
  };
  function code(page) {
    check(ascii(page.name,48) && page.name.trim(), "Give the page a name of 1–48 printable ASCII characters.");
    check(rgb(page.background), "Choose a background colour.");
    check(page.tiles.length >= 1 && page.tiles.length <= 6, "Use one to six tiles.");
    const parts = page.tiles.map(({kind,width,color,style,label,source},i) => {
      const what = "Tile " + (i+1);
      check(widgets.has(kind) && [1,2,3].includes(width) && ["n","l","g"].includes(style) && rgb(color), what+" has invalid settings.");
      check(ascii(label,32), what+" needs a label of up to 32 printable ASCII characters.");
      if (custom.has(kind)) {
        check(ascii(source,159-kind.length) && source && source.trim() === source, what+" needs an exact noCUE sensor ID.");
        kind += "@"+source;
      }
      return width+style+","+color+","+encode(kind)+","+encode(label);
    });
    const text = ["N1",encode(page.name),page.background,...parts,""].join("|");
    check(text.length <= 200, "Shorten names or labels by at least "+(text.length-200)+" characters to fit this page.");
    return text;
  }
  function parse(text) {
    check(ascii(text,200) && !text.includes("/") && text.startsWith("N1|") && text.endsWith("|"),"Paste a complete NEXUS page code.");
    const [,name,background,...parts] = text.slice(0,-1).split("|");
    const tiles = parts.map(entry => {
      const fields = entry.split(",");
      check(fields.length >= 4 && /^[1-3][ngl]$/.test(fields[0]),"Invalid tile in the page code.");
      const [size,color,id,...label] = fields;
      const [kind,...rest] = decode(id).split("@");
      check(custom.has(kind) === (rest.length > 0),"Invalid sensor ID in the page code.");
      return {kind, source:rest.join("@"), width:Number(size[0]), style:size[1], color, label:decode(label.join(","))};
    });
    const page = {name:decode(name),background,tiles};
    code(page);
    return page;
  }

  function colour(c, fallback) {
    if (!object(c)) return fallback;
    const bytes = [c.red,c.green,c.blue];
    return bytes.every(n => Number.isInteger(n) && n >= 0 && n <= 255)
      ? "#" + bytes.map(n => n.toString(16).padStart(2,"0")).join("") : fallback;
  }
  function imported(id, screen, legacy) {
    const warnings = [];
    const printable = (s,max,field) => {
      check(typeof s === "string" && [...s].length <= max, field+" is missing or too long.");
      if (ascii(s,max)) return s;
      warnings.push(field+" uses characters outside the display font. Check the question marks.");
      return s.replace(/[^ -~]/gu,"?");
    };
    check(object(screen),"Invalid screen.");
    const name = printable(screen.name,48,"Page name").trim();
    check(name,"Give each page a name.");
    let tiles;
    if (legacy) {
      check(object(screen.buttons),"Missing button list.");
      const keys = Object.keys(screen.buttons).sort((a,b) => Number(a)-Number(b));
      check(keys.length <= 6 && keys.every(k => /^[0-5]$/.test(k)), "Expected up to six numbered buttons.");
      if (keys.length) {
        warnings.push("Buttons become equal-width text. Key actions, positions and icon files are omitted.");
        tiles = keys.map((key,i) => {
          const button = screen.buttons[key];
          check(object(button),"Invalid button.");
          const tile = part("text",i,1,printable(button.text,32,"Button "+(i+1)));
          tile.color = colour(button.textColor, tile.color);
          return tile;
        });
      } else {
        const presets = new Map([["cpu-info",["cpu.temp","cpu.load","cpu.power","cpu.clock"]],
          ["gpu-info",["gpu.temp","gpu.load","gpu.power","gpu.clock"]], ["time-info",["date","time"]]]);
        check(presets.has(id),"This preset has no editable tiles.");
        tiles = presets.get(id).map((kind,i) => ({...part(kind,i), color:colour(screen.textColor,accents[i])}));
        warnings.push("Recreated this preset with noCUE readings.");
      }
      warnings.push("Background images and font files stay on your PC and are ignored.");
    } else {
      check(Array.isArray(screen.tiles) && screen.tiles.length > 0 && screen.tiles.length <= 6, "Expected one to six tiles.");
      tiles = screen.tiles.map((raw,i) => {
        const what = "Tile "+(i+1);
        check(object(raw) && [1,2,3].includes(raw.width),what+" needs a width of 1, 2 or 3.");
        const label = printable(raw.label ?? "",32,what+" label");
        if (raw.action || raw.target) warnings.push(what+" has an action. It was omitted.");
        let kind;
        switch (raw.type) {
          case "clock": kind = "time"; break;
          case "button": kind = "text"; break;
          case "sensor":
            if (raw.source === "cpu" || raw.source === "gpu") { kind = raw.source+".temp"; break; }
            // OpenLinkHub's serial and channel numbering are not noCUE sensor IDs.
            check(typeof raw.source === "string" && raw.source.length <= 160 && /^[^;]+;\d+;(temp|rpm)$/.test(raw.source),
              what+" has an unknown sensor source.");
            kind = "text";
            warnings.push(what+" needs a noCUE reading. Choose one to replace the device-specific sensor.");
            break;
          case "battery": case "track":
            kind = "text";
            warnings.push(what+" has no matching "+raw.type+" source. Choose another widget.");
            break;
          default: throw new Error(what+" has an unknown type.");
        }
        return part(kind,i,raw.width,label || (kind === "text" ? "Unassigned" : ""));
      });
    }
    return {page:{name,background:"#090f1a",tiles},warnings};
  }
  function read(text) {
    check(typeof text === "string" && text.length <= 1048576,"Choose a JSON profile up to 1 MiB.");
    let data;
    try { data = JSON.parse(text); } catch { throw new Error("Choose a valid JSON profile."); }
    check(object(data),"Expected a profile object.");
    const catalog = [];
    const omitted = [];
    function add(id, value, legacy=false) {
      try { catalog.push(imported(id,value,legacy)); }
      catch (e) { omitted.push("Screen "+(catalog.length+omitted.length+1)+" skipped. "+e.message); }
    }
    if (Array.isArray(data.tiles)) add("",data);
    else {
      const legacy = !object(data.screens) && object(data.profiles);
      const entries = legacy ? data.profiles : data.screens;
      check(object(entries), "Choose a NEXUS device profile, LCD profile collection or single screen.");
      check(Object.keys(entries).length <= 66,"Too many screens in this file.");
      for (const [id, screen] of Object.entries(entries)) {
        if (!(legacy && id === "default")) add(id,screen,legacy);
      }
    }
    check(catalog.length, omitted[0] || "No editable screens found.");
    return {catalog,omitted};
  }
  return {widgets,custom,part,example,code,parse,read};
})();
