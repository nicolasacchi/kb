// WAYS-LEFT - what the conversation left behind when it went back. Pure: turns in, runs out.
//
// Nothing is dropped from the view. Turns that were left and stand next to each other are one run, drawn as
// one line at their place; the line opens them there. Who was left is said by the capture and, for what is
// newer, by the live tail: both name turns, by one rule for both tools, and nothing is worked out here.

import type { TailResult } from "../../api/convTail";
import type { Turn } from "../../api/generated/Turn";
import { newestHeldId } from "./mergeTail";
import type { LeftBehind } from "./mergeTurns";

/** Messages next to each other that the conversation left behind. */
export interface LeftRun {
  ids: readonly string[];
  /** What the agent wrote about them, when it did. */
  note: string | null;
  /** The turn after them; null = none is loaded or written yet. */
  next: string | null;
  /** There may be more of them above what is loaded: the number is the least there are. */
  more: boolean;
}

/** One such run as the list draws it. */
export interface LeftLine {
  /** Names the line's button. */
  key: string;
  text: string;
  note: string | null;
  open: boolean;
}

/** What the list needs of them. Keeps its identity while it says the same. */
export interface ListLeft {
  /** The line that stands before a turn. */
  before: ReadonlyMap<string, LeftLine>;
  /** The line after the last turn. */
  end: LeftLine | null;
  /** The turns that were left, the ones in sight marked. */
  ids: ReadonlySet<string>;
}

const NONE: ReadonlySet<string> = new Set();

/**
 * The turns of `turns` that were left behind. `captured` are the ones a capture holds, with what it said
 * (`held`). The tail is newer: where it can tell, it decides, so a branch the person went back TO is part of the
 * conversation again at once. An answer that predates the held capture speaks for its own turns only.
 */
export function leftIds(
  turns: readonly Turn[],
  captured: readonly Turn[],
  held: LeftBehind | undefined,
  tail: TailResult | undefined,
  sid: string,
): ReadonlySet<string> {
  const said = tail?.available === true && (tail.sessionId === null || tail.sessionId === sid) ? tail : undefined;
  if (held === undefined && said?.left === undefined) return NONE;
  const byCapture = new Set(held?.ids);
  const byTail = new Set(said?.left);
  const inCapture = new Set(captured.map((t) => t.id));
  const current = said !== undefined && said.requestedAfter === newestHeldId(captured);
  // The daemon's window can begin before what is loaded here: every turn that is follows it then, but only
  // one that is found says so.
  const from = current && said.judgedFrom !== undefined ? turns.findIndex((t) => t.id === said.judgedFrom) : -1;
  const out = new Set<string>();
  turns.forEach((t, i) => {
    if (t.sidechain) return;
    const known = !inCapture.has(t.id) || (from >= 0 && i >= from);
    if (known ? byTail.has(t.id) : byCapture.has(t.id) || (current && byTail.has(t.id))) out.add(t.id);
  });
  return out.size === 0 ? NONE : out;
}

/** The runs of `left` in `turns`, oldest first. `older`: turns before the first one are not loaded. */
export function leftRuns(turns: readonly Turn[], left: ReadonlySet<string>, held: LeftBehind | undefined, older: boolean): LeftRun[] {
  if (left.size === 0) return [];
  const notes = new Map(held?.notes.map((n) => [n.turn_id, n.text]));
  const runs: LeftRun[] = [];
  let ids: string[] = [];
  let first = true;
  let atTop = false;
  const close = (next: string | null): void => {
    if (ids.length === 0) return;
    const said = ids.flatMap((id) => notes.get(id) ?? []);
    runs.push({ ids, next, note: said.length > 0 ? said.join("\n\n") : null, more: atTop && older });
    ids = [];
  };
  for (const t of turns) {
    // A subagent's turn is not a message of the conversation.
    if (t.sidechain) continue;
    if (left.has(t.id)) {
      if (ids.length === 0) atTop = first;
      ids.push(t.id);
    } else close(t.id);
    first = false;
  }
  close(null);
  return runs;
}

/** The one sentence of a run. */
export function leftText(run: LeftRun): string {
  const n = run.ids.length;
  const count = `${run.more ? "At least " : ""}${n} ${n === 1 ? "message was" : "messages were"} left behind.`;
  return `Here the conversation went back. ${count}`;
}

export const isRunOpen = (run: LeftRun, open: ReadonlySet<string>): boolean => run.ids.some((id) => open.has(id));

/** The runs as lines of the list. An opened run keeps its line, above its first turn. */
export function leftLines(runs: readonly LeftRun[], ids: ReadonlySet<string>, open: ReadonlySet<string>): ListLeft | null {
  if (runs.length === 0) return null;
  const before = new Map<string, LeftLine>();
  let end: LeftLine | null = null;
  for (const run of runs) {
    const isOpen = isRunOpen(run, open);
    // The last turn: older ones that load above do not rename the line.
    const line = { key: `left:${run.ids[run.ids.length - 1]}`, text: leftText(run), note: run.note, open: isOpen };
    const at = isOpen ? run.ids[0] : run.next;
    if (at === null) end = line;
    else before.set(at, line);
  }
  return { before, end, ids };
}

export const sameLeftLine = (a: LeftLine | null | undefined, b: LeftLine | null | undefined): boolean =>
  a === b || (!!a && !!b && a.key === b.key && a.text === b.text && a.note === b.note && a.open === b.open);

/** Whether the two draw the same, so that the older one can stay. */
export function sameLeft(a: ListLeft | null, b: ListLeft | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return (
    sameLeftLine(a.end, b.end) &&
    a.before.size === b.before.size &&
    [...a.before].every(([id, line]) => sameLeftLine(line, b.before.get(id))) &&
    a.ids.size === b.ids.size &&
    [...a.ids].every((id) => b.ids.has(id))
  );
}
