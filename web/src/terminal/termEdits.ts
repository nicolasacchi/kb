// TERMUI — what this tab knows about the terminals before the next list read
// says it: a label or pin being saved, a browser-local label or pin on its way
// to the runner, and a program title a panel has just seen. One store per
// query cache, shown on the cached `["terms"]` rows so every surface follows.
//
// WRITES. Saving is one `PATCH /api/terms/{id}` per act. The row changes at
// once. A list read that STARTED before the save was answered may carry an
// older value of this row, so what it says is taken only when it is neither
// the saved value nor one the row had before: then another device wrote it.
// Reads the terminal itself did not answer (a stale or held row) keep the saved
// value; the first read started after the answer is the truth. A failed save
// puts back what the server last said.
// The saves of one terminal go out one after another, so the last act is the
// value that stays.
//
// PLACES. Putting a terminal in a named group, or back under its project, is a
// save of the same kind (`POST /api/groups/place`): the row says it at once, a
// read begun before the answer cannot take it back, and a refusal puts back
// what the server last said.
//
// THE MOVE. A runner that keeps labels and pins makes the browser's own copy
// obsolete. When a row that answers carries the fields and this browser still
// holds a copy, a value the server lacks is sent, and any other copy is simply
// forgotten: the server's wins. The copy goes only when the server took it, and
// is shown until then (hub/termHub.ts). A move the daemon could not make (no
// answer, or a 5xx) goes out again with a list read, after a pause that doubles;
// one it refused waits for the next page load.
//
// TITLES. The program's title as tmux knows it, tidied, stamped with the
// session it belongs to. It names the terminal for that session only. When a
// read brings a new title AND a new session, nothing says which came first, and
// the title stays with the previous session: no name is better than the old
// task's. A title a panel reported is stamped with the session of the cached
// row, which can be one behind; the read that finds the new session corrects it.

import type { QueryClient } from "@tanstack/react-query";
import { TermsApiError, patchTerm, type TermPrefsPatch, type TermRow } from "../api/terms";
import { tidyTitle } from "./hub/autoName";
import { cwdProject } from "./hub/termHub";
import { forgetLocalCopy, loadLocalCopies, setLabel, togglePin } from "./hub/termPrefs";

export const TERMS_KEY = ["terms"] as const;

const FIELDS = ["label", "pinned"] as const;
type Value = string | boolean | null;
const UNSET = { label: null, pinned: false } as const;

interface Write {
  value: Value;
  /** What the server last said, put back when the save fails; undefined when it never said. */
  base: Value | undefined;
  /** What a read begun before the answer may still carry: the values the field had before this one. */
  old: (Value | undefined)[];
  /** The act that set `value`: an older act's answer never touches it. */
  act: number;
  /** How many list reads had started when the server took it; null while the save is under way. */
  done: number | null;
}

export interface TitleStamp {
  /** Tidied; null when the program set none, or one that says nothing. */
  title: string | null;
  /** The session the title belongs to; "" while none was known. */
  sid: string;
  /** Reads started before a panel reported the title may carry an older one: their number. 0 when a read brought it. */
  read: number;
  /** When a panel reported it (epoch ms), until a list read has settled its session; else 0. */
  noted: number;
  /** In this browser's storage already. */
  saved: boolean;
}

/**
 * What a row says of the named group it is in; none of it is set when it is under its project. `order_block` is the
 * place of the block it stands in, so it goes with the old one: the rows of the new one know theirs.
 */
export type PlaceFacts = Pick<
  TermRow,
  "group" | "group_name" | "group_by" | "group_harness" | "group_at_unix" | "group_alone" | "order_block"
>;

interface Place {
  to: PlaceFacts;
  /** As in `Write`: what the server last said, the act that set `to`, and the reads started when it was taken. */
  base: PlaceFacts;
  act: number;
  done: number | null;
}

export interface TermEdits {
  /** List reads started. */
  reads: number;
  acts: number;
  writes: Map<string, Writes>;
  places: Map<string, Place>;
  /** The last save of a terminal still under way. */
  tail: Map<string, Promise<unknown>>;
  /** Terminals whose local copy was sent in this page load: how often, and when it may go again (epoch ms). */
  moves: Map<string, { tries: number; next: number }>;
  titles: Map<string, TitleStamp>;
}

/** The pause before a failed move goes out again: this, doubled per failure up to the maximum. */
export const MOVE_RETRY_MS = 10_000;
const MOVE_RETRY_MAX_MS = 5 * 60_000;

/**
 * The daemon announces a newly bound session at once and the list is read then,
 * so only a title a panel reported this shortly before that read can be the new
 * session's own; an older one is the previous session's.
 */
export const REBIND_LAG_MS = 5_000;

const stores = new WeakMap<QueryClient, TermEdits>();

export function editsOf(client: QueryClient): TermEdits {
  let e = stores.get(client);
  if (e === undefined) {
    e = { reads: 0, acts: 0, writes: new Map(), places: new Map(), tail: new Map(), moves: new Map(), titles: new Map() };
    stores.set(client, e);
  }
  return e;
}

function cachedRow(client: QueryClient, id: string): TermRow | undefined {
  return client.getQueryData<TermRow[]>(TERMS_KEY)?.find((r) => r.id === id);
}

/** Change one cached row in place. The query keeps its status, its age and any pending refetch. */
function patchRow(client: QueryClient, id: string, change: (row: TermRow) => TermRow): void {
  const query = client.getQueryCache().find<TermRow[]>({ queryKey: TERMS_KEY });
  const rows = query?.state.data;
  if (query === undefined || rows === undefined) return;
  const next = rows.map((r) => (r.id === id ? change(r) : r));
  if (next.some((r, i) => r !== rows[i])) query.setState({ data: next });
}

function withField(row: TermRow, field: (typeof FIELDS)[number], value: Value | undefined): TermRow {
  return row[field] === value ? row : { ...row, [field]: value };
}

/**
 * The operator saves a label and/or a pin (see WRITES). Rejects when the server
 * did not take it; the row is back by then. A local copy that has not moved yet
 * steps aside for the act, and is back too when it fails. False: the label is
 * saved, and its session did not get the name that was to go with it.
 */
export async function writeTermPrefs(client: QueryClient, id: string, patch: TermPrefsPatch): Promise<boolean> {
  const copy = loadLocalCopies().get(id);
  forgetLocalCopy(id, { label: patch.label !== undefined, pinned: patch.pinned !== undefined });
  try {
    return await save(client, id, patch);
  } catch (err) {
    if (patch.label !== undefined && copy?.label !== undefined) setLabel(id, copy.label);
    if (patch.pinned !== undefined && copy?.pinned && !loadLocalCopies().get(id)?.pinned) togglePin(id);
    throw err;
  }
}

async function save(client: QueryClient, id: string, patch: TermPrefsPatch): Promise<boolean> {
  const e = editsOf(client);
  const act = ++e.acts;
  const row = cachedRow(client, id);
  const mine = e.writes.get(id) ?? {};
  e.writes.set(id, mine);
  for (const f of FIELDS) {
    const value = patch[f];
    if (value === undefined) continue;
    const prev = mine[f];
    const base = prev === undefined ? row?.[f] : prev.done === null ? prev.base : prev.value;
    // A row not listed yet (a new terminal, the first read) has them unset.
    const old = prev !== undefined ? [...prev.old, prev.value] : base === undefined ? [base, UNSET[f]] : [base];
    mine[f] = { value, base, old, act, done: null };
    patchRow(client, id, (r) => withField(r, f, value));
  }

  const before = e.tail.get(id) ?? Promise.resolve();
  const sent = before.then(() => patchTerm(id, patch));
  const settled = sent.catch(() => undefined);
  e.tail.set(id, settled);
  try {
    const answer = await sent;
    for (const f of FIELDS) {
      const w = mine[f];
      if (patch[f] === undefined || w === undefined) continue;
      if (w.act !== act) {
        w.base = answer[f];
        w.old.push(answer[f]);
        continue;
      }
      w.value = answer[f];
      w.done = e.reads;
      // A read that landed while the save was under way may have brought another device's value.
      if (writtenElsewhere(w, w.base)) delete mine[f];
      patchRow(client, id, (r) => withField(r, f, mine[f] === undefined ? w.base : w.value));
    }
    forgetLocalCopy(id, { label: patch.label !== undefined, pinned: patch.pinned !== undefined });
    dropIfEmpty(e, id, mine);
    return answer.session_named !== false;
  } catch (err) {
    for (const f of FIELDS) {
      const w = mine[f];
      if (w === undefined || w.act !== act) continue;
      delete mine[f];
      patchRow(client, id, (r) => withField(r, f, w.base));
    }
    dropIfEmpty(e, id, mine);
    throw err;
  } finally {
    if (e.tail.get(id) === settled) e.tail.delete(id);
  }
}

type Writes = Partial<Record<(typeof FIELDS)[number], Write>>;

function dropIfEmpty(e: TermEdits, id: string, mine: Writes): void {
  if (FIELDS.every((f) => mine[f] === undefined)) e.writes.delete(id);
}

/** The server said something that is neither this save nor what was there before it. */
function writtenElsewhere(w: Write, said: Value | undefined): boolean {
  return said !== w.value && !w.old.includes(said);
}

export function placeOf(row: TermRow): PlaceFacts {
  const { group, group_name, group_by, group_harness, group_at_unix, group_alone, order_block } = row;
  return { group, group_name, group_by, group_harness, group_at_unix, group_alone, order_block };
}

const PLACE_FIELDS = ["group", "group_name", "group_by", "group_harness", "group_at_unix", "group_alone", "order_block"] as const;

function withPlace(row: TermRow, to: PlaceFacts): TermRow {
  if (PLACE_FIELDS.every((f) => row[f] === to[f])) return row;
  const next: TermRow = { ...row };
  for (const f of PLACE_FIELDS) delete next[f];
  return Object.assign(next, Object.fromEntries(Object.entries(to).filter(([, v]) => v !== undefined)));
}

/** The operator puts one terminal somewhere else: `send` asks the daemon (see PLACES). Rejects as `send` does. */
export async function placeTermRow<T>(client: QueryClient, id: string, to: PlaceFacts, send: () => Promise<T>): Promise<T> {
  const e = editsOf(client);
  const act = ++e.acts;
  const prev = e.places.get(id);
  const row = cachedRow(client, id);
  const base = prev === undefined ? (row === undefined ? {} : placeOf(row)) : prev.done === null ? prev.base : prev.to;
  const mine: Place = { to, base, act, done: null };
  e.places.set(id, mine);
  patchRow(client, id, (r) => withPlace(r, to));

  const sent = (e.tail.get(id) ?? Promise.resolve()).then(send);
  const settled = sent.catch(() => undefined);
  e.tail.set(id, settled);
  try {
    const answer = await sent;
    const now = e.places.get(id);
    if (now === mine) mine.done = e.reads;
    // A later move is on its way: should it fail, this is where the terminal is.
    else if (now !== undefined && now.done === null) now.base = to;
    return answer;
  } catch (err) {
    if (e.places.get(id) === mine) {
      e.places.delete(id);
      patchRow(client, id, (r) => withPlace(r, mine.base));
    }
    throw err;
  } finally {
    if (e.tail.get(id) === settled) e.tail.delete(id);
  }
}

/** The row of list read number `read` where this tab has just put it. */
function overlayPlace(e: TermEdits, row: TermRow, held: ReadonlySet<string>, read: number): TermRow {
  const p = e.places.get(row.id);
  if (p === undefined) return row;
  // The daemon keeps the places itself, so it says them for a terminal that does not answer too. Not for a held
  // row, which is the one of the read before.
  if (!held.has(row.id)) {
    if (p.done !== null && read > p.done) {
      e.places.delete(row.id);
      return row;
    }
    if (p.done === null) p.base = placeOf(row);
  }
  return withPlace(row, p.to);
}

/** The rows of list read number `read` with this tab's own saves on them (see WRITES). */
export function overlayWrites(
  e: TermEdits,
  rows: readonly TermRow[],
  held: ReadonlySet<string>,
  read: number,
): TermRow[] {
  return rows.map((said) => {
    const given = overlayPlace(e, said, held, read);
    const mine = e.writes.get(given.id);
    if (mine === undefined) return given;
    const answered = !given.stale && !held.has(given.id);
    let row = given;
    for (const f of FIELDS) {
      const w = mine[f];
      if (w === undefined) continue;
      if (answered && w.done !== null && (read > w.done || writtenElsewhere(w, given[f]))) {
        delete mine[f];
        continue;
      }
      if (answered && w.done === null) w.base = given[f];
      row = withField(row, f, w.value);
    }
    dropIfEmpty(e, given.id, mine);
    return row;
  });
}

/** Hand this browser's own labels and pins to a runner that keeps them (see THE MOVE). */
export function moveLocalPrefs(
  client: QueryClient,
  rows: readonly TermRow[],
  held: ReadonlySet<string>,
): void {
  if (!rows.some((r) => r.label !== undefined || r.pinned !== undefined)) return;
  const copies = loadLocalCopies();
  if (copies.size === 0) return;
  const e = editsOf(client);
  for (const row of rows) {
    const copy = copies.get(row.id);
    // Only a terminal that answers says what the server has; the operator's own save under way comes first.
    if (copy === undefined || row.stale || held.has(row.id) || e.writes.has(row.id)) continue;
    const label = copy.label !== undefined && row.label !== undefined;
    const pinned = copy.pinned && row.pinned !== undefined;
    const patch: TermPrefsPatch = {};
    if (label && !row.label) patch.label = copy.label;
    if (pinned && row.pinned === false) patch.pinned = true;
    forgetLocalCopy(row.id, {
      label: label && patch.label === undefined,
      pinned: pinned && patch.pinned === undefined,
    });
    if (patch.label === undefined && patch.pinned === undefined) continue;
    const move = e.moves.get(row.id) ?? { tries: 0, next: 0 };
    if (Date.now() < move.next) continue;
    e.moves.set(row.id, move);
    move.tries += 1;
    move.next = Infinity;
    // Not an act of the operator, so a failure says nothing: the copy is still here, and shown.
    save(client, row.id, patch).catch((err: unknown) => {
      if (err instanceof TermsApiError && err.status < 500) return;
      move.next = Date.now() + Math.min(MOVE_RETRY_MS * 2 ** (move.tries - 1), MOVE_RETRY_MAX_MS);
    });
  }
}

/** The name a row's own program title yields, or null. */
function titleName(row: TermRow, title: string | null): string | null {
  return title === null
    ? null
    : // A fact the runner did not report (a stale row) matches no title.
      tidyTitle(title, { harness: row.harness ?? "", project: row.cwd === null ? "" : cwdProject(row.cwd), cwd: row.cwd ?? "" });
}

/**
 * Take a title seen under `sid`. A title that differs belongs to that session.
 * The same title only gains a session: after a re-bind the old one is still in
 * the terminal until the program sets the next.
 */
function stampTitle(
  titles: Map<string, TitleStamp>,
  id: string,
  seen: Pick<TitleStamp, "title" | "sid" | "read" | "noted">,
): void {
  const s = titles.get(id);
  if (s === undefined || s.title !== seen.title) titles.set(id, { ...seen, saved: false });
  else if (s.sid === "" && seen.sid !== "") {
    s.sid = seen.sid;
    s.saved = false;
  }
}

/**
 * Take the title a row that answers carries in list read number `read`.
 * `before` is the session bound at the previous read of this page load, "" when
 * there was none.
 */
export function learnTitle(titles: Map<string, TitleStamp>, row: TermRow, read: number, before: string): void {
  if (row.title === undefined) {
    titles.delete(row.id);
    return;
  }
  const sid = row.session_id ?? "";
  const s = titles.get(row.id);
  // This read began before a panel reported the title: its own title may be older, its session is not.
  const late = s !== undefined && read <= s.read;
  const title = late ? s.title : titleName(row, row.title);
  if (s !== undefined && s.noted !== 0 && s.title === title) {
    if (sid !== "" && s.sid !== "" && sid !== s.sid && (late || Date.now() - s.noted <= REBIND_LAG_MS)) {
      s.sid = sid;
      s.saved = false;
    }
    if (!late) s.noted = 0;
  }
  if (late) return;
  stampTitle(titles, row.id, { title, sid: before !== "" ? before : sid, read: 0, noted: 0 });
}

/** The row with the title that names it: tidied (so a spinner step changes nothing), null for another session's. */
export function withTitle(titles: ReadonlyMap<string, TitleStamp>, row: TermRow): TermRow {
  const s = titles.get(row.id);
  if (s === undefined) return row;
  const title = s.sid === "" || s.sid === row.session_id ? s.title : null;
  return row.title === title ? row : { ...row, title };
}

/**
 * A panel saw the program set its title: show it now, not at the next list
 * read. Only for a runner that reports titles. One that says nothing ends the
 * name the last one gave. A repeat (every spinner step) changes nothing.
 */
export function noteTermTitle(client: QueryClient, id: string, title: string, sid: string | null): void {
  const { titles, reads } = editsOf(client);
  const s = titles.get(id);
  if (s === undefined) return;
  const row = cachedRow(client, id);
  if (row === undefined) return;
  stampTitle(titles, id, { title: titleName(row, title), sid: sid ?? "", read: reads, noted: Date.now() });
  patchRow(client, id, (r) => withTitle(titles, r));
}
