// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const {test} = require("node:test");
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const fan = require("../fan-control/profile.js");
const {
  models, eligible, parseCurve, curveText, duty, hotter, simulate, caseCurve, airflow, fanDefaults, setting, openProfile
} = require("./simulation.js");

// Reuse the repository's own test vectors without a Rust build or device.
const rust = name => readFileSync(join(__dirname, "../../crates", name + ".rs"), "utf8");
const driverTests = rust("psu/src/tests/curves");
const example = driverTests.match(/const POINTS: &str = "([^"]+)"/)[1];
const curve = parseCurve(example);
const sample = {pid: "1C0D", manual: true, duty: 45, rpm: 968, vrm: 40, air: 23, fault: "none"};

function tuples(source, names) {
  const list = source.split("for (" + names + ") in [")[1].split("]")[0];
  const values = Array.from(list.matchAll(/\(([\d.,\s]+)\)/g), m => m[1].split(",").map(Number));
  assert.ok(values.length, "No Rust test cases for " + names);
  return values;
}

test("noCUE option format, validation, clear, spaces and the 80-byte limit", () => {
  const core = rust("core/src/option");
  const bad = core.match(/for bad in \[([\s\S]*?)\]/)[1];
  const invalid = Array.from(bad.matchAll(/"[^"]*"/g), m => JSON.parse(m[0]));
  assert.ok(invalid.length >= 14);
  for (const text of invalid.concat([null, 0, " ", " 1:40,2:100", "1:30,\n2:100", "1:30,2.5:100", "１:３５,40:100"]))
    assert.throws(() => parseCurve(text), undefined, String(text));
  const padded = "1:30," + " ".repeat(70) + "2:100";
  assert.equal(padded.length, 80);
  assert.equal(parseCurve(padded).length, 2);
  assert.throws(() => parseCurve(padded.replace(",", ", ")));
  assert.equal(curveText(parseCurve("001 : 030, 45:30,125:100")), "1:30,45:30,125:100");
  assert.deepEqual(parseCurve(""), []);
  assert.equal(duty([], 40), null);
  assert.deepEqual(setting(example), {"psu.fanCurve": {choice: example}});
  for (const text of ["", example, padded, "001 : 030, 45:30,125:100"]) {
    assert.deepEqual(openProfile(JSON.stringify(setting(text), null, 2)), {text});
  }
});

test("Rust interpolation, rounding, plateaux and both probe limits", () => {
  const source = rust("psu/src/curve");
  const points = parseCurve(source.match(/Choice\("([0-9 :,]+)"\.into/)[1]);
  for (const [temp, request] of tuples(source, "input, duty")) assert.equal(duty(points, temp), request);
  for (const input of [null, 0, 0.99, NaN, Infinity, -Infinity, 150.25, "41"]) {
    assert.equal(duty(points, input), null);
    assert.equal(hotter(input, 40), null);
    assert.equal(hotter(40, input), null);
  }
  assert.equal(hotter(1, 1), 1);
  assert.equal(hotter(150, 125), 150);
  assert.equal(hotter(40, 125.1), null);
  assert.equal(hotter(30.125, 33.5), 33.5);
});

test("Desktop demo curve, target and automatic mode match the noCUE app test", () => {
  const demo = rust("app/src/demo/full");
  const check = rust("app/src/tests/many").split("fn power_supply_curve_checks_points_previews_the_requested_duty_and_clears()")[1];
  const text = check.match(/let text = "([0-9:,]+)"/)[1];
  const expected = Number(check.match(/state\(\)\.values\[&key\], ([\d.]+)/)[1]);
  const vrm = Number(demo.match(/let vrm = ([\d.]+);/)[1]);
  const air = Number(demo.match(/\("temperature\.case", "PSU case temperature", SensorKind::Temperature, ([\d.]+)\)/)[1]);
  const preview = simulate(parseCurve(text), {...sample, vrm, air, rpm: 0, manual: false});
  assert.deepEqual([preview.target, preview.ready, preview.next], [expected, false, null]);
});

test("The product list and permitted IDs match the Rust driver's tables", () => {
  const entries = [...rust("psu/src/data").matchAll(/pid: 0x([\da-f]+),\s*name: "([^"]+)"/g)];
  const products = Object.fromEntries(entries.map(([, pid, name]) => [pid.toUpperCase(), name]));
  assert.deepEqual(models, {...products, AXi: "AXi bridge"});
  const ids = rust("psu/src/protocol/fan").match(/matches!\(model\.pid, ([^)]+)\)/)[1].split("|");
  for (const pid of Object.keys(products)) {
    const expected = ids.some(range => {
      const [low, high = low] = range.split("..=").map(Number);
      return parseInt(pid, 16) >= low && parseInt(pid, 16) <= high;
    });
    assert.equal(eligible(pid), expected, pid);
    assert.equal(simulate(curve, {...sample, pid}).ready, expected, pid);
  }
  for (const pid of ["AXi", "LINK", "1CFF", "1C27abc"]) assert.equal(eligible(pid), false);
});

test("Rust warming, cooling and dual-sample examples keep the last confirmed floor", () => {
  const start = simulate(curve, sample);
  assert.equal(start.ready, true);
  assert.equal(start.next, 45);
  assert.equal(start.active, false);
  let fixed = 47;
  for (const [vrm, air, target, request] of tuples(driverTests, "vrm, case, target, request")) {
    const poll = simulate(curve, {...sample, duty: fixed, vrm, air}, true);
    assert.deepEqual([poll.target, poll.next, poll.active], [target, request, true]);
    fixed = poll.next;
  }
  fixed = 45;
  for (const [first, second, request] of tuples(driverTests, "first, second, duty")) {
    const poll = simulate(curve, {...sample, duty: fixed, vrm: first, recheck: {vrm: second, air: 23}}, true);
    assert.deepEqual([poll.next, poll.active], [request, request !== 100]);
    fixed = poll.next;
  }
  const cooler = {...sample, duty: 70, fault: "check"};
  assert.equal(simulate(curve, cooler, true).next, 70);
  assert.equal(simulate(curve, cooler, true).active, true, "No second check unless an increase is proposed");
});

test("Preview survives fan-only faults. Lost probes remove it and trigger full case demand", () => {
  const fitted = caseCurve(curve);
  for (const override of [
    {pid: "AXi"}, {pid: "1C09"}, {manual: false}, {rpm: 0}, {rpm: 10001}, {rpm: NaN},
    {duty: 0}, {duty: 29}, {duty: 30.5}, {duty: 100}, {duty: NaN}, {recheck: {vrm: 40, air: 126}},
    ...["identity", "changed", "rpm", "short", "gap", "check"].map(fault => ({fault}))
  ]) {
    for (const active of [true, false]) {
      const poll = simulate(curve, {...sample, ...override}, active);
      assert.equal(poll.ready || poll.active, false);
      assert.equal(poll.target, 60);
      assert.equal(airflow(fitted, poll.hot, false), 60);
    }
  }
  for (const fault of ["vrm", "case", "lost"]) {
    const poll = simulate(curve, {...sample, fault}, true);
    assert.deepEqual([poll.hot, poll.target, poll.active, airflow(fitted, poll.hot, false)], [null, null, false, 100]);
  }
  const failed = simulate(curve, {...sample, fault: "readback"}, true);
  assert.equal(failed.next, null);
  assert.equal(failed.active, false);
  assert.equal(airflow(fitted, 40, true), 100);
  assert.equal(simulate(curve, {...sample, duty: 30, rpm: 10000}).ready, true);
  assert.equal(simulate(curve, {...sample, duty: 99, rpm: 1}).ready, true);
  assert.equal(simulate([], sample, true).active, false);
});

test("Imported options cannot contain permissions. Fan Control profiles preserve their other settings", () => {
  const profile = structuredClone(fan.defaults);
  assert.deepEqual({...fanDefaults, psu: profile.psu}, profile);
  profile.holdSeconds = 28;
  profile.fanFloor = 52;
  profile.coolant[0].percent = 45;
  const opened = openProfile(JSON.stringify(profile, null, 2));
  assert.deepEqual(opened.profile, profile);
  assert.deepEqual(parseCurve(opened.text), profile.psu);
  assert.deepEqual(caseCurve(profile.psu), profile.psu);
  const broken = [
    null, {"psu.fanCurve": {choice: 3}}, {...setting(example), "psu.fanAction": {choice: "keep"}},
    {"psu.fanCurve": {choice: example, number: 5}}, {...profile, extra: true}, {...profile, version: 2},
    {...profile, holdSeconds: 0}, {...profile, fanFloor: 101}, {...profile, psu: curve},
    {...profile, coolant: [...profile.coolant.slice(0, 3), {c: 46, percent: 100}]},
    {...profile, psu: [...profile.psu.slice(0, 3), {c: 71, percent: 100}]}
  ];
  for (const value of broken) assert.throws(() => openProfile(JSON.stringify(value)));
  assert.throws(() => openProfile(JSON.stringify(profile).replace('"version":1', '"version":1,"version":1')));
  assert.throws(() => openProfile('{"psu.fanCurve":{"choice":"","choice":"1:40,50:100"}}'));
});

test("Four-point case profiles pass the real Fan Control parser and never undercut the source curve", () => {
  const cases = [curve, fan.defaults.psu, ...[
    "1:30,2:100", "1:30,125:100", "124:30,125:100", "1:100,125:100",
    "1:30,2:40,3:50,4:60,5:70,6:80,7:90,8:100", "5:30,20:30,38:80,42:80,68:95,125:100"
  ].map(parseCurve)];
  // Exercise all supported sizes with deterministic, uneven spacing.
  for (let i = 0; i < 140; i++) {
    const n = 2 + i % 7;
    const points = Array.from({length: n}, (_, j) => ({
      c: 1 + Math.floor((j + ((i * 11 + j * 3) % 13) / 13) * 125 / n),
      percent: j === n - 1 ? 100 : 30 + Math.floor(70 * (j + ((i + j) % 7) / 7) / n)
    }));
    cases.push(parseCurve(curveText(points)));
  }
  for (const points of cases) {
    const fitted = caseCurve(points);
    const file = JSON.stringify({...fanDefaults, psu: fitted}, null, 2);
    assert.ok(Buffer.byteLength(file) <= 4096);
    const parsed = fan.parse(file);
    for (let temp = 1; temp <= 150; temp += 0.25) {
      const value = airflow(fitted, temp, false);
      assert.ok(value >= duty(points, temp));
      assert.equal(value, fan.preview(parsed, 38, temp, 72, false).psu);
    }
  }
});
