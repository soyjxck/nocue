// SPDX-License-Identifier: GPL-3.0-or-later
// ELITE LCD limits and iCUE handoff: https://www.corsair.com/us/en/explorer/diy-builder/cpu-coolers/how-to-make-a-gif-for-elite-lcd/
// GIF89a format, including Appendix F: https://www.w3.org/Graphics/GIF/spec-gif89a.txt
"use strict";
(() => {
  const side = 480, maxBytes = 30_000_000;
  const damaged = "Could not read this picture. Save it again or choose another one.";
  const tooLarge = "The GIF exceeds 30 MB. Lower the frame rate or choose an earlier last frame.";

  // Check the work requested before handing compressed pixels to the browser.
  // The source limits follow crates/screen/src/load.rs.
  function inspect(data) {
    const bytes = new Uint8Array(data), view = new DataView(data);
    const signature = String.fromCharCode(...bytes.subarray(0,8));
    function still(type,w,h) {
      if (!w || !h) throw new Error(damaged);
      if (w*h > 26_000_000) throw new Error("Choose a picture with at most 26 megapixels.");
      return {type,delays:[10]};
    }
    if (signature === "\x89PNG\r\n\x1a\n" && bytes.length >= 24 && view.getUint32(12) === 0x49484452) {
      return still("image/png",view.getUint32(16),view.getUint32(20));
    }
    if (signature.startsWith("\xff\xd8\xff")) {
      let at = 2;
      while (bytes[at] === 0xff) {
        while (bytes[at] === 0xff) at++;
        const marker = bytes[at++];
        if (at+2 > bytes.length || marker === 0xda || marker === 0xd9) break;
        const length = view.getUint16(at);
        if (length < 2 || at+length > bytes.length) break;
        if (marker >= 0xc0 && marker <= 0xc3 && length >= 8) {
          return still("image/jpeg",view.getUint16(at+5),view.getUint16(at+3));
        }
        at += length;
      }
      throw new Error(damaged);
    }
    if (!/^GIF8[79]a/.test(signature)) throw new Error("Choose a PNG, JPEG or GIF.");
    if (bytes.length < 13) throw new Error(damaged);
    const word = i => view.getUint16(i,true);
    const width = word(6), height = word(8);
    if (!width || !height) throw new Error(damaged);
    if (Math.max(width,height) > 4096) throw new Error("Choose a GIF up to 4096 × 4096 pixels.");
    const tableSize = flags => flags & 128 ? 6 << (flags & 7) : 0;
    let at = 13+tableSize(bytes[10]), delay = 10;
    const delays = [];
    while (at < bytes.length) {
      const tag = bytes[at++];
      if (tag === 0x3b && delays.length) return {type:"image/gif",delays};
      if (tag === 0x21) {
        const extension = bytes[at++];
        if (extension === 0xf9) {
          if (bytes[at] !== 4 || at+6 > bytes.length) throw new Error(damaged);
          delay = word(at+2) || 10;
        }
      } else if (tag === 0x2c && at+10 <= bytes.length) {
        const w = word(at+4), h = word(at+6);
        if (!w || !h || word(at)+w > width || word(at+2)+h > height) throw new Error(damaged);
        delays.push(delay);
        if (delays.length > 600 || delays.length*width*height > 500_000_000) {
          throw new Error("Choose a smaller GIF with at most 600 frames and 500 million pixels total.");
        }
        delay = 10;
        at += 10+tableSize(bytes[at+8]); // Descriptor, local colour table and LZW code size.
      } else throw new Error(damaged);
      while (bytes[at]) at += bytes[at]+1;
      at++;
    }
    throw new Error(damaged);
  }

  // GIF delays are hundredths of a second. Keep the original timeline while
  // skipping pictures that would have ended before the next display slot.
  function timeline(delays,rate,last) {
    if (!Number.isInteger(last) || last < 1 || last > delays.length) {
      throw new Error("Choose a last frame from 1 to "+delays.length+".");
    }
    if (![5,10,20,25].includes(rate)) throw new Error("Choose a frame rate from the list.");
    const minimum = 100/rate, frames = [];
    let elapsed = 0, next = 0;
    for (let i=0;i<last;i++) {
      elapsed += delays[i];
      if (elapsed <= next) continue;
      const end = Math.max(elapsed,next+minimum);
      frames.push({index:i,delay:end-next});
      next = end;
    }
    // Preserve motion even when the entire loop is shorter than two slots.
    if (last > 1 && elapsed < 2*minimum) return [{index:0,delay:minimum},{index:last-1,delay:minimum}];
    const tail = frames.at(-1);
    if (frames.length > 1 && next > elapsed) {
      const prev = frames.at(-2);
      prev.delay -= next-elapsed;
      if (prev.delay < minimum) {
        prev.delay += tail.delay;
        frames.pop();
      }
    }
    return frames;
  }

  // Build a local palette per frame. Group similar RGB values first so a photo
  // and a logo both need at most 32,768 bins, then split along the widest channel.
  function indexed(rgba) {
    const bins = new Array(32768), colors = [];
    const keys = new Uint16Array(side*side);
    for (let i=0; i<keys.length; i++) {
      const r = rgba[4*i], g = rgba[4*i+1], b = rgba[4*i+2];
      const key = keys[i] = ((r>>3)<<10) | ((g>>3)<<5) | (b>>3);
      let bin = bins[key];
      if (!bin) {
        bin = bins[key] = {rgb:[0,0,0],count:0,index:0};
        colors.push(bin);
      }
      bin.rgb[0] += r;
      bin.rgb[1] += g;
      bin.rgb[2] += b;
      bin.count++;
    }
    const palette = new Uint8Array(768);
    let used = 0;
    function split(group,depth) {
      if (depth === 8 || group.length === 1) {
        const sums = [0,0,0];
        let total = 0;
        for (const bin of group) {
          bin.index = used;
          total += bin.count;
          for (let c=0;c<3;c++) sums[c] += bin.rgb[c];
        }
        for (let c=0;c<3;c++) palette[3*used+c] = Math.round(sums[c]/total);
        used++;
        return;
      }
      const low = [255,255,255], high = [0,0,0];
      for (const bin of group) {
        for (let c=0;c<3;c++) {
          const value = bin.rgb[c]/bin.count;
          low[c] = Math.min(low[c],value);
          high[c] = Math.max(high[c],value);
        }
      }
      const spread = high.map((v,i) => v-low[i]);
      const channel = spread.indexOf(Math.max(...spread));
      group.sort((a,b) => a.rgb[channel]/a.count - b.rgb[channel]/b.count);
      const mid = group.length >> 1;
      split(group.slice(0,mid),depth+1);
      split(group.slice(mid),depth+1);
    }
    split(colors,0);
    const pixels = new Uint8Array(keys.length);
    for (let i=0;i<keys.length;i++) pixels[i] = bins[keys[i]].index;
    return {palette,pixels};
  }

  // Eight-bit palette, 9–12 bit codes packed low bits first in 255-byte sub-blocks.
  function compress(pixels) {
    const bytes = new Uint8Array(pixels.length*2+16);
    const dictionary = new Map();
    let width = 9, next = 258, bits = 0, pending = 0, block = 1, at = 2;
    bytes[0] = 8;
    function emit(byte) {
      if (bytes[block] === 255) block = at++;
      bytes[block]++;
      bytes[at++] = byte;
    }
    function write(code) {
      pending |= code << bits;
      bits += width;
      while (bits >= 8) {
        emit(pending & 255);
        pending >>>= 8;
        bits -= 8;
      }
      // The decoder adds a dictionary entry one emitted code later.
      if (next === (1<<width) && width < 12) width++;
    }
    write(256);
    let prefix = pixels[0];
    for (let i=1;i<pixels.length;i++) {
      const key = prefix*256+pixels[i], match = dictionary.get(key);
      if (match !== undefined) {
        prefix = match;
        continue;
      }
      write(prefix);
      if (next < 4096) dictionary.set(key,next++);
      else {
        write(256);
        dictionary.clear();
        width = 9;
        next = 258;
      }
      prefix = pixels[i];
    }
    write(prefix);
    write(257);
    if (bits) emit(pending);
    return bytes.slice(0,at+1); // Includes the zero-length terminator.
  }

  function gif(loop) {
    const parts = [];
    let size = 0;
    function add(bytes) {
      size += bytes.length;
      if (size > maxBytes) throw new Error(tooLarge);
      parts.push(bytes instanceof Uint8Array ? bytes : Uint8Array.from(bytes));
    }
    const ascii = s => Array.from(s,ch => ch.charCodeAt(0));
    const dimensions = [side & 255,side >> 8,side & 255,side >> 8];
    return {
      frame(rgba,delay) {
        const {palette,pixels} = indexed(rgba), first = !parts.length;
        if (first) {
          add([...ascii("GIF89a"),...dimensions,0xf7,0,0]);
          add(palette);
          if (loop) add([0x21,0xff,11,...ascii("NETSCAPE2.0"),3,1,0,0,0]);
        }
        add([0x21,0xf9,4,4,delay & 255,delay >> 8,0,0]);
        add([0x2c,0,0,0,0,...dimensions,first ? 0 : 0x87]);
        if (!first) add(palette);
        add(compress(pixels));
      },
      finish() {
        add([0x3b]);
        return new Blob(parts,{type:"image/gif"});
      }
    };
  }

  async function open(file) {
    if (!file.size || file.size > 32*1024*1024) throw new Error("Choose a nonempty file up to 32 MiB.");
    const data = await file.arrayBuffer();
    const {type,delays} = inspect(data);
    if (delays.length === 1) {
      const first = await createImageBitmap(new Blob([data],{type}));
      return {first,delays,width:first.width,height:first.height,close:() => first.close()};
    }
    if (!globalThis.ImageDecoder || !await ImageDecoder.isTypeSupported(type)) {
      throw new Error("This browser cannot convert animated GIFs. Open the editor in a recent version of Edge or Chrome.");
    }
    const decoder = new ImageDecoder({data,type});
    try {
      await decoder.tracks.ready;
      if (decoder.tracks.selectedTrack?.frameCount !== delays.length) throw new Error(damaged);
      const {image:first} = await decoder.decode({frameIndex:0});
      return {first,decoder,delays,width:first.displayWidth,height:first.displayHeight,
        close() { first.close(); decoder.close(); }};
    } catch (e) {
      decoder.close();
      throw e;
    }
  }

  function draw(ctx,image,source,options) {
    const {width,height} = source, {fit,turn,zoom,x,y,matte} = options;
    const scale = side * zoom/100 / (fit ? Math.hypot(width,height) : Math.min(width,height));
    const w = width*scale, h = height*scale;
    const offset = (span,value) => Math.abs(span-side)*value/200;
    const dx = offset(turn%180 ? h : w,x), dy = offset(turn%180 ? w : h,y);
    ctx.fillStyle = matte;
    ctx.fillRect(0,0,side,side);
    ctx.save();
    try {
      ctx.translate(side/2+dx,side/2+dy);
      ctx.rotate(turn*Math.PI/180);
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(image,-w/2,-h/2,w,h);
    } finally {
      ctx.restore();
    }
  }

  // Keep a single preview frame and only one decoded export frame at a time.
  async function convert(source,options,frames,current,progress) {
    const output = gif(frames.length > 1);
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = side;
    const ctx = canvas.getContext("2d",{willReadFrequently:true});
    for (const [i,frame] of frames.entries()) {
      progress(i+1,frames.length);
      await new Promise(resolve => setTimeout(resolve,0));
      if (!current()) return;
      const image = frame.index === 0 ? source.first : (await source.decoder.decode({frameIndex:frame.index})).image;
      try {
        if (!current()) return;
        draw(ctx,image,source,options);
        output.frame(ctx.getImageData(0,0,side,side).data,frame.delay);
      } finally {
        if (image !== source.first) image.close();
      }
    }
    return output.finish();
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = {inspect,timeline,gif,draw};
    return;
  }
  const el = name => document.getElementById("elite"+name);
  const preview = el("Preview"), result = el("Result"), save = el("Save");
  const settings = el("Settings"), make = el("Make"), play = el("Play");
  let source, url, revision = 0;

  function status(text,error=false) {
    el("Status").textContent = text;
    el("Status").dataset.error = String(error);
  }
  function options() {
    return {fit:el("Fit").value === "fit",turn:Number(el("Turn").value),zoom:Number(el("Zoom").value),
      x:Number(el("X").value),y:Number(el("Y").value),matte:el("Matte").value};
  }
  function busy(running) {
    settings.disabled = make.disabled = el("Png").disabled = running || !source;
    el("Cancel").hidden = !running;
  }
  function stop() {
    result.removeAttribute("src");
    result.hidden = true;
    preview.hidden = false;
    play.textContent = "Play GIF";
  }
  function clear() {
    revision++;
    stop();
    if (url) URL.revokeObjectURL(url);
    url = undefined;
    save.removeAttribute("href");
    save.hidden = play.hidden = true;
    busy(false);
    status("");
  }
  function refresh() {
    clear();
    const ctx = preview.getContext("2d");
    if (!source) return ctx.clearRect(0,0,side,side);
    try {
      draw(ctx,source.first,source,options());
    } catch {
      source.close();
      source = undefined;
      busy(false);
      el("Info").textContent = "";
      el("Motion").hidden = true;
      ctx.clearRect(0,0,side,side);
      status("Could not preview this picture. Save it again or choose another one.",true);
    }
  }

  el("File").onchange = async event => {
    source?.close();
    source = undefined;
    refresh();
    el("Info").textContent = "";
    el("Motion").hidden = true;
    const file = event.target.files[0], version = revision;
    if (!file) return;
    status("Reading picture…");
    try {
      const picture = await open(file);
      if (version !== revision) return picture.close();
      source = picture;
      const count = source.delays.length;
      el("Info").textContent = source.width+" × "+source.height+" · "+(count === 1 ? "Still picture" : count+" frames");
      el("Motion").hidden = count === 1;
      el("Last").value = el("Last").max = String(count);
      el("X").value = el("Y").value = el("Turn").value = "0";
      el("Zoom").value = "100";
      refresh();
    } catch (error) {
      if (version === revision) status(error.name === "Error" ? error.message : damaged,true);
    }
  };
  settings.oninput = refresh;
  el("Cancel").onclick = () => { clear(); status("Cancelled."); };
  el("Png").onclick = () => {
    if (!source || el("Png").disabled) return;
    const link = document.createElement("a");
    link.download = "noCUE-ELITE-480x480.png";
    link.href = preview.toDataURL("image/png");
    link.click();
  };
  play.onclick = () => {
    if (!url || !result.hidden) return stop();
    result.src = url;
    result.hidden = false;
    preview.hidden = true;
    play.textContent = "Stop GIF";
  };
  make.onclick = async () => {
    if (!source || make.disabled) return;
    clear();
    busy(true);
    const version = revision, current = () => revision === version;
    try {
      const frames = timeline(source.delays,Number(el("Rate").value),Number(el("Last").value));
      const progress = (n,total) => {
        if (n === 1 || n%10 === 0 || n === total) status("Preparing frame "+n+" of "+total+"…");
      };
      const file = await convert(source,options(),frames,current,progress);
      if (!current()) return;
      url = URL.createObjectURL(file);
      save.href = url;
      save.hidden = false;
      play.hidden = frames.length === 1;
      if (play.hidden) {
        result.src = url;
        result.hidden = false;
        preview.hidden = true;
      }
      const size = file.size < 10000 ? Math.ceil(file.size/1000)+" kB" : (file.size/1e6).toFixed(2)+" MB";
      status("Ready · "+size+" · "+(frames.length === 1 ? "Still GIF" : frames.length+" frames · Loops continuously"));
    } catch (error) {
      if (current()) status(error.name === "Error" ? error.message : damaged,true);
    } finally {
      if (current()) busy(false);
    }
  };
  busy(false);
})();
