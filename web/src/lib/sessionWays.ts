// WAYS-SEEN - the words for sessions that belong together: another way of a conversation, a step back, a handover.
//
// Every place that shows a link between two sessions takes its words here, so that no two of them say different
// things. Pure. What is not known is said to be so, never guessed: a point without a number is `point not known`,
// a session kb has not saved is `not saved yet` while a terminal runs it, and gone when none does.
//
// SURFACED, NEVER SCORED (#11): a link moves no row and changes no order.

import type { SessionWay } from "../api/generated/SessionWay";
import type { SharedAnswers } from "../api/generated/SharedAnswers";
import type { WayPoint } from "../api/generated/WayPoint";
import { launchHarnessLabel } from "./termLaunch";
import { dayBucket, formatHistoryTime } from "./time";

export const NOT_SAVED = "not saved yet";
export const NO_POINT = "point not known";
export const GONE = "The other way is no longer saved";

/** The most sessions the block of a session names before `and N more`. */
export const WAYS_SHOWN = 5;

/** `saved`: it has a page. `waiting`: only its terminal is there so far. `gone`: nothing to open. */
export type WayEnd = "saved" | "waiting" | "gone";

export const wayEnd = (w: SessionWay): WayEnd => (w.captured ? "saved" : w.term === undefined ? "gone" : "waiting");

const plural = (n: number, one: string): string => `${n} ${n === 1 ? one : `${one}s`}`;

/** The name of the other session, quoted. Null when it has none yet. */
export function wayName(w: SessionWay): string | null {
  const title = w.title?.trim() ?? "";
  return title === "" ? null : `"${title}"`;
}

/** Said after the point: nothing, that it is unknown, and what became of the other side. */
function withRest(words: string, w: SessionWay, pointless: boolean): string {
  const said = [words];
  if (pointless) said.push(NO_POINT);
  if (wayEnd(w) === "waiting") said.push(NOT_SAVED);
  const line = said.join(", ");
  return wayEnd(w) === "gone" ? `${line}. ${GONE}` : line;
}

/** What a session says of the one it came from. The one line under its row, and the first of its page's block. */
export function originWords(w: SessionWay): string {
  const n = w.left_at.n;
  const name = wayName(w);
  const of = name === null ? "" : ` of ${name}`;
  const from = name === null ? "" : ` from ${name}`;
  switch (w.kind) {
    case "way":
      return n === undefined ? withRest(`Another way${of}`, w, true) : withRest(`Another way, from message ${n}${of}`, w, false);
    case "back":
      return n === undefined ? withRest("Went back", w, true) : withRest(`Went back to before message ${n}`, w, false);
    case "continued":
      return withRest(`Goes on${from || " from another session"}`, w, false);
    case "handover":
      return withRest(`Handed over from ${launchHarnessLabel(w.harness)}`, w, false);
    case "part":
      return withRest(`Next part${of}`, w, false);
    case "started":
      return withRest(`Started${from || " from another session"}`, w, false);
    case "question":
      return withRest(`Side question${of}`, w, false);
    case "same":
      return withRest(`Same beginning${name === null ? " as another session" : ` as ${name}`}`, w, false);
  }
}

/** What stands beside the name of a session that came from this one. */
export function wayWords(w: SessionWay): string {
  const n = w.left_at.n;
  const words = (): [string, boolean] => {
    switch (w.kind) {
      case "way":
        return n === undefined ? ["another way", true] : [`another way, from message ${n}`, false];
      case "back":
        return n === undefined ? ["went back", true] : [`went back to before message ${n}`, false];
      case "continued":
        return ["goes on from this one", false];
      case "handover":
        return [`handed over to ${launchHarnessLabel(w.harness)}`, false];
      case "part":
        return ["next part", false];
      case "started":
        return ["started from this one", false];
      case "question":
        return ["side question", false];
      case "same":
        return ["same beginning", false];
    }
  };
  const [said, pointless] = words();
  return withRest(said, w, pointless);
}

/** What the row of a session says of its conversation, under the row of its family or alone. */
export const wayFact = (row: { origin?: SessionWay; way_count?: number }, inFamily: boolean): string | null =>
  !inFamily ? aloneWords(row) : row.origin === undefined ? null : partsWords(row.origin);

/** Where the two part, in the few words of a row that is already under their common name. */
export function partsWords(w: SessionWay): string | null {
  if (w.kind !== "way" && w.kind !== "back") return null;
  return w.left_at.n === undefined ? NO_POINT : `parts at message ${w.left_at.n}`;
}

/** The line in a conversation where another session stands. */
export function dividerWords(p: WayPoint): string {
  const w = p.way;
  const name = wayName(w);
  // WAYS-BUTTON: kb took the terminal back, so this is the conversation the person goes on in there.
  if (p.origin && w.kind === "back" && w.by === "you") {
    const said = `This terminal went back to ${w.left_at.n === undefined ? "an earlier message" : `before message ${w.left_at.n}`}`;
    return wayEnd(w) === "saved" ? `${said}.` : withRest(said, w, false);
  }
  if (p.origin) return withRest(`Up to here it is the same as ${name ?? "another session"}`, w, false);
  // With a turn the earlier one went on itself, so the other is a way like any.
  if (w.kind === "back" && p.turn_id === undefined) {
    const n = w.left_at.n;
    const said = `The terminal went on from ${n === undefined ? "an earlier message" : `before message ${n}`}`;
    return wayEnd(w) === "saved" ? `${said}.` : withRest(said, w, false);
  }
  if (w.kind === "continued") return withRest(name === null ? "It goes on in another session" : `It goes on in ${name}`, w, false);
  return withRest(name === null ? "Another way starts here" : `Another way starts here: ${name}`, w, false);
}

export const otherWaysWords = (n: number): string => `${n} other ways start here`;

/** "2 ways"; null for a conversation with one. */
export const waysCount = (n: number | undefined): string | null => (n === undefined || n < 2 ? null : `${n} ways`);

/** Said of a found session that came from none of the others. */
export const FIRST_WAY = "The first way";

/** The words beside another session of a conversation that was found. */
export const foundWords = (s: { origin?: SessionWay }): string => (s.origin === undefined ? FIRST_WAY : originWords(s.origin));

/** What a row that stands alone says of its conversation; null where it is the only session. */
export const aloneWords = (row: { origin?: SessionWay; way_count?: number }): string | null =>
  row.origin === undefined ? rowCount(row) : originWords(row.origin);

/**
 * How many ways a row says its conversation has: on the first way alone. A row that came from another one has its
 * second line for that.
 */
export const rowCount = (row: { origin?: SessionWay; way_count?: number }): string | null =>
  row.origin === undefined ? waysCount(row.way_count) : null;

/** Who made the link. Kb only found what a tool did, so that is never told as the reader's own act. */
export function madeBy(w: SessionWay, harness: string, nowMs: number): string | null {
  const at = w.at_unix === undefined ? null : when(w.at_unix, nowMs);
  switch (w.by) {
    case "you":
      return `Made by you${at === null ? "" : `, ${at}`}.`;
    case "agent":
      return `Made by an agent${at === null ? "" : `, ${at}`}.`;
    case "tool":
      return `Made by ${launchHarnessLabel(harness)}'s own command.`;
    case "unknown":
      return null;
  }
}

function when(unix: number, nowMs: number): string {
  const clock = formatHistoryTime(unix, "hhmm-only");
  if (dayBucket(unix) === dayBucket(Math.floor(nowMs / 1000))) return `today ${clock}`;
  return `${new Date(unix * 1000).toLocaleDateString("en-US", { month: "short", day: "numeric" })} ${clock}`;
}

/** "Includes 87 answers shared with "Reader fonts"." */
export function sharedWords(s: SharedAnswers): string {
  const title = s.title?.trim() ?? "";
  return `Includes ${plural(s.answers, "answer")} shared with ${title === "" ? "another session" : `"${title}"`}.`;
}

export const bothWords = (files: number): string => `${plural(files, "file")} changed in both ways`;
export const BOTH_NOTE = "Changes made by commands are not counted.";

/** The words of the quiet line in a terminal whose tool went to another way by its own command. */
export function switchedWords(w: SessionWay): string {
  if (w.kind === "continued") return "This goes on under a new name. The first one is here.";
  if (w.kind === "back") return "This went back. The earlier way is here.";
  // Which of the two was first is not known.
  if (w.kind === "same") return "This is now another way. The other one is here.";
  return "This is now another way. The first one is here.";
}

// ---------------------------------------------------------------------------
// The lines of a conversation
// ---------------------------------------------------------------------------

/** One line between two turns: one other session, or several that part at the same place. */
export interface WayLine {
  key: string;
  points: readonly WayPoint[];
}

export interface WayLines {
  /** The line that stands before a turn. */
  before: ReadonlyMap<string, WayLine>;
  /** The lines after the last one. */
  end: readonly WayLine[];
}

/**
 * The lines of a conversation. `turns`: those that are loaded, in order; `shown`: those of them that are drawn. A
 * line stands right after the turn it is about, or after the folded ones that follow it. A point in a turn that is
 * not loaded has no line until it is. Of several steps back only the newest is where the terminal went on.
 */
export function wayLines(points: readonly WayPoint[], turns: readonly string[], shown: ReadonlySet<string>): WayLines | null {
  if (points.length === 0) return null;
  const at = new Map<string | null, WayPoint[]>();
  let last: WayPoint | null = null;
  const place = new Map(turns.map((id, i) => [id, i]));
  for (const p of points) {
    if (p.turn_id === undefined) {
      if (last === null || (p.way.at_unix ?? 0) >= (last.way.at_unix ?? 0)) last = p;
      continue;
    }
    const i = place.get(p.turn_id);
    if (i === undefined) continue;
    const next = turns.slice(i + 1).find((id) => shown.has(id)) ?? null;
    const here = at.get(next);
    if (here) here.push(p);
    else at.set(next, [p]);
  }
  const before = new Map<string, WayLine>();
  const end: WayLine[] = [];
  for (const [next, here] of at) {
    // Named by the turn it is about: the turns that come after it later do not rename the line.
    const line = { key: `ways:${here[0].turn_id ?? ""}`, points: here };
    if (next === null) end.push(line);
    else before.set(next, line);
  }
  if (last !== null) end.push({ key: "ways:end", points: [last] });
  return before.size === 0 && end.length === 0 ? null : { before, end };
}

/** Whether the two draw the same, so that the older one can stay. */
export const sameWayLines = (a: WayLines | null, b: WayLines | null): boolean => a === b || JSON.stringify(plain(a)) === JSON.stringify(plain(b));

const plain = (l: WayLines | null): unknown => (l === null ? null : [[...l.before].map(([id, w]) => [id, w.points]), l.end]);

// ---------------------------------------------------------------------------
// One row for a family
// ---------------------------------------------------------------------------

export interface FamilyRow<T> {
  /** The most recent one of those listed. */
  head: T;
  /** Every one that is listed, the head first; one alone when there is no family. */
  all: readonly T[];
}

/** `rows` with the sessions of one conversation together, at the place of the first of them. */
export function foldFamilies<T extends { family?: string }>(rows: readonly T[]): FamilyRow<T>[] {
  const out: { head: T; all: T[] }[] = [];
  const places = new Map<string, number>();
  for (const row of rows) {
    const at = row.family === undefined ? undefined : places.get(row.family);
    if (at !== undefined) {
      out[at].all.push(row);
      continue;
    }
    if (row.family !== undefined) places.set(row.family, out.length);
    out.push({ head: row, all: [row] });
  }
  return out;
}

/** "2 ways", or "2 sessions" where the family has only one way but several sessions, or fewer are listed. */
export function familyCount(row: FamilyRow<{ way_count?: number }>): string {
  const ways = waysCount(Math.max(0, ...row.all.map((r) => r.way_count ?? 0)));
  return ways ?? plural(row.all.length, "session");
}
