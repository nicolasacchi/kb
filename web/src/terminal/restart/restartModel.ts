// After a restart of the machine: the words of the box and of its rows, their counts, which button a row has, what
// the button for all covers, and an order that does not move. Pure: no React, no DOM; the clock is a parameter.

import type { TermRestartRound } from "../../api/generated/TermRestartRound";
import type { TermRestartRow } from "../../api/generated/TermRestartRow";
import type { TermRestartWas } from "../../api/generated/TermRestartWas";
import type { TermRestartWhy } from "../../api/generated/TermRestartWhy";
import { byGroupName } from "../groups/groupPlace";
import type { HubRow } from "../hub/termHub";
import { byOwnOrder, sinceOf } from "../order/ownOrder";
import { formatBytes, formatClock, formatWhen } from "../pause/pauseCopy";

export interface BoxRow {
  row: HubRow;
  at: TermRestartRow;
}

export interface BoxGroup {
  key: string;
  named: boolean;
  name: string;
  rows: BoxRow[];
}

/** "today, 08:10", else "Dec 30, 18:42". */
export function dayClock(unix: number, nowMs: number): string {
  const isToday = new Date(unix * 1000).toDateString() === new Date(nowMs).toDateString();
  return isToday ? `today, ${formatClock(unix)}` : formatWhen(unix, nowMs);
}

const count = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

// ------------------------------------------------------------------ one row

export const WAS_WORDS: Readonly<Record<TermRestartWas, string>> = {
  asked: "Was asking you",
  working: "Was at work",
  command: "Had a command running",
  finished: "Had finished",
};

const WHY_WORDS: Readonly<Record<TermRestartWhy, string>> = {
  folder: "The folder is gone",
  session: "Its session is not known",
  program: "Its program did not start",
  elsewhere: "It runs in another terminal",
  ended: "It ended again",
  other: "It could not be reopened",
};

export type Tone = "ok" | "warn" | "bad" | "quiet" | "plain";

export interface Stand {
  word: string;
  /** Since when, or what it was before; a phone leaves it out. */
  more: string;
  tone: Tone;
}

/** Whether it is told to go on at this moment. */
export const isBeingTold = (at: TermRestartRow): boolean => at.told === "queued" || at.told === "sending";

/** How a row stands: the first of these that is true. */
export function standOf(at: TermRestartRow, nowMs: number): Stand {
  if (at.step === "failed") return { word: WHY_WORDS[at.why ?? "other"], more: "", tone: "bad" };
  if (at.step === "open") {
    if (at.told === "unsure") return { word: "Not sent: look here", more: "", tone: "warn" };
    if (at.told === "sent" || at.went_on) return { word: "Went on", more: "", tone: "ok" };
    if (at.was === "asked") return { word: "Open, waits for you", more: "", tone: "warn" };
    return { word: "Open again", more: at.was === undefined ? "" : WAS_WORDS[at.was].toLowerCase(), tone: "plain" };
  }
  if (at.was === undefined) return { word: "", more: "", tone: "quiet" };
  const since = at.since_unix === undefined ? "" : formatWhen(at.since_unix, nowMs);
  return {
    word: WAS_WORDS[at.was],
    more: since === "" ? "" : at.was === "finished" ? since : `since ${since}`,
    tone: at.was === "asked" ? "warn" : at.was === "working" ? "ok" : at.was === "finished" ? "quiet" : "plain",
  };
}

/** The one thing a closed row says after how it stood. */
export function lineText(at: TermRestartRow): string {
  const l = at.line;
  if (l === undefined) return "";
  return l.kind === "tool" ? [l.tool, l.text].filter((x) => x !== "").join(": ") : l.text;
}

export type ActKind = "reopen" | "wait" | "go-on" | "open" | "read";

export interface RowAct {
  kind: ActKind;
  label: string;
  disabled: boolean;
}

/** A second try can go another way than the first: one that runs elsewhere may be closed there by then. */
const canTryAgain = (at: TermRestartRow): boolean => at.step === "failed" && at.why !== "folder" && at.why !== "session";

/** The one button of a row. `sid`: its session, when kb knows it. */
export function actOf(at: TermRestartRow, sid: string | null): RowAct {
  const act = (kind: ActKind, label: string, disabled = false): RowAct => ({ kind, label, disabled });
  if (at.step === "closed" || canTryAgain(at)) return act("reopen", "Reopen");
  if (at.step === "queued") return act("wait", "In line", true);
  if (at.step === "opening") return act("wait", "Opening", true);
  if (at.step === "failed") return sid === null ? act("open", "Open") : act("read", "Read");
  if (isBeingTold(at)) return act("wait", "Go on", true);
  return at.go_on ? act("go-on", "Go on") : act("open", "Open");
}

// ------------------------------------------------------------------ filters

export type Chip = TermRestartWas | "all" | "unknown";

const CHIPS: readonly [Chip, string][] = [
  ["all", "All"],
  ["working", "Was at work"],
  ["asked", "Was asking you"],
  ["command", "Command running"],
  ["finished", "Had finished"],
  ["unknown", "Not known"],
];

export const inChip = (r: BoxRow, chip: Chip): boolean => chip === "all" || (r.at.was ?? "unknown") === chip;

/** The chips with something in them. */
export const chipsOf = (rows: readonly BoxRow[]): { id: Chip; label: string; n: number }[] =>
  CHIPS.map(([id, label]) => ({ id, label, n: rows.filter((r) => inChip(r, id)).length })).filter((c) => c.n > 0);

// ------------------------------------------------------------------ the button for all

export interface AllAct {
  kind: "reopen" | "go-on" | "done" | "wait" | "none";
  label: string;
  /** What it covers, in the order of the page. */
  ids: string[];
}

/**
 * What the button for all does now. `shown`: the rows he sees, in their order; `chosen`: only these of them, while he
 * chooses. So it never starts a row that he does not see.
 */
export function allAct(round: TermRestartRound, shown: readonly BoxRow[], filtered: boolean, chosen: ReadonlySet<string> | null): AllAct {
  const run = round.run;
  if (run !== undefined) return { kind: "wait", label: `Reopening ${run.n} of ${run.of}`, ids: [] };
  const of = chosen === null ? shown : shown.filter((r) => chosen.has(r.at.id));
  const ids = (is: (at: TermRestartRow) => boolean): string[] => of.filter((r) => is(r.at)).map((r) => r.at.id);
  if (chosen !== null && of.length === 0) return { kind: "none", label: "Reopen chosen (0)", ids: [] };
  const closed = ids((at) => at.step === "closed");
  const which = chosen !== null ? "chosen" : filtered ? "these" : "all";
  if (closed.length > 0) return { kind: "reopen", label: `Reopen ${which} (${closed.length})`, ids: closed };
  if (of.some((r) => r.at.step === "queued" || r.at.step === "opening")) return { kind: "wait", label: "Reopening", ids: [] };
  if (of.some((r) => isBeingTold(r.at))) return { kind: "wait", label: "Telling them to go on", ids: [] };
  const on = ids((at) => at.step === "open" && at.go_on);
  if (on.length > 0) return { kind: "go-on", label: `Go on (${on.length})`, ids: on };
  if (chosen !== null || filtered) return { kind: "none", label: "Nothing left here", ids: [] };
  return { kind: "done", label: "Done", ids: [] };
}

/** What is left to reopen, whatever is shown. */
export const leftOf = (rows: readonly BoxRow[]): number => rows.filter((r) => r.at.step === "closed").length;

// ------------------------------------------------------------------ the head

export interface Head {
  title: string;
  when: string;
  memory: string;
  /** Where things stand. */
  say: string;
}

export function headOf(round: TermRestartRound, rows: readonly BoxRow[], freeBytes: number | null, nowMs: number): Head {
  const n = rows.length;
  const of = (is: (at: TermRestartRow) => boolean): number => rows.filter((r) => is(r.at)).length;
  const open = of((at) => at.step === "open");
  const failed = of((at) => at.step === "failed");
  const back = open + failed > 0;
  const on = round.started_unix === undefined ? "" : ` ${round.logout ? "Logged in" : "On"} again ${dayClock(round.started_unix, nowMs)}.`;
  const off = round.logout
    ? `You logged out, about ${dayClock(round.stopped_unix ?? round.seen_unix, nowMs)}.`
    : round.stopped_unix === undefined
      ? round.seen_unix > 0
        ? `Stopped without warning, about ${dayClock(round.seen_unix, nowMs)}.`
        : ""
      : `Switched off ${dayClock(round.stopped_unix, nowMs)}, in order.`;
  const used = round.mem_bytes === undefined ? "" : ` ${n === 1 ? "This one" : `These ${n}`} used about ${formatBytes(round.mem_bytes)}.`;
  return {
    title: back ? `${open} of ${n} ${open === 1 ? "is" : "are"} open again` : count(n, "terminal was open", "terminals were open"),
    when: `${off}${on}`.trim(),
    memory: freeBytes === null ? "" : `Memory: ${formatBytes(freeBytes)} free.${used}`,
    say: sayOf(round, rows, back),
  };
}

function sayOf(round: TermRestartRound, rows: readonly BoxRow[], back: boolean): string {
  const of = (is: (at: TermRestartRow) => boolean): number => rows.filter((r) => is(r.at)).length;
  const closed = of((at) => at.step === "closed");
  const goOn = of((at) => at.go_on);
  if (round.run !== undefined) return "One at a time. You can use those that are open.";
  if (round.low) return `Stopped: memory is short. ${closed > 0 ? closed : goOn} left.`;
  if (!back) {
    if (round.hold === "unfinished") return "Reopening did not finish last time. Reopen them one at a time.";
    if (round.hold === "crashed") return "The machine stopped without warning last time. Nothing reopens by itself now.";
    return "The conversations are all there.";
  }
  const went = of((at) => at.step === "open" && (at.told === "sent" || at.went_on));
  const waits = of((at) => at.step === "open" && at.was === "asked" && !at.went_on);
  const unsure = of((at) => at.told === "unsure");
  const failed = of((at) => at.step === "failed" && at.why !== "ended");
  const ended = of((at) => at.why === "ended");
  const parts = [
    went > 0 ? `${went} went on.` : "",
    goOn > 0 ? `${goOn} can go on.` : "",
    waits > 0 ? `${count(waits, "waits", "wait")} for you.` : "",
    unsure > 0 ? `${count(unsure, "was", "were")} not told: look there.` : "",
    failed > 0 ? `${failed} did not reopen.` : "",
    ended > 0 ? `${ended} ended again.` : "",
  ];
  return parts.filter((x) => x !== "").join(" ") || "You can use those that are open.";
}

/** One piece of the bar. */
export type Cell = "closed" | "opening" | "back" | "waits" | "went" | "failed";

export function cellOf(at: TermRestartRow): Cell {
  if (at.step === "opening" || at.step === "failed") return at.step;
  if (at.step !== "open") return "closed";
  if (at.told === "sent" || at.went_on) return "went";
  return at.was === "asked" || at.told === "unsure" ? "waits" : "back";
}

/** "2 at work, 1 with a question" */
export function groupCounts(rows: readonly BoxRow[]): string {
  const words: [TermRestartWas, string][] = [
    ["working", "at work"],
    ["asked", "with a question"],
    ["command", "with a command"],
    ["finished", "finished"],
  ];
  return words
    .map(([was, word]) => [rows.filter((r) => r.at.was === was).length, word] as const)
    .filter(([n]) => n > 0)
    .map(([n, word]) => `${n} ${word}`)
    .join(", ");
}

// ------------------------------------------------------------------ the order

/** Where each heading and each row stood when it was first seen. */
export interface HeldPlaces {
  groups: readonly string[];
  rows: readonly string[];
}

export const NO_PLACES: HeldPlaces = { groups: [], rows: [] };

/**
 * The rows under their headings: named groups by their name, then projects, the newest first; the rows of each in his
 * own order. What was seen once stays where it is: a terminal that comes back moves nothing. `inside`: the rows of
 * this window's project or group stand before the rest.
 */
export function groupRows(rows: readonly BoxRow[], inside: ReadonlySet<string>, held: HeldPlaces): { groups: BoxGroup[]; held: HeldPlaces } {
  const by = new Map<string, BoxGroup>();
  for (const r of rows) {
    const id = r.row.placeId;
    const key = id === null ? `project:${r.row.project}` : `group:${id}`;
    let g = by.get(key);
    if (g === undefined) by.set(key, (g = { key, named: id !== null, name: (id === null ? null : r.row.placeName) ?? r.row.project, rows: [] }));
    g.rows.push(r);
  }
  const newest = (g: BoxGroup): number => Math.max(...g.rows.map((r) => sinceOf(r.row)));
  const isInside = (g: BoxGroup): boolean => g.rows.some((r) => inside.has(r.at.id));
  const groups = [...by.values()].sort((a, b) => {
    if (isInside(a) !== isInside(b)) return isInside(a) ? -1 : 1;
    if (a.named !== b.named) return a.named ? -1 : 1;
    if (a.named) return byGroupName({ id: a.key, name: a.name }, { id: b.key, name: b.name });
    return newest(b) - newest(a) || (a.name < b.name ? -1 : 1);
  });
  for (const g of groups) g.rows.sort((a, b) => byOwnOrder(a.row, b.row));
  const keep = (before: readonly string[], now: readonly string[]): string[] => [...before, ...now.filter((x) => !before.includes(x))];
  const next = { groups: keep(held.groups, groups.map((g) => g.key)), rows: keep(held.rows, groups.flatMap((g) => g.rows.map((r) => r.at.id))) };
  groups.sort((a, b) => next.groups.indexOf(a.key) - next.groups.indexOf(b.key));
  for (const g of groups) g.rows.sort((a, b) => next.rows.indexOf(a.at.id) - next.rows.indexOf(b.at.id));
  return { groups, held: next };
}
