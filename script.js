// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
const one = (selector) => document.querySelector(selector);
const many = (selector) => document.querySelectorAll(selector);
const press = (selector, current) => {
  for (const button of many(selector)) button.setAttribute("aria-pressed", String(button === current));
};

for (const button of many("[data-shot]")) {
  button.addEventListener("click", () => {
    press("[data-shot]", button);
    for (const view of many("[data-view]")) view.hidden = view.dataset.view !== button.dataset.shot;
  });
}
// Let keyboard users move between screenshots without tabbing across the gallery.
one(".switch").addEventListener("keydown", (event) => {
  const buttons = [...many("[data-shot]")];
  const i = buttons.indexOf(event.target);
  if (i < 0) return;
  const target = {
    ArrowLeft: (i + buttons.length - 1) % buttons.length,
    ArrowRight: (i + 1) % buttons.length,
    Home: 0,
    End: buttons.length - 1,
  }[event.key];
  if (target === undefined) return;
  event.preventDefault();
  buttons[target].focus();
  buttons[target].click();
});
for (const button of many("[data-color]")) {
  button.addEventListener("click", () => {
    press("[data-color]", button);
    one(".art").dataset.tone = button.dataset.color;
    one("#color-name").textContent = button.getAttribute("aria-label");
  });
}
const menu = one(".menu");
document.addEventListener("click", (e) => {
  if (menu && (!menu.contains(e.target) || e.target.closest("a"))) menu.open = false;
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && menu?.open) {
    menu.open = false;
    menu.querySelector("summary").focus();
  }
});

function svg(tag, attrs) {
  const element = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [name, value] of Object.entries(attrs)) element.setAttribute(name, value);
  return element;
}

// A set of fine, intersecting streamlines behind the desktop window.
if (one("#wind")) {
  for (let n = 0; n < 70; n++) {
    const d =
      "M-30 " +
      (65 + 5.9 * n) +
      " C230 " +
      (37 + n * 6.5) +
      " 220 " +
      (635 - n * 4.7) +
      " 670 401 S1240 " +
      (-70 + 9.1 * n) +
      " 1530 " +
      (56 + n * 5.8);
    one("#wind").append(svg("path", { d }));
  }
}

const textNode = (tag, text) => {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
};

// Case names refer to a wiring configuration, not a USB device of their own.
const controllerNotes = {
  "0C32": "Coolant temperature, pump speed and six fan speeds verified on one H150i ELITE LCD XT.",
  "0C2A": "Six fan ports and lighting, including 5000T RGB case strips with the matching connection.",
  "0C3F":
    "Cooling and lighting depend on the attached devices. Case lighting on the 5000T and 9000D AIRFLOW requires a LINK adapter.",
};
const modelAliases = {
  "0C32": "H150i ELITE LCD XT",
  "0C2A": "5000T RGB",
  "0C3F": "5000T 9000D AIRFLOW",
};
const roleNames = {
  keys: "extra buttons",
  lights: "lighting",
  meter: "monitoring",
  cooler: "cooling controller",
  screen: "LCD",
  "—": "No direct driver listed",
};
function describeDevice(pid, role) {
  if (role === "Control refused") return "Control refused for this product ID";
  if (controllerNotes[pid]) return controllerNotes[pid];
  const label = role
    .split(", ")
    .map((part) => roleNames[part] ?? part)
    .join(", ");
  return label.charAt(0).toUpperCase() + label.slice(1);
}

function findDevices(term) {
  if (!term) return ["0C32", "0C3F", "0C2A"].map((pid) => devices.find((item) => item[0] === pid));
  // A pasted hardware ID must match exactly, even if a different vendor reuses the PID.
  if (term.includes("vid_") && !/\bvid_1b1c\b/.test(term)) return [];
  if (term.includes("pid_")) {
    const hardwareId = term.match(/\bpid_([0-9a-f]{4})\b/);
    return hardwareId ? devices.filter(([pid]) => pid === hardwareId[1].toUpperCase()) : [];
  }
  const query = term.replace(/^corsair[\s-]+(?=\S)/, "").replace(/^0x/, "");
  if (/^[0-9a-f]{4}$/.test(query) && devices.some(([pid]) => pid === query.toUpperCase())) {
    return devices.filter(([pid]) => pid === query.toUpperCase());
  }
  const words = query.split(/[\s-]+/).filter(Boolean);
  if (!words.length) return [];
  return devices.filter(([pid, name]) => {
    const label = [pid, name, modelAliases[pid]].join(" ").toLowerCase();
    return words.every((word) => label.includes(word));
  });
}
function searchDevices(count) {
  const term = one("#query").value.trim().toLowerCase();
  const results = findDevices(term);
  one("#count").textContent = term
    ? results.length + (results.length === 1 ? " match" : " matches")
    : "Example controllers";
  const list = one("#matches");
  list.replaceChildren();
  for (const [pid, name, role] of results.slice(0, count)) {
    const row = document.createElement("div");
    const copy = document.createElement("div");
    const label = describeDevice(pid, role);
    copy.append(textNode("strong", name), textNode("span", label));
    row.append(textNode("code", pid), copy);
    list.append(row);
  }
  if (!results.length)
    list.append(
      textNode(
        "p",
        "No match in the Corsair USB list. Check the controller or receiver ID in the compatibility guide.",
      ),
    );
  const more = one("#more");
  more.hidden = results.length <= count;
  more.onclick = () => searchDevices(count + 8);
}
if (one("#query")) {
  one("#query").addEventListener("input", () => searchDevices(5));
  searchDevices(5);
}
