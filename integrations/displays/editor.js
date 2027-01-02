// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
(() => {
  const n = globalThis.nexusProfiles;
  const byId = id => document.getElementById(id);
  const node = tag => document.createElement(tag);
  const status = (message,error=false) => {
    byId("status").textContent = message;
    byId("status").dataset.error = String(error);
  };
  let page, imported, revision = 0;

  function load(pageData,warnings=[]) {
    page = structuredClone(pageData);
    byId("warnings").textContent = warnings.join("\n");
    byId("name").value = page.name;
    byId("background").value = page.background;
    render();
  }
  function field(parent,name,control) {
    const label = node("label");
    label.append(name,control);
    parent.append(label);
    return label;
  }
  function option(list,value,change) {
    const select = node("select");
    for (const [id,name] of list) select.append(new Option(name,id));
    select.value = value;
    select.onchange = () => { change(select.value); update(); };
    return select;
  }
  function input(initial,change,type="text",max=32) {
    const box = node("input");
    box.type = type;
    box.maxLength = max;
    box.value = initial;
    box.oninput = () => { change(box.value); update(); };
    return box;
  }
  function render() {
    const tiles = byId("tiles");
    tiles.replaceChildren();
    byId("add").disabled = page.tiles.length >= 6;
    page.tiles.forEach((tile,i) => {
      const group = node("fieldset"), legend = node("legend"), row = node("div");
      legend.textContent = "Tile "+(i+1);
      row.className = "row";
      group.append(legend,row);
      const source = field(group,"Exact noCUE sensor ID",input(tile.source,v => tile.source=v,"text",155));
      source.className = "source";
      source.hidden = !n.custom.has(tile.kind);
      field(row,"Widget",option(n.widgets,tile.kind,v => { tile.kind = v; source.hidden = !n.custom.has(v); }));
      field(row,"Label",input(tile.label,v => tile.label=v));
      field(row,"Width",option([[1,"1"],[2,"2"],[3,"3"]],tile.width,v => tile.width=Number(v)));
      field(row,"Style",option([["n","Standard"],["g","History"],["l","Large"]],tile.style,v => tile.style=v));
      field(row,"Accent",input(tile.color,v => tile.color=v,"color"));
      const actions = node("div");
      actions.className = "actions";
      const action = (text,description,disabled,change) => {
        const button = node("button");
        button.disabled = disabled;
        button.textContent = text;
        button.setAttribute("aria-label",description+" tile "+(i+1));
        button.onclick = () => { change(); render(); };
        actions.append(button);
      };
      const move = to => page.tiles.splice(to,0,...page.tiles.splice(i,1));
      action("←","Move left",i === 0, () => move(i-1));
      action("→","Move right",i+1 === page.tiles.length, () => move(i+1));
      action("×","Remove",page.tiles.length === 1, () => page.tiles.splice(i,1));
      row.append(actions);
      tiles.append(group);
    });
    update();
  }
  function update() {
    revision++; // Any edit supersedes a profile still being read.
    try {
      const code = n.code(page);
      byId("code").value = code;
      byId("copy").disabled = false;
      status(code.length+" of 200 characters");
    } catch (error) {
      byId("code").value = "";
      byId("copy").disabled = true;
      status(error.message,true);
    }
    preview();
  }

  function print(ctx,text,x,y,width,size,color) {
    ctx.fillStyle = color;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.font = "bold "+size+"px monospace";
    ctx.fillText(text,x,y,width);
  }
  // Match crates/lcd/src/nexus/widgets.rs for the example readings below.
  const titles = {
    cpu:"CPU 64%", gpu:"GPU 64%", "cpu.temp":"CPU", "gpu.temp":"GPU", "cpu.load":"CPU LOAD", "gpu.load":"GPU LOAD",
    "cpu.gpu.power":"CPU+GPU W", hottest:"HOTTEST", coolant:"COOLANT", "coolant.delta":"DELTA", pump:"PUMP RPM",
    memory:"RAM", time:"TIME", time12:"TIME PM", date:"DATE", probe:"PROBE", "cpu.power":"CPU W", "gpu.power":"GPU W",
    "cpu.clock":"CPU MHZ", "gpu.clock":"GPU MHZ", "gpu.hotspot":"HOTSPOT", "gpu.memory":"GPU VRAM", "gpu.fan":"GPU RPM",
    "fan.min":"MIN RPM", "fan.max":"MAX RPM", battery:"MIN BATT", temp:"TEMP", rpm:"RPM", percent:"LEVEL",
    watts:"WATTS", volts:"VOLTS", amps:"AMPS"
  };
  function title(kind) {
    if (/^fan\d+$/.test(kind)) return "F"+kind.slice(3)+" RPM";
    if (/^memory\d+$/.test(kind)) return "RAM "+kind.slice(6);
    return titles[kind] ?? kind;
  }
  function preview() {
    const ctx = byId("preview").getContext("2d");
    ctx.fillStyle = page.background;
    ctx.fillRect(0,0,640,48);
    const [r,g,b] = [1,3,5].map(i => parseInt(page.background.slice(i,i+2),16));
    const ink = 299*r + 587*g + 114*b > 150000 ? "#090f1a" : "#f5f8ff";
    const total = page.tiles.reduce((sum,t) => sum+t.width,0);
    let used = 0, left = 0;
    for (const t of page.tiles) {
      used += t.width;
      const right = Math.floor(640*used/total), width = right-left, x = left+width/2;
      if (left) { ctx.fillStyle = "#28374c"; ctx.fillRect(left,6,1,36); }
      const label = t.label || title(t.kind);
      const isText = ["text","prev","next"].includes(t.kind) || t.kind.startsWith("page");
      const clock = {time:"15:24:01",time12:"3:24P",date:"01/01/27"}[t.kind];
      let value = clock || "42°C";
      if (/^(fan|pump|gpu\.fan|rpm)/.test(t.kind)) value = "1240";
      if (/load|percent|battery|^memory$/.test(t.kind)) value = "64%";
      if (/power|watts/.test(t.kind)) value = "89";
      if (/clock/.test(t.kind)) value = "4210";
      if (n.custom.has(t.kind)) value = "--";
      if (t.kind !== "blank") {
        if (isText || t.style === "l") {
          print(ctx,isText ? label : value,x,24,width-4,t.style === "l" ? 38 : 24,n.custom.has(t.kind) ? "#8091a4" : t.color);
        } else {
          const chart = t.style === "g" && !clock && !n.custom.has(t.kind);
          print(ctx,label,x,10,width-4,15,t.color);
          print(ctx,value,x,chart ? 26 : 33,width-4,chart ? 15 : 23,n.custom.has(t.kind) ? "#8091a4" : ink);
          if (chart) {
            ctx.fillStyle = t.color;
            for (let j=4;j<width-4;j+=3) {
              const height = Math.round(6+3*Math.sin(j/9)+2*Math.cos(j/4));
              ctx.fillRect(left+j,47-height,2,height);
            }
          }
        }
      }
      left = right;
    }
  }
  byId("name").oninput = e => { page.name = e.target.value; update(); };
  byId("background").oninput = e => { page.background = e.target.value; update(); };
  byId("add").onclick = () => { if (page.tiles.length < 6) { page.tiles.push(n.part("time",page.tiles.length)); render(); } };
  byId("copy").onclick = async () => {
    const code = byId("code").value;
    if (!code) return;
    try {
      await navigator.clipboard.writeText(code);
      if (byId("code").value === code) status("Copied. Paste the code into a NEXUS page in Devices.");
    } catch {
      byId("code").select();
      status("Press Ctrl+C to copy the selected code.");
    }
  };
  byId("load").onclick = () => {
    revision++;
    try {
      load(n.parse(byId("paste").value.trim()));
      byId("importError").textContent = "";
    } catch (e) { byId("importError").textContent = e.message; }
  };
  byId("catalog").onchange = () => {
    const screen = imported.catalog[byId("catalog").selectedIndex];
    if (screen) load(screen.page,[...imported.omitted,...screen.warnings]);
  };
  byId("profile").onchange = async event => {
    const file = event.target.files[0], current = ++revision;
    if (!file) return;
    byId("choose").hidden = true;
    byId("importError").textContent = "";
    try {
      if (file.size > 1048576) throw new Error("Choose a JSON profile up to 1 MiB.");
      const text = await file.text();
      if (revision !== current) return;
      imported = n.read(text);
      const catalog = byId("catalog");
      catalog.replaceChildren(...imported.catalog.map(({page},i) => new Option((i+1)+" · "+page.name,i)));
      catalog.selectedIndex = 0;
      byId("choose").hidden = imported.catalog.length < 2;
      catalog.onchange();
    } catch (e) {
      if (revision === current) byId("importError").textContent = e.message;
    }
  };
  load(n.example());

  const art = byId("art");
  function artwork() {
    const w = Number(byId("width").value), h = Number(byId("height").value);
    const valid = [w,h].every(n => Number.isInteger(n) && n >= 32 && n <= 1024);
    byId("png").disabled = !valid;
    byId("artStatus").textContent = valid ? "" : "Use whole sizes from 32 to 1024 pixels.";
    if (!valid) return;
    art.width = w;
    art.height = h;
    const ctx = art.getContext("2d"), ink = byId("ink").value;
    ctx.fillStyle = byId("paper").value;
    ctx.fillRect(0,0,w,h);
    ctx.fillStyle = ink;
    ctx.fillRect(w*.12,h*.17,w*.23,Math.max(2,h*.04));
    ctx.fillRect(w*.39,h*.17,w*.06,Math.max(2,h*.04));
    const sub = byId("subtitle").value;
    print(ctx,byId("title").value,w/2,h*(sub ? .48 : .55),w*.8,h*.3,ink);
    if (sub) print(ctx,sub,w/2,h*.76,w*.8,h*.12,ink);
  }
  byId("fields").oninput = artwork;
  byId("png").onclick = () => {
    if (byId("png").disabled) return;
    const link = node("a");
    link.download = "noCUE-label-"+art.width+"x"+art.height+".png";
    link.href = art.toDataURL("image/png");
    link.click();
  };
  artwork();
})();
