// NOW2 — what the Now tab takes from the project's board, as pure functions of the board projection, the list of
// terminals and the live rows: which question waits and whose it is, who took what, and the notes for all agents.
// No React, no clock (the caller passes it), no fetching. Nothing is guessed: a session is matched by its full id, and
// one that is only presumed counts as none.

import type { SlateBoardCard, SlateBoardResponse } from "../../../api/slateTypes";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { TermRow } from "../../../api/terms";
import { agoText } from "../../../lib/guestBoard";
import { joinHub } from "../../hub/termHub";
import { isPausedRow } from "../../pause/pauseModel";

/** What the one-press answer says, word for word. */
export const YES_LINE = "Yes, go with what you suggest.";
/** What closes a question whose asker is gone. */
export const NOT_NEEDED_LINE = "Not needed any more";
/** The longest line a post may have. */
export const LINE_MAX = 200;
/** So many notes of the operator stand at a time. */
export const NOTES_MAX = 3;
const DAY = 86_400;
/** From here on a note asks whether it is still needed. */
const NOTE_OLD_SECS = 7 * DAY;

/** The form the agents are taught ("going with X — ok, or Y?"), and "default: X". Not "by default" in a sentence. */
const SUGGESTS = [/(?<!\bby )\bdefault:/i, /\bgoing with\b.+(?<!\bnot )\bok\b\s*(?:[,?]|or\b|$)/i];

/** Whether the question says itself what the agent would do. */
export function suggests(line: string): boolean {
  return SUGGESTS.some((re) => re.test(line));
}

/** One line as the board takes it. */
export const oneLine = (text: string): string => text.replace(/\s+/g, " ").trim();

// ---- questions ----

/** An older daemon does not say which question waits: there one that nobody answered does. */
export function isOpenAsk(c: SlateBoardCard): boolean {
  return (c.answers ?? 0) === 0;
}

/** The questions that wait for the operator, the one asked first in front. */
export function waitingAsks(board: SlateBoardResponse | undefined): SlateBoardCard[] {
  const asks = board?.sections.ask ?? [];
  const says = asks.some((c) => c.waits_for_you !== undefined);
  return asks
    .filter((c) => (says ? c.waits_for_you === true : c.to === "you" && isOpenAsk(c)))
    .sort((a, b) => b.age_secs - a.age_secs || a.seq - b.seq);
}

/** The number of the Now tab: a session that waits in its terminal AND asks on the board counts once. */
export function badgeCount(waits: readonly SlateBoardCard[], sid: string | undefined, terminalAsks: boolean): number {
  const own = sid === undefined ? 0 : waits.filter((c) => c.who.session_id === sid).length;
  return Math.max(own, terminalAsks ? 1 : 0) + waits.length - own;
}

/** Where a question stands: here, and what is said of who asked. */
export interface AskHere {
  card: SlateBoardCard;
  /** Null for this terminal's own session. */
  from: string | null;
  /** No terminal holds the session that asked, and nothing was heard of it for hours. */
  ended: boolean;
}

export interface AskInput {
  waits: readonly SlateBoardCard[];
  /** This terminal's verified session. */
  sid: string | undefined;
  /** The sessions that have a row in "Also on this project": their questions are answered in their own terminal. */
  elsewhere: ReadonlySet<string>;
  terms: readonly TermRow[];
  /** False when the list of terminals could not be read: then nothing is said to have ended. */
  termsOk: boolean;
  live: readonly LiveStatusRow[];
}

/** The verified session of a terminal, or the one a paused or ended terminal can bring back. */
const sessionOf = (t: TermRow): string | null => t.session_id ?? t.ended?.resume.resume_sid ?? null;

/** Everything about who asked that one question needs. */
export function describeAsker(card: SlateBoardCard, i: Omit<AskInput, "waits" | "elsewhere">): AskHere {
  const sid = card.who.session_id;
  const held = sid === undefined ? [] : i.terms.filter((t) => sessionOf(t) === sid);
  const there = held.some((t) => isPausedRow(t) || (!t.pane_dead && !t.stale && t.ended === undefined));
  const ended = card.author_ended === true && i.termsOk && !there;
  if (sid !== undefined && sid === i.sid) return { card, from: null, ended };
  const live = i.live.find((r) => r.session_id === sid);
  const row = held.length === 0 ? undefined : joinHub(held.slice(0, 1), i.live, { labels: {}, pins: new Set() })[0];
  const name = row !== undefined && row.titleSource !== "fallback" ? row.title : (live?.name ?? live?.title ?? "");
  return { card, from: oneLine(name) || "another agent", ended };
}

/** The questions that stand in this terminal's Now: its own first, then those whose session has no row beside it. */
export function asksHere(i: AskInput): AskHere[] {
  const own = i.waits.filter((c) => c.who.session_id !== undefined && c.who.session_id === i.sid);
  const rest = i.waits.filter((c) => !own.includes(c) && !i.elsewhere.has(c.who.session_id ?? ""));
  return [...own, ...rest].map((c) => describeAsker(c, i));
}

/** A question in the list, with what became of it while the tab is open. */
export interface AskRow {
  /** For the list only: it stays the same when an edit gives the question another number. */
  key: number;
  /** As he sees it. */
  card: SlateBoardCard;
  from: string | null;
  ended: boolean;
  /** Its text was replaced while he was writing, and he has not pressed since. */
  changed?: true;
  /** Closed, or answered by somebody else. */
  closed?: true;
  /** A post about it is on its way: nothing that comes meanwhile touches the row. */
  busy?: true;
  /** What he posted: `seq` is the post an Undo takes back. */
  sent?: { seq: number; line: string; kind: "answer" | "done" };
  /** He took his post back: what is said of it. */
  back?: string;
}

/** The newest version of the question `card` among those that wait. */
export function versionOf(card: SlateBoardCard, waits: readonly SlateBoardCard[]): SlateBoardCard | undefined {
  return waits.find((c) => c.seq === card.seq) ?? waits.find((c) => (c.was ?? c.supersedes) === card.seq);
}

/**
 * The rows after a new reading. A row stays in its place as long as the tab is open; what is new comes at the end,
 * and only while `place` says so. `drafted` tells whether an answer was begun for a question.
 */
export function nextRows(
  rows: readonly AskRow[],
  here: readonly AskHere[],
  waits: readonly SlateBoardCard[],
  describe: (card: SlateBoardCard) => AskHere,
  drafted: (seq: number) => boolean,
  place: boolean,
): AskRow[] {
  const kept = rows.map((r): AskRow => {
    if (r.busy || r.sent) return r;
    const now = versionOf(r.card, waits);
    if (now === undefined) return { ...r, closed: true };
    const { closed: _closed, ...open } = r;
    const same = now.seq === r.card.seq;
    return { ...open, ...describe(now), ...(!same && drafted(r.card.seq) ? { changed: true as const } : {}) };
  });
  if (!place) return kept;
  const seen = new Set(kept.map((r) => r.card.seq));
  return [...kept, ...here.filter((h) => !seen.has(h.card.seq)).map((h) => ({ key: h.card.seq, ...h }))];
}

// ---- what a session took ----

export interface TakeLine {
  text: string;
  /** The whole of it, for the tooltip. */
  tip: string;
  twice: boolean;
}

/** The page's clock ticks every 30 s and can stand before the reading: no post is younger than the board said. */
export const noEarlier = (readUnix: number, nowUnix: number): number => Math.max(readUnix, nowUnix);

/** The newest take of a session that is still held, by its full id. */
export function takeOf(takes: readonly SlateBoardCard[], sid: string | null | undefined): SlateBoardCard | undefined {
  if (!sid) return undefined;
  return takes.filter((c) => c.who.session_id === sid && c.liveness !== "expired").sort((a, b) => b.seq - a.seq)[0];
}

/** `readUnix` is when the board was read: the ages on it count back from there. */
export function takeLine(c: SlateBoardCard, readUnix: number, clock: number): TakeLine {
  const at = readUnix - c.age_secs;
  const nowUnix = noEarlier(readUnix, clock);
  const subject = c.subject?.trim() || c.line;
  const tip = subject === c.line ? c.line : `${subject}: ${c.line}`;
  if (c.contested) return { text: `Taken twice: ${subject}`, tip, twice: true };
  const over = nowUnix - at >= DAY ? ", may be done" : "";
  return { text: `Took ${agoText(at, nowUnix * 1000)}${over}: ${c.line}`, tip, twice: false };
}

// ---- notes for all agents ----

/** Written on this page: `origin: human` and no session. One with a session came out of a terminal. */
export const isHisNote = (c: SlateBoardCard): boolean => c.who.origin === "human" && c.who.session_id === undefined;

/** The open notes in his name, newest first, those written in a terminal last. */
export function notesOf(board: SlateBoardResponse | undefined): SlateBoardCard[] {
  const notes = (board?.sections.warn ?? []).filter((c) => c.who.origin === "human").sort((a, b) => b.seq - a.seq);
  return [...notes.filter(isHisNote), ...notes.filter((c) => !isHisNote(c))];
}

export interface NoteRow {
  key: number;
  card: SlateBoardCard;
  removed: boolean;
  busy?: true;
}

/** The notes after a new reading: one that is gone keeps its place, struck through, until the tab is left. */
export function nextNotes(rows: readonly NoteRow[], notes: readonly SlateBoardCard[]): NoteRow[] {
  const kept = rows.map((r): NoteRow => {
    if (r.busy) return r;
    const now = versionOf(r.card, notes);
    return now === undefined ? { ...r, removed: true } : { ...r, card: now, removed: false };
  });
  const seen = new Set(kept.map((r) => r.card.seq));
  const fresh = notes.filter((c) => !seen.has(c.seq)).map((card) => ({ key: card.seq, card, removed: false }));
  const his = fresh.filter((r) => isHisNote(r.card));
  return [...his, ...kept, ...fresh.filter((r) => !his.includes(r))];
}

/** "3 days ago", and whether it is time to ask if it is still needed. */
export function noteAge(c: SlateBoardCard, readUnix: number, clock: number): { text: string; old: boolean } {
  const at = readUnix - c.age_secs;
  const nowUnix = noEarlier(readUnix, clock);
  return { text: agoText(at, nowUnix * 1000), old: nowUnix - at >= NOTE_OLD_SECS };
}
