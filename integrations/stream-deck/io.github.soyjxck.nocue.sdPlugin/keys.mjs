// SPDX-License-Identifier: GPL-3.0-or-later
const titles = { sensor: "Sensor", scene: "Scene", profile: "Profile", lighting: "Lighting" };
const colors = { sensor: "#4be0cb", scene: "#cb9bff", profile: "#71beff", lighting: "#ffbd62" };
const units = { speed: "RPM", power: "W", load: "%", clock: "MHz", voltage: "V", current: "A", battery: "%" };

function reading(sensor, unit) {
  const { value, kind } = sensor;
  if (!Number.isFinite(value)) return { value: "—", detail: "No data", dim: true };
  if (kind === "switch") return { value: value ? "On" : "Off", detail: "Switch" };
  if (kind === "temperature") {
    const f = unit === "F";
    return { value: (f ? value * 1.8 + 32 : value).toFixed(1), detail: f ? "°F" : "°C" };
  }
  const digits = kind === "voltage" || kind === "current" ? 2 : 0;
  return { value: value.toFixed(digits), detail: Object.hasOwn(units, kind) ? units[kind] : "" };
}

// Construct changes from known fields and the current catalogue. A missing
// selection must never turn into a command (especially clearing a scene).
export function describe(kind, settings, state) {
  const { mode, brightness } = settings;
  const label = typeof settings.label === "string" && settings.label.trim();
  const title = titles[kind];
  const setup = { title, value: "Set up", detail: "noCUE", dim: true };
  const missing = { title: label || title, value: "—", detail: "Missing", dim: true };
  if (!state) return { title: label || title, value: state === null ? "Offline" : "…", detail: "noCUE", dim: true };

  if (kind === "sensor") {
    if (!settings.sensor) return setup;
    const sensor = state.sensors.find(item => item.key === settings.sensor);
    return sensor ? { title: label || sensor.name, ...reading(sensor, settings.unit) } : missing;
  }

  const c = state.controls;
  if (!c) return { title, value: "Wait", detail: "No config", dim: true };
  if (kind === "scene") {
    if (mode === "clear") return { title, value: label || "Clear", detail: "Manual", change: { id: null } };
    if (mode !== "select" || !settings.scene) return setup;
    const scene = state.scenes.find(item => item.id === settings.scene);
    if (!scene) return missing;
    return {
      title, value: label || scene.name, detail: scene.active ? "Active" : "Select",
      active: scene.active, change: { id: scene.id },
    };
  }
  if (kind === "profile") {
    if (!settings.profile) return setup;
    const profile = c.profiles.find(item => item.id === settings.profile);
    if (!profile) return missing;
    const base = profile.id === c.profile;
    const running = profile.id === state.profile;
    return {
      title, value: label || profile.name, active: base,
      detail: base ? (running ? "Active" : "Base") : (running ? "Running" : "Set base"),
      change: { profile: profile.id },
    };
  }
  if (kind === "lighting") {
    if (mode === "effect") {
      if (!settings.effect) return setup;
      const effect = c.effects.find(item => item.id === settings.effect);
      if (!effect) return missing;
      const active = c.effect === effect.id;
      return {
        title: "Effect", value: label || effect.name, detail: active ? "Default" : "Select",
        active, change: { effect: effect.id },
      };
    }
    if (mode === "brightness" && Number.isInteger(brightness) && brightness >= 0 && brightness <= 100) {
      return {
        title: label || "Brightness", value: brightness + "%", detail: "Now " + c.brightness + "%",
        active: c.brightness === brightness, change: { brightness },
      };
    }
    if (["on", "off", "toggle"].includes(mode)) {
      const toggle = mode === "toggle";
      const lights = toggle ? !c.lights : mode === "on";
      return {
        title: label || title, value: toggle ? "Toggle" : lights ? "On" : "Off",
        detail: c.lights ? "Now on" : "Now off", active: c.lights, change: { lights },
      };
    }
  }
  return setup;
}

export function choices(kind, state) {
  // Keep telemetry and unrelated data out of the property inspector.
  let items = [];
  if (kind === "sensor") items = state?.sensors ?? [];
  if (kind === "scene") items = state?.scenes ?? [];
  if (kind === "profile") items = state?.controls?.profiles ?? [];
  if (kind === "lighting") items = state?.controls?.effects ?? [];
  return {
    online: !!state, configured: !!state?.controls,
    items: items.map(item => ({ id: kind === "sensor" ? item.key : item.id, name: item.name })),
  };
}

function line(text, y, maxSize, color) {
  const chars = Array.from(text.replace(/[\u0000-\u001f\ufffe\uffff]/gu, " "));
  const display = chars.length > 10 ? chars.slice(0, 9).join("") + "…" : chars.join("");
  const width = Array.from(display).reduce((sum, ch) =>
    sum + (/[il1 .]/.test(ch) ? 0.36 : /[MW%]|[^\x00-\xff]/.test(ch) ? 1 : 0.68), 0);
  const size = Math.min(maxSize, Math.floor(128 / Math.max(1, width)));
  const safe = display.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  return `<text x="72" y="${y + Math.round(size * 0.34)}" font-size="${size}" fill="${color}">${safe}</text>`;
}

export function keyImage(kind, face) {
  const accent = face.dim ? "#b5bfd0" : colors[kind];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" viewBox="0 0 144 144">
    <rect width="144" height="144" fill="#10121b"/>
    <rect x="26" y="5" width="92" height="6" rx="3" fill="${accent}"/>
    <rect x="8" y="101" width="128" height="36" rx="12" fill="${accent}" opacity="${face.active ? 1 : 0.12}"/>
    <g text-anchor="middle" font-family="Segoe UI" font-weight="bold">
      ${line(face.title, 32, 23, accent)}
      ${line(face.value, 72, 48, "#ffffff")}
      ${line(face.detail, 118, 23, face.active ? "#10121b" : accent)}
    </g></svg>`;
  return "data:image/svg+xml;base64," + Buffer.from(svg).toString("base64");
}
