// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// Pixels use the same normalized coordinates in the preview and on every strip.
// Device names are for display only. A reconnect must never move saved settings
// to an unrelated zone just because it now has the same index.
const Studio = (() => {
  const width = 96, height = 54;
  const maxLayers = 8, maxZones = 64, maxPixels = 16384;
  const effects = {
    solid: "Solid colour", gradient: "Gradient", wave: "Colour wave", pulse: "Pulse",
    screen: "Screen colours", spectrum: "Audio spectrum", bass: "Bass glow"
  };
  const clamp = (n, lo, hi) => Math.max(lo, Math.min(hi, n));
  const number = (n, lo, hi, fallback) => Number.isFinite(n) ? clamp(Math.round(n), lo, hi) : fallback;
  const colour = (s, fallback) => typeof s === "string" && /^#[0-9a-f]{6}$/i.test(s) ? s : fallback;
  const vector = hex => [1, 3, 5].map(i => parseInt(hex.slice(i, i+2), 16));

  function layer(item) {
    const kind = typeof item?.kind === "string" && Object.hasOwn(effects, item.kind) ? item.kind : "wave";
    return {
      kind, visible: item?.visible !== false,
      blend: ["normal", "add", "multiply", "screen"].includes(item?.blend) ? item.blend : "normal",
      opacity: number(item?.opacity, 0, 100, 100),
      from: colour(item?.from, "#57ead2"), to: colour(item?.to, "#a274fa"),
      speed: number(item?.speed, 1, 30, 6), angle: number(item?.angle, 0, 360, 30)
    };
  }

  function restore(text) {
    try {
      if (typeof text === "string" && text.length <= 128 * 1024) {
        const saved = JSON.parse(text);
        if (Array.isArray(saved.layers) && saved.layers.length && saved.layers.length <= maxLayers) {
          return {
            layers: saved.layers.map(layer),
            layout: Array.isArray(saved.layout) ? saved.layout.slice(0, 256) : []
          };
        }
      }
    } catch { /* An interrupted save must not prevent editing. */ }
    return {layers: [layer({kind:"wave"})], layout: []};
  }

  function inventory(doc) {
    const seen = new Set();
    if (!Array.isArray(doc?.zones) || doc.zones.length > 256 ||
        typeof doc.lights !== "boolean" || !Number.isInteger(doc.brightness) ||
        doc.brightness < 0 || doc.brightness > 100) throw Error("Invalid studio response");
    for (const z of doc.zones) {
      if (!z || typeof z.id !== "string" || !/^[a-zA-Z0-9_-]{1,100}$/.test(z.id) || seen.has(z.id) ||
          typeof z.name !== "string" || !Number.isInteger(z.leds) || z.leds < 1 || z.leds > 4096) {
        throw Error("Invalid lighting zone");
      }
      seen.add(z.id);
    }
    return doc;
  }

  function arrange(zones, saved) {
    if (!zones.length) return [];
    const cols = Math.min(8, zones.length, Math.ceil(Math.sqrt(zones.length * 16/9)));
    const rows = Math.ceil(zones.length / cols);
    // Give saved zones first choice of the frame budget. Never rely on
    // local storage to bound the amount of work done by the canvas.
    const previous = zones.map(z => saved.find(v => v?.id === z.id && v.leds === z.leds));
    const included = new Set();
    let left = maxPixels;
    for (const known of [true,false]) {
      for (const [i,z] of zones.entries()) {
        if (Boolean(previous[i]) !== known || previous[i]?.included === false) continue;
        if (included.size < maxZones && left >= z.leds) {
          included.add(z.id);
          left -= z.leds;
        }
      }
    }
    return zones.map(({id, name, leds}, i) => {
      const old = previous[i];
      const shape = ["strip","ring","grid"].includes(old?.shape) ? old.shape :
        /fan|pump|ring/i.test(name) ? "ring" : /keyboard/i.test(name) ? "grid" : "strip";
      const row = Math.floor(i / cols), columnsHere = Math.min(cols, zones.length - row * cols);
      const columnOffset = 0.5 + i % cols - columnsHere / 2;
      return {id, name, leds, shape, included:included.has(id), reverse: old?.reverse === true,
        size: number(old?.size, 2, 85, Math.max(5, Math.round((shape === "ring" ? 43 : 70) / cols))),
        angle: number(old?.angle, 0, 360, 0),
        x: number(old?.x, 0, 100, Math.round(50 + columnOffset * 100 / cols)),
        y: number(old?.y, 0, 100, Math.round(100 * (0.5 + row) / rows))
      };
    });
  }

  // One point per physical LED. Grid order runs across rows, top to bottom.
  function points(z) {
    const angle = z.angle * Math.PI / 180;
    const sin = Math.sin(angle), cos = Math.cos(angle);
    const cols = Math.ceil(Math.sqrt(z.leds * 3));
    const rows = Math.ceil(z.leds / cols);
    return Array.from({length:z.leds}, (_, idx) => {
      const i = z.reverse ? z.leds - 1 - idx : idx;
      let u = z.leds === 1 ? 0 : i / (z.leds - 1) - 0.5, v = 0;
      if (z.shape === "ring" && z.leds > 1) {
        const a = 2 * Math.PI * i / z.leds;
        u = Math.sin(a) / 2;
        v = -Math.cos(a) / 2;
      } else if (z.shape === "grid" && rows > 1) {
        u = i % cols / (cols - 1) - 0.5;
        v = (Math.floor(i / cols) - (rows - 1) / 2) / (cols - 1);
      }
      return {
        x: clamp((z.x + (u * cos - v * sin) * z.size) / 100, 0, 1),
        y: clamp((z.y + (v * cos + u * sin) * z.size * width / height) / 100, 0, 1)
      };
    });
  }

  function needs(layers) {
    const kinds = layers.filter(l => l.visible && l.opacity).map(l => l.kind);
    return {
      any: kinds.length > 0, screen: kinds.includes("screen"),
      audio: kinds.includes("spectrum") || kinds.includes("bass")
    };
  }

  // Display on a log frequency scale. The first bin is the DC component.
  function analyse(bytes, sampleRate) {
    const bands = new Float32Array(24);
    const bin = i => clamp(Math.round(40 * Math.pow(300, i / bands.length) *
      2 * bytes.length / sampleRate), 1, bytes.length - 1);
    for (let i = 0; i < bands.length; i++) {
      const first = bin(i), end = Math.max(first + 1, bin(i+1));
      let peak = 0;
      for (let j = first; j < end; j++) peak = Math.max(peak, bytes[j]);
      bands[i] = peak / 255;
    }
    return bands;
  }

  function pixel(x, y) {
    return 4 * (Math.min(height - 1, Math.floor(y * height)) * width +
      Math.min(width - 1, Math.floor(x * width)));
  }

  // Paint the scene once at capture resolution. Only this downsampled colour
  // field is used for the preview and LED sampling, never full-resolution video.
  function paint(dst, layers, seconds, screen, bands) {
    dst.fill(0);
    for (let i = 3; i < dst.length; i+=4) dst[i] = 255;
    for (const l of layers) {
      if (!l.visible || !l.opacity || (l.kind === "screen" && !screen) ||
          ((l.kind === "spectrum" || l.kind === "bass") && !bands)) continue;
      const a = vector(l.from), b = vector(l.to);
      const angle = l.angle * Math.PI / 180, dx = Math.cos(angle), dy = Math.sin(angle);
      const phase = seconds * l.speed * 2 * Math.PI / 60;
      const pulse = (1 - Math.cos(phase)) / 2;
      const peak = l.kind === "bass" ? Math.max(...bands.subarray(0, 5)) : 0;
      for (let row = 0; row < height; row++) {
        const y = row / (height - 1);
        for (let col = 0; col < width; col++) {
          const x = col / (width - 1);
          const index = (row * width + col) * 4;
          let f = 0, opacity = l.opacity / 100;
          switch (l.kind) {
            case "gradient":
              f = clamp(0.5 + (x-0.5)*dx + (y-0.5)*dy, 0, 1);
              break;
            case "wave":
              f = (1 + Math.sin(2 * Math.PI * (x*dx + y*dy) - phase)) / 2;
              break;
            case "pulse": f = pulse; break;
            case "bass": opacity *= peak; break;
            case "spectrum": {
              const level = bands[Math.floor(col * bands.length / width)];
              opacity *= clamp((level + y - 1) * 12, 0, 1);
              f = x;
              break;
            }
          }
          for (let channel = 0; channel < 3; channel++) {
            const i = index + channel, under = dst[i];
            let rgb = l.kind === "screen" ? screen[i] : a[channel] * (1-f) + b[channel] * f;
            switch (l.blend) {
              case "add": rgb = Math.min(255, rgb + under); break;
              case "multiply": rgb *= under / 255; break;
              case "screen": rgb = 255 - (255 - rgb) * (255 - under) / 255; break;
            }
            dst[i] = under + (rgb - under) * opacity;
          }
        }
      }
    }
  }

  const hex = Array.from({length:256}, (_, i) => i.toString(16).padStart(2,"0"));
  function packet(data, zones) {
    let total = 0;
    if (!zones.length || zones.length > maxZones) throw Error("Check the selected zones.");
    return {zones: zones.map(({id, leds, positions}) => {
      total += leds;
      if (total > maxPixels || positions.length !== leds) throw Error("Check the LED count.");
      let rgb = "";
      for (const p of positions) {
        const offset = pixel(p.x, p.y);
        rgb += hex[data[offset]] + hex[data[offset+1]] + hex[data[offset+2]];
      }
      return {id, rgb};
    })};
  }

  return {width, height, maxLayers, maxZones, maxPixels, effects, layer, restore, inventory,
    arrange, points, needs, analyse, pixel, paint, packet};
})();
if (typeof module !== "undefined") module.exports = Studio;
