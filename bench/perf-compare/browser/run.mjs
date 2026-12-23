#!/usr/bin/env node
// Compare two built SPA bundles against one mock daemon. See ../README.md.
//
//   node bench/perf-compare/browser/run.mjs --base <dist> --head <dist> --out <dir>
//        [--runs 5] [--only switch,stream,conversation,tail] [--device desktop,phone]
//        [--history small,large] [--rtt 0,40,150] [--tap current|older] [--phone-cpu 4]
//        [--timeout 60] [--base-label main] [--head-label my-branch]
//
// Exits 1 when any round failed, after writing everything that did not.
import { mkdirSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { cpus } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { render } from "./report.mjs";
import { GROUPS, HISTORY_LINES } from "./scenarios.mjs";
import { Session } from "./session.mjs";

// Playwright is a dependency of the end-to-end suite; this folder has none of its own.
const { chromium, devices } = createRequire(new URL("../../../tests/e2e/package.json", import.meta.url))("@playwright/test");

/** WebGL in software, as the end-to-end suite's picture projects run it: a runner has no GPU. */
const BROWSER_ARGS = ["--use-angle=swiftshader", "--use-gl=angle", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist", "--enable-webgl"];
/** A side that failed this often under one condition is not tried again there. */
const GIVE_UP_AFTER = 2;

function options() {
  const { values: o } = parseArgs({
    options: {
      base: { type: "string" },
      head: { type: "string" },
      out: { type: "string" },
      runs: { type: "string", default: "5" },
      only: { type: "string", default: Object.keys(GROUPS).join(",") },
      device: { type: "string", default: "desktop,phone" },
      history: { type: "string", default: "small,large" },
      rtt: { type: "string", default: "0,40,150" },
      tap: { type: "string", default: "current" },
      "phone-cpu": { type: "string", default: "4" },
      timeout: { type: "string", default: "60" },
      "base-label": { type: "string", default: "base" },
      "head-label": { type: "string", default: "head" },
    },
  });
  const usage = (why) => {
    console.error(`run.mjs: ${why}`);
    process.exit(2);
  };
  const number = (name, min, max) => {
    const n = Number(o[name]);
    return Number.isInteger(n) && n >= min && n <= max ? n : usage(`--${name} takes a whole number from ${min} to ${max}, not "${o[name]}"`);
  };
  const listed = (name, known) => {
    const picked = o[name].split(",").filter((x) => x !== "");
    const wrong = picked.find((x) => !known.includes(x));
    if (picked.length === 0 || wrong !== undefined) usage(`--${name} takes ${known.join(", ")}, not "${o[name]}"`);
    return picked;
  };
  for (const side of ["base", "head"]) {
    if (!o[side]) usage(`--${side} <directory of a built bundle> is needed`);
    if (!statSync(join(o[side], "index.html"), { throwIfNoEntry: false })?.isFile()) usage(`no index.html in ${o[side]}`);
  }
  if (!o.out) usage("--out <directory> is needed");
  const rtts = o.rtt.split(",").map(Number);
  if (rtts.some((n) => !Number.isInteger(n) || n < 0 || n > 2000)) usage(`--rtt takes milliseconds from 0 to 2000, not "${o.rtt}"`);
  return {
    dist: { base: resolve(o.base), head: resolve(o.head) },
    labels: { base: o["base-label"], head: o["head-label"] },
    out: resolve(o.out),
    runs: number("runs", 1, 50),
    only: listed("only", Object.keys(GROUPS)),
    device: listed("device", ["desktop", "phone"]),
    history: listed("history", Object.keys(HISTORY_LINES)),
    rtts,
    tap: listed("tap", ["current", "older"])[0],
    phoneCpu: number("phone-cpu", 1, 20),
    timeoutMs: number("timeout", 5, 600) * 1000,
  };
}

/** Every condition to run: the switch scenarios over the whole grid, the others on a desktop with a short history and no delay. */
function conditions(o) {
  const cells = [];
  for (const group of o.only) {
    if (GROUPS[group].conditions !== "all") {
      cells.push({ group, device: "desktop", history: "small", rtt: 0 });
      continue;
    }
    for (const device of o.device) for (const history of o.history) for (const rtt of o.rtts) cells.push({ group, device, history, rtt });
  }
  return cells;
}

const o = options();
mkdirSync(o.out, { recursive: true });
const raw = {
  schema: "kb-perf-compare/1",
  labels: o.labels,
  runs: o.runs,
  tap: o.tap,
  phoneCpu: o.phoneCpu,
  started: new Date().toISOString(),
  machine: { cpu: cpus()[0]?.model ?? "unknown", cores: cpus().length, node: process.version, browser: "" },
  results: [],
  failures: [],
  /** API paths the mock did not know, over all rounds. */
  unknown: { base: {}, head: {} },
};
const save = () => writeFileSync(join(o.out, "raw.json"), `${JSON.stringify(raw, null, 1)}\n`);

async function round(browser, cell, side, n) {
  const { group, device, history, rtt } = cell;
  const where = { group, device, history, rtt, side, round: n };
  const name = `${group} ${device} ${history} ${rtt}ms round ${n} ${side}`;
  const began = performance.now();
  let s = null;
  try {
    s = await Session.open(
      browser,
      { device, rtt, daemon: { dist: o.dist[side], lines: HISTORY_LINES[history], park: o.tap === "current", ...GROUPS[group].daemon() } },
      { devices, phoneCpu: o.phoneCpu, timeoutMs: o.timeoutMs },
    );
    // Round 0 warms up the machine and the file cache. It is kept in the raw data and in no table.
    for (const { scenario, values } of await GROUPS[group].run(s)) {
      raw.results.push({ scenario, ...where, warmup: n === 0, values, ...(s.errors.length > 0 ? { errors: s.errors } : {}) });
    }
    console.log(`${name}: ${Math.round((performance.now() - began) / 1000)} s`);
    return true;
  } catch (e) {
    const picture = `failed-${group}-${device}-${history}-${rtt}-${side}-${n}.png`;
    await s?.page?.screenshot({ path: join(o.out, picture) }).catch(() => {});
    raw.failures.push({ ...where, error: String(e?.message ?? e).slice(0, 2000), pageErrors: s?.errors ?? [] });
    console.error(`${name}: FAILED ${e?.stack ?? e}`);
    return false;
  } finally {
    for (const [path, count] of Object.entries(s?.daemon?.unknown ?? {})) raw.unknown[side][path] = (raw.unknown[side][path] ?? 0) + count;
    await s?.close();
    save();
  }
}

for (const cell of conditions(o)) {
  // A new browser per condition, so none inherits the memory of the ones before it.
  const browser = await chromium.launch({ args: BROWSER_ARGS });
  raw.machine.browser = browser.version();
  const failed = { base: 0, head: 0 };
  for (let n = 0; n <= o.runs; n += 1) {
    // Who goes first changes every round, so neither side always runs on the warmer machine.
    for (const side of n % 2 === 0 ? ["base", "head"] : ["head", "base"]) {
      if (failed[side] >= GIVE_UP_AFTER) continue;
      if (!(await round(browser, cell, side, n))) failed[side] += 1;
    }
  }
  await browser.close();
}

raw.finished = new Date().toISOString();
save();
const summary = render([raw]);
writeFileSync(join(o.out, "summary.md"), summary);
console.log(summary);
if (raw.failures.length > 0) {
  console.error(`${raw.failures.length} round(s) failed`);
  process.exit(1);
}
