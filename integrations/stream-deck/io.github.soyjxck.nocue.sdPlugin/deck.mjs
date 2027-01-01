// SPDX-License-Identifier: GPL-3.0-or-later
import { applyChange, readState } from "./api.mjs";
import { choices, describe, keyImage } from "./keys.mjs";

const actions = new Map(["sensor", "scene", "profile", "lighting"]
  .map(kind => ["io.github.soyjxck.nocue." + kind, kind]));

export function connect(args, Socket = WebSocket, read = readState, write = applyChange, clock = globalThis) {
  function arg(name) {
    const i = args.indexOf(name);
    return i < 0 ? undefined : args[i + 1];
  }
  const port = Number(arg("-port"));
  const uuid = arg("-pluginUUID");
  const event = arg("-registerEvent");
  if (!uuid || !event || !Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error("Start this plugin from Stream Deck.");
  }

  const socket = new Socket("ws://127.0.0.1:" + port);
  const keys = new Map();
  let inspector, state, timer, pending;
  let changing = false;

  function send(message) {
    if (socket.readyState === Socket.OPEN) socket.send(JSON.stringify(message));
  }

  function render() {
    for (const [context, key] of keys) {
      const image = keyImage(key.kind, describe(key.kind, key.settings, state));
      if (image !== key.image) {
        send({ event: "setImage", context, payload: { image } });
        key.image = image;
      }
    }
    if (inspector) {
      const payload = choices(inspector.kind, state);
      const signature = JSON.stringify(payload);
      if (signature !== inspector.signature) {
        send({ event: "sendToPropertyInspector", context: inspector.context, payload });
        inspector.signature = signature;
      }
    }
  }

  function inUse() {
    return keys.size > 0 || !!inspector;
  }

  // noCUE serves one connection at a time. All keys share the same read,
  // and polling pauses while a change is submitted.
  function refresh() {
    if (pending) return pending;
    clock.clearTimeout(timer);
    pending = read().catch(() => null).then(result => {
      pending = undefined;
      if (!inUse()) return;
      state = result;
      render();
      if (!changing) timer = clock.setTimeout(refresh, 1000);
    });
    return pending;
  }

  async function press(context, key, settings) {
    const feedback = ok => {
      if (keys.get(context) === key) send({ event: ok ? "showOk" : "showAlert", context });
    };
    if (changing) return feedback(false);
    if (key.kind === "sensor") {
      await refresh();
      if (!state) feedback(false);
      return;
    }
    if (!state || !describe(key.kind, settings, state).change) return feedback(false);

    changing = true;
    try {
      // A scene may have been removed, or another program may have flipped
      // the lights. Re-read before choosing the exact value to send.
      await refresh();
      if (keys.get(context) !== key) return;
      const { change } = describe(key.kind, settings, state);
      if (!change) return feedback(false);
      await write(change);
      feedback(true);
    } catch {
      // A timed-out write may have reached noCUE. Never replay it.
      feedback(false);
    } finally {
      changing = false;
      if (inUse()) refresh();
    }
  }

  function receive({ event, action, context, payload, device }) {
    if (event === "systemDidWakeUp") {
      state = undefined;
      render();
      if (inUse() && !changing) refresh();
      return;
    }
    if (event === "deviceDidDisconnect") {
      for (const [id, key] of keys) {
        if (key.device !== device) continue;
        keys.delete(id);
        if (inspector?.context === id) inspector = undefined;
      }
    } else {
      const kind = actions.get(action);
      if (!kind || !context) return;
      const key = keys.get(context);
      if (event === "willAppear") {
        keys.set(context, { kind, settings: payload?.settings ?? {}, device });
        render();
        if (state === undefined && !changing) refresh();
      } else if (event === "sendToPlugin" && payload?.request === "choices") {
        inspector = { context, kind };
        render();
        if (!changing) refresh();
      } else if (event === "propertyInspectorDidDisappear" || event === "willDisappear") {
        if (event === "willDisappear") keys.delete(context);
        if (inspector?.context === context) inspector = undefined;
      } else if (key?.kind === kind && event === "didReceiveSettings") {
        keys.set(context, { ...key, settings: payload?.settings ?? {} });
        render();
      } else if (key?.kind === kind && event === "keyDown") {
        return press(context, key, payload?.settings ?? key.settings);
      }
    }
    if (!inUse()) {
      clock.clearTimeout(timer);
      state = undefined;
    }
  }

  socket.onopen = () => send({ event, uuid });
  socket.onmessage = ({ data }) => {
    let message;
    try { message = JSON.parse(data); } catch { return; }
    if (message?.event) return receive(message);
  };
  socket.onclose = () => {
    clock.clearTimeout(timer);
    keys.clear();
    inspector = undefined;
  };
  return socket;
}
