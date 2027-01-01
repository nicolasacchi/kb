// The words of "Before you switch off": how each running terminal stands, what switching off costs, the filters,
// and an order that does not move. Pure: no React, no DOM; the clock is a parameter.

import { clockText, unsavedNote } from "../../lib/unsaved";
import { askFacts, termAsks, termState, UNSURE_COPY } from "../asks";
import { isEndedRow } from "../hub/hubActions";
import type { HubGroup } from "../hub/hubGroups";
import type { HubRow } from "../hub/termHub";
import { requestLine } from "../needs/needsYou";
import { formatBytes } from "../pause/pauseCopy";

/** The first of these that is true; null when nobody can say. */
export type Stood = "asks" | "work" | "command" | "finished" | null;

const STOOD_WORDS: Readonly<Record<Exclude<Stood, null>, string>> = {
  asks: "Is asking you",
  work: "At work",
  command: "Has a command running",
  finished: "Has finished",
};

/** The words for a row. Helpers alone are not called a command. */
export function stoodWords(r: OffRow): string | null {
  if (r.stood === null) return null;
  const bg = r.row.live?.background;
  return r.stood === "command" && bg !== undefined && bg.shell === 0 && bg.agent > 0 ? "Has helpers at work" : STOOD_WORDS[r.stood];
}

/** The input box of the agent: it holds text, it is empty, kb cannot tell, or the answer is not there yet. */
export type Box = "typed" | "empty" | "unreadable" | "looking";

/** `panel`: words in the side panel's fields, and whether this browser stored them. `message`: words in kb's message field. */
export interface KbText {
  panel: boolean | null;
  message: boolean;
}

export interface OffRow {
  row: HubRow;
  stood: Stood;
  /** Commands or helpers run beside it. */
  beside: boolean;
  box: Box;
  /** Words typed in one of kb's own fields and not sent, and what becomes of them. */
  kb: KbText;
  /** Why its agent's save cannot be trusted, or null. */
  unsaved: string | null;
}

/** Its holder does not answer. The program may still run, so this terminal is not over. */
const isSilent = (row: HubRow): boolean => row.term.stale === true && !row.term.pane_dead && row.term.ended === undefined;

/** What switching off could stop: everything but the terminals that are over. */
export const mayRun = (row: HubRow): boolean => !isEndedRow(row) || isSilent(row);

export function stoodOf(row: HubRow): Stood {
  if (termAsks(row.term, row.live)) return "asks";
  const state = termState(row.term, row.live);
  if (state === "working" || state === "stalled") return "work";
  if (isSilent(row)) return null;
  if (state === "waiting" && row.activity.background > 0) return "command";
  return state === "waiting" || state === "cold" || state === "finished" ? "finished" : null;
}

export interface TypedRead {
  /** The read came back, whatever it said. */
  done: boolean;
  of: ReadonlyMap<string, boolean | null>;
}

export function offRow(row: HubRow, typed: TypedRead, kb: KbText, nowMs: number): OffRow {
  const said = typed.of.get(row.term.id);
  return {
    row,
    stood: stoodOf(row),
    beside: row.activity.background > 0,
    box: said === true ? "typed" : said === false ? "empty" : typed.done ? "unreadable" : "looking",
    kb,
    unsaved: unsavedNote(row.live?.status?.save, nowMs)?.text ?? null,
  };
}

export type Chip = "all" | "work" | "asks" | "command" | "typed" | "unreadable" | "quiet" | "unknown" | "unsaved";

const hasKbText = (r: OffRow): boolean => r.kb.panel !== null || r.kb.message;
const isTyped = (r: OffRow): boolean => r.box === "typed" || hasKbText(r);

const CHIPS: readonly [Chip, string, (r: OffRow) => boolean][] = [
  ["all", "All", () => true],
  ["work", "At work", (r) => r.stood === "work"],
  ["asks", "Asking you", (r) => r.stood === "asks"],
  ["command", "Command running", (r) => r.beside],
  ["typed", "Typed, not sent", isTyped],
  ["unreadable", "Cannot be read", (r) => r.box === "unreadable"],
  ["quiet", "Quiet", (r) => r.stood === "finished" && !r.beside && r.box !== "unreadable" && !isTyped(r)],
  ["unknown", "Not known", (r) => r.stood === null],
  ["unsaved", "Not saved", (r) => r.unsaved !== null],
];

export const matches = (r: OffRow, chip: Chip): boolean => CHIPS.find((c) => c[0] === chip)?.[2](r) ?? true;

/** The chips with something in them, and the chosen one even when it has just run empty. */
export function chipsOf(rows: readonly OffRow[], chosen: Chip): { id: Chip; label: string; n: number }[] {
  return CHIPS.map(([id, label, is]) => ({ id, label, n: rows.filter(is).length })).filter((c) => c.n > 0 || c.id === chosen);
}

export interface Cost {
  text: string;
  /** Nothing is lost here: the line stands back. */
  isNone: boolean;
}

export interface Head {
  /** First of all: may he. */
  first: string;
  count: string;
  /** Always the same number of lines, so nothing under them moves when a state changes. */
  costs: Cost[];
}

const n = (count: number, one: string, many: string): string => `${count} ${count === 1 ? one : many}`;

const cost = (parts: readonly (string | null)[], none: string): Cost => {
  const said = parts.filter((x) => x !== null).join(" ");
  return said === "" ? { text: none, isNone: true } : { text: said, isNone: false };
};

/** `isOld`: the last read of the terminals or of their agents failed, so these rows say how it was. */
export function headOf(rows: readonly OffRow[], isOld = false): Head {
  const total = rows.length;
  const of = (is: (r: OffRow) => boolean): number => rows.filter(is).length;
  const unsaved = of((r) => r.unsaved !== null);
  const first = isOld
    ? "kb cannot look now. What stands here may be old."
    : unsaved > 0
      ? `Wait: ${n(unsaved, "is", "are")} not saved.`
      : "You can switch off.";
  const count = total === 0 ? "No terminal is open." : n(total, "terminal is open.", "terminals are open.");
  if (total === 0) return { first, count, costs: [] };
  const work = of((r) => r.stood === "work");
  const unknown = of((r) => r.stood === null);
  const command = of((r) => r.beside);
  const asks = of((r) => r.stood === "asks");
  const typed = of((r) => r.box === "typed");
  const unreadable = of((r) => r.box === "unreadable");
  const inKb = of(hasKbText);
  return {
    first,
    count,
    costs: [
      cost(
        [
          work > 0 ? `${n(work, "stops", "stop")} in the middle. After the restart you can reopen and tell ${work === 1 ? "it" : "them"} to go on.` : null,
          unknown > 0 ? `${n(unknown, "is", "are")} not known to kb: look there before you switch off.` : null,
        ],
        "Nothing stops in the middle of a turn.",
      ),
      cost([command > 0 ? `${n(command, "has", "have")} a command or a helper running: it stops.` : null], "No command or helper is running."),
      cost([asks > 0 ? `${n(asks, "asks", "ask")} you something. The question stays in the conversation.` : null], "Nothing is asking you."),
      rows.some((r) => r.box === "looking")
        ? { text: "Looking for text that was not sent.", isNone: true }
        : cost(
            [
              typed > 0 ? `${n(typed, "has", "have")} text that was not sent: it is lost.` : null,
              unreadable > 0 ? `${unreadable} cannot be read: look there before you switch off.` : null,
              inKb > 0 ? `${n(inKb, "has", "have")} text typed in kb: open the row to see what becomes of it.` : null,
            ],
            "No text waits in an input box.",
          ),
    ],
  };
}

/** What runs beside it stops, by what the agent said it is. */
function besideStops(r: OffRow): string {
  const bg = r.row.live?.background;
  const isCommand = (bg?.shell ?? 0) > 0;
  const isHelper = (bg?.agent ?? 0) > 0;
  if (isCommand && isHelper) return "The command and the helpers stop.";
  if (isHelper) return "Its helpers stop.";
  return isCommand ? "The command stops." : "What runs beside it stops.";
}

/** The first lines of an opened row: what switching off means for this one. */
export function consequences(r: OffRow): string[] {
  const out: string[] = [];
  if (r.unsaved !== null) out.push(r.unsaved);
  if (r.stood === "work") out.push("It stops in the middle. Reopen brings it back; then tell it to go on.");
  if (r.stood === "asks") out.push("The question stays in the conversation.");
  if (r.beside) out.push(besideStops(r));
  if (r.box === "typed") out.push("The text in its input box is lost.");
  if (r.kb.panel !== null) {
    out.push(r.kb.panel ? "The text you typed in the side panel stays in this browser for 14 days." : "The text you typed in the side panel is lost: this browser does not store it.");
  }
  if (r.kb.message) out.push("The message you typed in kb stays in this browser for one day.");
  if (r.stood === null) out.push("kb cannot tell what it is doing.");
  if (r.box === "unreadable") out.push("kb cannot read its input box: look there for text you did not send.");
  if (r.box === "looking") out.push("Looking at its input box.");
  // Said only when everything was looked at.
  if (out.length === 0) out.push("Nothing is lost.");
  return out;
}

/** The first sentence of a text, on one line, cut at 140 characters. */
export function firstSentence(text: string | undefined): string | null {
  const one = (text ?? "").replace(/\s+/g, " ").trim();
  if (one === "") return null;
  const end = /[.!?](?= |$)/.exec(one);
  const s = end === null ? one : one.slice(0, end.index + 1);
  return s.length > 140 ? `${s.slice(0, 139)}\u2026` : s;
}

function besideText(r: OffRow): string | null {
  const bg = r.row.live?.background;
  if (bg === undefined) return null;
  return (
    [
      bg.shell > 0 ? n(bg.shell, "command", "commands") : null,
      bg.agent > 0 ? n(bg.agent, "helper", "helpers") : null,
      bg.other > 0 ? `${bg.other} other` : null,
    ]
      .filter((x) => x !== null)
      .join(", ") || null
  );
}

/** How a row stands, in front of its second line. A phone leaves out `more`. */
export interface Stand {
  word: string;
  more: string;
  tone: "ok" | "warn" | "plain" | "quiet";
}

export function standOf(r: OffRow, nowMs: number): Stand {
  const word = stoodWords(r);
  if (word === null) return { word: "", more: "", tone: "quiet" };
  const since = r.row.activity.since;
  const more = since === null ? "" : `since ${clockText(since, nowMs)}`;
  // It costs something although its turn is over: the row says so before it is opened.
  if (r.stood === "finished" && isTyped(r)) return { word: "Typed, not sent", more: "", tone: "warn" };
  return { word, more, tone: r.stood === "asks" ? "warn" : r.stood === "work" ? "ok" : r.stood === "finished" ? "quiet" : "plain" };
}

/** The one thing a closed row says after how it stands. */
export function lineOf(r: OffRow): string {
  if (r.unsaved !== null) return "Not saved: look here before you switch off";
  const { live, activity } = r.row;
  switch (r.stood) {
    case "asks":
      if (askFacts(live).unsure) return UNSURE_COPY;
      return requestLine(live?.request) ?? (live?.blocked_tool ? `Permission needed: ${live.blocked_tool}` : "");
    case "work":
      return activity.tool === null ? "" : `Last tool: ${activity.tool}`;
    case "command":
      return besideText(r) ?? "";
    case "finished":
      return firstSentence(live?.last_line) ?? "";
    case null:
      return activity.run === "starting" || activity.run === "ended" ? activity.headline : "kb cannot tell what it is doing";
  }
}

/** What a terminal holds in memory, or null when the runner did not say. */
export function memoryOf(row: HubRow): number | null {
  const m = row.term.memory;
  return m === undefined || m.anon_bytes === null ? null : m.anon_bytes + (m.swap_bytes ?? 0);
}

/** Free against used; the second sentence only when every row says what it holds. */
export function memoryLine(free: number | null, rows: readonly OffRow[]): string | null {
  if (free === null) return null;
  const used = rows.map((r) => memoryOf(r.row));
  const first = `Memory: ${formatBytes(free)} free.`;
  if (used.length === 0 || used.some((u) => u === null)) return first;
  const sum = used.reduce<number>((a, b) => a + (b ?? 0), 0);
  return `${first} ${used.length === 1 ? "This one uses" : `These ${used.length} use`} about ${formatBytes(sum)}.`;
}

/** Where each heading and each row stood when it was first seen. */
export interface HeldOrder {
  groups: readonly string[];
  rows: readonly string[];
}

export const NO_ORDER: HeldOrder = { groups: [], rows: [] };

/**
 * `groups` in the order first seen, new ones at the end: a change of state moves no row. A terminal that does not
 * answer, which the list of terminals files apart, stands in its place too.
 */
export function holdOrder(held: HeldOrder, groups: readonly HubGroup[]): { held: HeldOrder; groups: HubGroup[] } {
  const keys = [...held.groups];
  const ids = [...held.rows];
  for (const g of groups) {
    if (!keys.includes(g.key)) keys.push(g.key);
    for (const r of [...g.live, ...g.ended]) if (!ids.includes(r.term.id)) ids.push(r.term.id);
  }
  const sorted = [...groups]
    .sort((a, b) => keys.indexOf(a.key) - keys.indexOf(b.key))
    .map((g) => ({ ...g, live: [...g.live, ...g.ended].sort((a, b) => ids.indexOf(a.term.id) - ids.indexOf(b.term.id)), ended: [] }));
  return { held: { groups: keys, rows: ids }, groups: sorted };
}
