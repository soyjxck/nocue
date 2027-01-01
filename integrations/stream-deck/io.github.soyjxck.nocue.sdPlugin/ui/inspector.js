// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

window.connectElgatoStreamDeckSocket = (port, uuid, event, info, actionInfo) => {
  const { action, context = uuid, payload } = JSON.parse(actionInfo);
  const kind = action.split(".").at(-1);
  const field = kind === "lighting" ? "effect" : kind;
  const settings = { ...payload.settings };
  const byId = id => document.getElementById(id);
  const mode = byId("mode");
  const choice = byId("choice");
  const level = byId("brightness");
  const status = byId("status");
  const socket = new WebSocket("ws://127.0.0.1:" + port);
  let catalogue;

  function send(event, payload) {
    if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ event, action, context, payload }));
  }

  if (kind === "scene") {
    mode.replaceChildren(new Option("Select scene", "select"), new Option("Clear manual scene", "clear"));
    mode.value = settings.mode === "clear" ? "clear" : "select";
  } else if (kind === "lighting") {
    mode.replaceChildren(new Option("Choose an action", ""), new Option("Toggle lights", "toggle"),
      new Option("Turn lights on", "on"), new Option("Turn lights off", "off"),
      new Option("Set brightness", "brightness"), new Option("Set effect", "effect"));
    mode.value = settings.mode ?? "";
  }
  byId("modeRow").hidden = kind !== "lighting" && kind !== "scene";
  byId("unitRow").hidden = kind !== "sensor";
  byId("unit").value = settings.unit === "F" ? "F" : "C";
  level.value = settings.brightness ?? "";
  byId("label").value = settings.label ?? "";
  const title = { scene: "Scene", profile: "Profile", sensor: "Sensor", effect: "Effect" }[field];
  byId("title").textContent = title;

  function update() {
    const items = catalogue?.items ?? [];
    const showChoices = (kind !== "lighting" || mode.value === "effect") &&
      (kind !== "scene" || mode.value === "select");
    byId("choiceRow").hidden = !showChoices;
    byId("brightnessRow").hidden = mode.value !== "brightness";

    const value = settings[field];
    const counts = new Map();
    for (const item of items) counts.set(item.name, (counts.get(item.name) ?? 0) + 1);
    const options = items.map(({ id, name }) =>
      new Option(counts.get(name) > 1 ? name + " · " + id : name || id, id));
    const missing = value && !items.some(item => item.id === value);
    if (missing) options.push(new Option("Unavailable · " + value, value));
    choice.replaceChildren(new Option("Choose " + title.toLowerCase(), ""), ...options);
    choice.value = value ?? "";
    choice.disabled = items.length === 0;

    byId("hint").textContent = {
      sensor: "Press to refresh. A dash means the reading is unavailable.",
      scene: "Clearing a manual scene leaves automatic triggers enabled.",
      profile: "Sets the saved base profile. A scene can override it.",
      lighting: mode.value === "effect" ? "A new effect loads its usual colours and speed." :
        "Changes the saved lighting settings. Scenes and zones can override them.",
    }[kind];

    if (!catalogue) status.textContent = "Waiting for noCUE…";
    else if (!catalogue.online) status.textContent = "Open noCUE and enable Dashboard and API in Settings → Local connections.";
    else if (kind !== "sensor" && !catalogue.configured) status.textContent = "Waiting for noCUE settings…";
    else if (showChoices && missing) status.textContent = "The saved choice is unavailable. Reconnect it or choose another.";
    else if (showChoices && !items.length) status.textContent = kind === "scene" ?
      "Save a scene in noCUE first." : "No choices available in noCUE.";
    else if (mode.value === "brightness" && !level.validity.valid) status.textContent = "Enter a whole number from 0 to 100.";
    else status.textContent = "";
  }

  function save() {
    if (!byId("modeRow").hidden) settings.mode = mode.value;
    if (kind === "sensor") settings.unit = byId("unit").value;
    if (mode.value === "brightness") settings.brightness = level.validity.valid ? level.valueAsNumber : null;
    settings.label = byId("label").value;
    send("setSettings", settings);
    update();
  }

  choice.onchange = () => { settings[field] = choice.value; save(); };
  mode.onchange = byId("unit").onchange = level.oninput = byId("label").oninput = save;
  update();
  socket.onopen = () => {
    socket.send(JSON.stringify({ event, uuid }));
    byId("settings").disabled = false;
    send("sendToPlugin", { request: "choices" });
  };
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (message.event === "sendToPropertyInspector" && message.context === context) {
      catalogue = message.payload;
      update();
    }
  };
  socket.onclose = () => {
    byId("settings").disabled = true;
    status.textContent = "Stream Deck disconnected. Reselect this key.";
  };
};
