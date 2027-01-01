// SPDX-License-Identifier: GPL-3.0-or-later
import { request } from "node:http";

const host = "127.0.0.1";
const port = 6744;
const maxResponse = 2 * 1024 * 1024;

function call(endpoint, data, send) {
  const body = data && Buffer.from(JSON.stringify(data));
  if (body?.length > 512) throw new Error("Change too large");

  const options = {
    host, port, path: "/api/" + endpoint,
    // One connection per request. Never follow redirects or use a proxy.
    agent: false,
    method: body ? "POST" : "GET",
    headers: body ? {
      "Content-Type": "application/json",
      "Content-Length": body.length,
      Origin: "http://127.0.0.1:6744",
      "X-noCUE": endpoint,
    } : {},
    signal: AbortSignal.timeout(body ? 4000 : 2000),
  };

  return new Promise((resolve, reject) => {
    const req = send(options, res => {
      res.on("error", reject);
      if (res.statusCode !== 200 || res.headers["content-type"]?.split(";")[0] !== "application/json") {
        reject(new Error("noCUE returned " + res.statusCode));
        res.destroy();
        return;
      }
      const parts = [];
      let size = 0;
      res.on("data", chunk => {
        size += chunk.length;
        if (size > maxResponse) res.destroy(new Error("Response too large"));
        else parts.push(chunk);
      });
      res.on("end", () => {
        try {
          resolve(JSON.parse(Buffer.concat(parts).toString("utf8")));
        } catch (error) {
          reject(error);
        }
      });
    });
    req.on("error", reject);
    req.end(body);
  });
}

function entries(items, key = "id") {
  return Array.isArray(items) && items.every(item =>
    typeof item?.[key] === "string" && item[key] && typeof item.name === "string");
}

export async function readState(send = request) {
  const state = await call("state", undefined, send);
  const controls = state?.controls;
  if (!entries(state?.sensors, "key") || state.sensors.some(s => typeof s.kind !== "string") ||
      !entries(state?.scenes) || state.scenes.some(s => typeof s.active !== "boolean") ||
      (controls !== null && (!entries(controls?.profiles) || !entries(controls?.effects) ||
        typeof controls.lights !== "boolean" || !Number.isInteger(controls.brightness) ||
        controls.brightness < 0 || controls.brightness > 100 ||
        typeof controls.profile !== "string" || typeof controls.effect !== "string"))) {
    throw new Error("Invalid noCUE state");
  }
  return state;
}

export async function applyChange(change, send = request) {
  const endpoint = Object.hasOwn(change, "id") ? "scene" : "control";
  const answer = await call(endpoint, change, send);
  if (answer?.ok !== true) throw new Error("Change not confirmed");
}
