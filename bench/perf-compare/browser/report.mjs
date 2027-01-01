#!/usr/bin/env node
// Turns the raw results of one or more runs into Markdown: one table per scenario.
//
//   node bench/perf-compare/browser/report.mjs <raw.json or a directory of them>...
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

/** A metric: its column title, and whether less or more of it is better (null: neither, it is only told). */
const M = {
  paintMs: ["First drawing, ms", "less"],
  ownMs: ["A screen of it, ms", "less"],
  rightMs: ["Right screen, ms", "less"],
  worstMs: ["Slowest right screen, ms", "less"],
  settledMs: ["Settled, ms", "less"],
  scriptMs: ["Script, ms", "less"],
  layoutMs: ["Layout, ms", "less"],
  styleMs: ["Style, ms", "less"],
  taskMs: ["Main thread, ms", "less"],
  kib: ["Received, KiB", "less"],
  requests: ["Requests", "less"],
  chain: ["One after the other", "less"],
  sockets: ["Sockets opened", "less"],
  tickets: ["Tickets", "less"],
  openSockets: ["Sockets open after", null],
  unparks: ["Silent connections told to go on", null],
  unparksEarly: ["of them before the page changed", "more"],
  redraws: ["Components drawn again", "less"],
  mounts: ["Components new in the page", "less"],
  heapMib: ["Heap, MiB", "less"],
  buffersMib: ["Buffers, MiB", null],
  heapGrowthMib: ["Heap growth, MiB", "less"],
  echoMs: ["Key to letter, ms", "less"],
  worstEchoMs: ["Slowest letter, ms", "less"],
  lagMs: ["Last output shown after, ms", "less"],
  behindLines: ["Lines behind at the end", "less"],
  fps: ["Frames per second", "more"],
  over50: ["Frames over 50 ms", "less"],
  longestMs: ["Longest frame, ms", "less"],
  mounted: ["Turns in the page", "less"],
  topMs: ["To the first prompt, ms", "less"],
  readMs: ["Read to the end, ms", null],
  blank: ["Blank frames", "less"],
  tailKib: ["Tail received, KiB", "less"],
  kibPerPoll: ["Per poll, KiB", "less"],
};

const COST = ["scriptMs", "layoutMs", "styleMs"];
const DRAWN = ["redraws", "mounts"];
const TRAFFIC = ["kib", "requests", "tickets", "sockets"];
const LINK = ["paintMs", "rightMs", "settledMs", "requests", "chain", "kib", "tickets", "sockets"];
const SCENARIOS = {
  "link-terminal-empty": ["A terminal's address, nothing in the browser's cache", LINK],
  "link-terminal-filled": ["A terminal's address again, cache filled", LINK],
  "link-conversation-empty": ["The address of a terminal that opens as its conversation, nothing in the cache", LINK],
  "link-conversation-filled": ["The address of a terminal that opens as its conversation, cache filled", LINK],
  "first-open": ["First open of a terminal, from the hub", ["rightMs", "settledMs", ...COST, ...DRAWN, "kib", "sockets", "heapMib", "buffersMib"]],
  "switch-new": ["Switch to a terminal never opened", ["rightMs", "settledMs", ...COST, ...DRAWN, "kib", "sockets", "openSockets"]],
  "switch-back": ["Switch back to a terminal seen ten seconds ago", ["ownMs", "rightMs", "settledMs", ...COST, ...DRAWN, "kib", "sockets", "openSockets", "unparks", "unparksEarly"]],
  "ten-switches": [
    "Ten switches between three terminals (times, costs and components per switch, traffic for all ten)",
    ["ownMs", "rightMs", "worstMs", "settledMs", ...COST, ...DRAWN, ...TRAFFIC, "openSockets", "unparks", "unparksEarly", "heapMib", "buffersMib"],
  ],
  "switch-many": [
    "Nine of twenty terminals and back, sixteen switches (times and components per switch, traffic for all of them)",
    [...TRAFFIC, "openSockets", "unparks", "unparksEarly", "ownMs", "rightMs", "settledMs", ...COST, ...DRAWN, "heapMib", "buffersMib"],
  ],
  "key-echo": ["One key at a time, typed and shown (26 keys)", ["echoMs", "worstEchoMs", "scriptMs", "taskMs"]],
  stream: ["Ten seconds of output, conversation closed", ["lagMs", "behindLines", ...COST, "taskMs", "fps", "over50", "longestMs", "heapGrowthMib"]],
  "conversation-open": ["A conversation of 600 turns under one prompt: opened", ["rightMs", "settledMs", ...COST, "kib", "mounted"]],
  "conversation-top": ["The same conversation: scrolled up to the prompt", ["topMs", ...COST, "kib", "mounted"]],
  "conversation-read": ["The same conversation: read down to the end", ["readMs", ...COST, "over50", "longestMs", "blank", "heapMib"]],
  tail: ["The live tail for a minute, 200 turns ahead of the capture", ["tailKib", "kibPerPoll", ...COST, "taskMs", "heapGrowthMib"]],
};

const SIDES = ["base", "head"];

export function stat(values) {
  const v = values.filter((x) => typeof x === "number" && Number.isFinite(x)).sort((a, b) => a - b);
  if (v.length === 0) return null;
  const mid = v.length >> 1;
  return { median: v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2, min: v[0], max: v[v.length - 1], n: v.length };
}

const show = (x) => (Math.abs(x) < 10 && !Number.isInteger(x) ? x.toFixed(1) : String(Math.round(x)));
const cellOf = (s) => (s === null ? "-" : s.min === s.max ? show(s.median) : `${show(s.median)} (${show(s.min)} to ${show(s.max)})`);

/** Said only when every round of one side beats every round of the other, and there are three of each. */
export function verdict(base, head, better) {
  if (base === null || head === null || better === null || base.n < 3 || head.n < 3) return "";
  const less = head.max < base.min;
  const more = head.min > base.max;
  if (!less && !more) return "";
  return (better === "less") === less ? " **better**" : " **worse**";
}

/** Text for a table cell or a list: a label is somebody's branch name. */
const plain = (s) => String(s).replace(/[\r\n]+/g, " ").replace(/[|`<>]/g, " ");

function table(scenario, rows) {
  const [title, metrics] = SCENARIOS[scenario];
  const cells = new Map();
  for (const r of rows) {
    const key = [r.device, r.history, `${r.rtt} ms`].join(" | ");
    if (!cells.has(key)) cells.set(key, { base: [], head: [] });
    cells.get(key)[r.side].push(r.values);
  }
  const shown = metrics.filter((m) => rows.some((r) => typeof r.values[m] === "number"));
  const lines = [
    `### ${title}`,
    "",
    `| Device | History | Round trip | Side | ${shown.map((m) => M[m][0]).join(" | ")} |`,
    `|---|---|---|---|${shown.map(() => "---:|").join("")}`,
  ];
  for (const [key, by] of cells) {
    const stats = Object.fromEntries(SIDES.map((side) => [side, shown.map((m) => stat(by[side].map((v) => v[m])))]));
    lines.push(`| ${key} | base | ${stats.base.map(cellOf).join(" | ")} |`);
    lines.push(`| | | | head | ${stats.head.map((s, i) => cellOf(s) + verdict(stats.base[i], s, M[shown[i]][1])).join(" | ")} |`);
  }
  return lines.join("\n");
}

const HOW_TO_READ = [
  "Each cell is the median of the measured rounds, with the smallest and the largest in brackets. The first round of each",
  "side is not counted. **better** and **worse** stand only where every round of head lies outside the range of base;",
  "anything else is no measurable difference.",
].join("\n");

const DOUBTS = [
  "**What a shared runner makes unreliable**",
  "",
  "- Every time in milliseconds depends on the machine and its neighbours. Compare base with head in one row, never one",
  "  run with another, and look for the direction, not for the size.",
  "- The runner has no GPU. The terminal is drawn in software on the desktop, so script, frame and main-thread numbers of",
  "  the output scenario say more about the software renderer than about a real screen.",
  "- Differences under about one frame (17 ms) are below what the harness can see.",
  "- The round trips are simulated and exact. TLS and bandwidth are not simulated, so a real remote connection is slower.",
  "- **Reliable on any machine:** bytes received, requests, sockets opened, components, turns in the page. They count what the bundle does.",
  "- Heap is measured after a forced collection and moves by a few percent between rounds.",
].join("\n");

/** Markdown for the merged raw results of one comparison. */
export function render(raws) {
  const labels = raws[0]?.labels ?? { base: "base", head: "head" };
  const results = raws.flatMap((r) => r.results).filter((r) => !r.warmup);
  const failures = raws.flatMap((r) => r.failures);
  const out = [
    "## Browser",
    "",
    `base: ${plain(labels.base)}, head: ${plain(labels.head)}. ${raws[0]?.runs ?? 0} rounds per side.`,
    ...new Set(raws.map((r) => `Measured on ${r.machine.cores} cores of ${plain(r.machine.cpu)}, Chromium ${plain(r.machine.browser)}; phone rows run on a CPU slowed down ${r.phoneCpu} times.`)),
    "",
    HOW_TO_READ,
    "",
  ];
  if (failures.length > 0) {
    out.push(`**${failures.length} round(s) failed.** The rows below hold only the rounds that did not.`, "");
    for (const f of failures.slice(0, 20)) {
      out.push(`- ${f.group}, ${f.device}, ${f.history}, ${f.rtt} ms, ${f.side}, round ${f.round}: ${plain(f.error).slice(0, 300)}`);
    }
    if (failures.length > 20) out.push(`- and ${failures.length - 20} more in the raw results`);
    out.push("");
  }
  const erred = results.filter((r) => r.errors);
  if (erred.length > 0) out.push(`The page raised errors in ${erred.length} measured result(s); the raw results hold their text.`, "");
  for (const scenario of Object.keys(SCENARIOS)) {
    const rows = results.filter((r) => r.scenario === scenario);
    if (rows.length > 0) out.push(table(scenario, rows), "");
  }
  if (results.length === 0) out.push("No round was measured.", "");
  out.push(DOUBTS, "");
  return out.join("\n");
}

function collect(path) {
  if (!statSync(path).isDirectory()) return [path];
  return readdirSync(path, { recursive: true, withFileTypes: true })
    .filter((e) => e.isFile() && e.name === "raw.json")
    .map((e) => join(e.parentPath, e.name))
    .sort();
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const files = process.argv.slice(2).flatMap(collect);
  if (files.length === 0) {
    console.error("report.mjs: no raw.json found");
    process.exit(1);
  }
  process.stdout.write(render(files.map((f) => JSON.parse(readFileSync(f, "utf8")))));
}
