// T14 — the `["terms"]` query: one finite-staleTime read of the
// terminal list. Ledger entry in `web/src/api/queryClient.ts` (the
// next documented #23 exception: 15 s staleTime plus direct
// invalidation on `term.created|term.ended|term.state`, which fire
// only on a lifecycle/state CHANGE, plus one refetch when the tab becomes
// visible again and one debounced invalidation per grid-change frame the
// open panel sees). The query never polls.
//
// Every reader of the list goes through `termsQueryOptions`, so its `queryFn`
// is the one place a list read is made presentable (`presentTerms`):
//
// HELD READ. The runner calls a holder stale when it misses ONE 2 s probe, so
// `stale` can be a one-read blip. A terminal that answered in the previous
// read and is stale in this one is presented, for this read only, as its
// previous row; a second stale read in a row presents it stale. Because the
// query does not poll, a held read asks for exactly one more read
// (`STALE_CONFIRM_MS` later) to settle it. The settling read may itself hold a
// DIFFERENT terminal that misses its first probe just then (shown as ended on
// one read it could stay so for minutes, and it is alive), which asks for one
// more; a row held in the previous read is never held again. That is never a
// poll: at most `MAX_HELD_READS` reads in a row hold anything, and the read
// after the last of them holds nothing. A settling read that fails is tried
// once more after the same delay; if that fails too the held rows are
// presented stale and nothing further is scheduled.
//
// LABELS, PINS AND TITLES. A row's `title` is presented tidied and only while
// the session it was seen under is bound, and what this tab is saving is shown
// on the rows until a later read has it. A browser-local label or pin moves to
// the runner on the first read that can take it. All three: termEdits.ts.
//
// LAST-KNOWN FACTS. The daemon lists a stale terminal with every runner fact
// null. Nulls become ""/0, and while a row is stale the cwd, harness, start
// time, size, bound session, label, pin and program title it last reported are
// carried onto it, so it
// stays in its project, under its harness, in its place in the order, and
// still joined to its session's live row (one name on every surface). That
// memory is by terminal id, for the life of the query cache, and (all but the
// size) in this browser's storage so a reload still knows them.
import { queryOptions, useQuery, type QueryClient } from "@tanstack/react-query";
import { listTerms, type TermRow } from "../api/terms";
import type { RememberedFacts } from "./hub/autoName";
import { coerceTermFacts } from "./hub/termHub";
import { loadTermFacts, rememberFacts, type StorageLike } from "./hub/termPrefs";
import { holdOrder } from "./order/orderMoves";
import {
  TERMS_KEY,
  editsOf,
  learnTitle,
  moveLocalPrefs,
  overlayWrites,
  withTitle,
  type TitleStamp,
} from "./termEdits";

/** A list read as presented: the rows, and the ids shown as their previous row instead of stale. */
export interface TermsRead {
  rows: readonly TermRow[];
  held: ReadonlySet<string>;
  /** How many reads in a row, this one included, held something (0 when this one held nothing). */
  chain: number;
}

const NONE_HELD: ReadonlySet<string> = new Set();

/** The longest run of reads that may each hold something: the first held read and two settling reads after it. */
export const MAX_HELD_READS = 3;

/**
 * The one-read hold, as a pure function of the previous presented read and
 * this raw one. Held: a row that is stale now, whose pane is not dead, that
 * was presented alive last time and was not itself held then (a second stale
 * read in a row is the truth). Once `MAX_HELD_READS` reads in a row have held
 * something the next one holds nothing, so settling reads cannot follow each
 * other without end. A terminal stale in the first read ever, or new to the
 * list, has nothing to be held as; a dead pane is never held back.
 */
export function holdStale(prev: TermsRead | null, raw: readonly TermRow[]): TermsRead {
  if (prev === null || prev.chain >= MAX_HELD_READS || !raw.some((r) => r.stale && !r.pane_dead)) {
    return { rows: raw, held: NONE_HELD, chain: 0 };
  }
  const before = new Map<string, TermRow>();
  for (const p of prev.rows) before.set(p.id, p);
  const held = new Set<string>();
  const rows = raw.map((r) => {
    if (!r.stale || r.pane_dead || prev.held.has(r.id)) return r;
    const p = before.get(r.id);
    if (p === undefined || p.stale || p.pane_dead) return r;
    held.add(r.id);
    return p;
  });
  return held.size === 0 ? { rows: raw, held: NONE_HELD, chain: 0 } : { rows, held, chain: prev.chain + 1 };
}

interface KnownFacts {
  cwd: string;
  harness: string;
  started: number;
  cols: number;
  rows: number;
  /** The session bound when the terminal last answered ("" for none): exact, not "last non-empty". */
  sid: string;
  /** As last reported; absent while the runner never said. */
  label?: string | null;
  pinned?: boolean;
}

/** What one query cache remembers between list reads. */
export interface TermsMemory {
  last: TermsRead | null;
  known: Map<string, KnownFacts>;
  /** Stale ids whose stored facts were already asked for: storage is read once per such id, not once per read. */
  asked: Set<string>;
  /** The program title of each terminal and the session it belongs to. */
  titles: Map<string, TitleStamp>;
}

export function newTermsMemory(titles: Map<string, TitleStamp> = new Map()): TermsMemory {
  return { last: null, known: new Map(), asked: new Set(), titles };
}

/** A fact is missing when it is "" (strings) or 0 (numbers). */
function lacksFacts(f: Omit<KnownFacts, "sid" | "label" | "pinned">): boolean {
  return f.cwd === "" || f.harness === "" || f.started === 0 || f.cols === 0 || f.rows === 0;
}

/** A stale row that does not say its label or pin, with the last ones known. */
function withKnownPrefs(row: TermRow, k: KnownFacts | undefined): TermRow {
  const label = row.label === undefined ? k?.label : row.label;
  const pinned = row.pinned === undefined ? k?.pinned : row.pinned;
  return label === row.label && pinned === row.pinned ? row : { ...row, label, pinned };
}

/** Put a title's stored session back, so a title from before a reload is not taken for the bound session's own. */
function restoreTitle(titles: Map<string, TitleStamp>, id: string, s: RememberedFacts | undefined): void {
  if (s?.title !== undefined && !titles.has(id)) {
    titles.set(id, { title: s.title, sid: s.titleSid ?? "", read: 0, noted: 0, saved: true });
  }
}

/**
 * Rows made whole (see LAST-KNOWN FACTS). A row that answers is taken at its
 * word and updates the memory, so the carry-over ends the moment it reports
 * real facts again; a `held` row is the previous row and teaches nothing; an
 * id that left the list is forgotten. Storage is written only when a
 * remembered fact other than the size changed or an id left. `read` is the
 * number of this list read (`TermEdits.reads`).
 */
export function carryTermFacts(
  mem: TermsMemory,
  list: readonly TermRow[],
  store?: StorageLike | null,
  held: ReadonlySet<string> = NONE_HELD,
  read = Infinity,
): TermRow[] {
  const { known, asked, titles } = mem;
  const listed = new Set<string>();
  let changed = false;
  let stored: ReadonlyMap<string, RememberedFacts> | null = null;
  const rows: TermRow[] = [];
  for (const given of list) {
    const row = coerceTermFacts(given);
    listed.add(row.id);
    if (held.has(row.id)) {
      rows.push(withTitle(titles, row));
      continue;
    }
    let k = known.get(row.id);
    if (!row.stale) {
      if (k === undefined) {
        k = { cwd: "", harness: "", started: 0, cols: 0, rows: 0, sid: "" };
        known.set(row.id, k);
        if (typeof row.title === "string") {
          stored ??= loadTermFacts(store);
          restoreTitle(titles, row.id, stored.get(row.id));
        }
      }
      learnTitle(titles, row, read, k.sid);
      const stamp = titles.get(row.id);
      if (stamp !== undefined && !stamp.saved) {
        stamp.saved = true;
        changed = true;
      }
      if (row.label !== k.label || row.pinned !== k.pinned) {
        k.label = row.label;
        k.pinned = row.pinned;
        changed = true;
      }
      const sid = typeof row.session_id === "string" ? row.session_id : "";
      if (sid !== k.sid) {
        k.sid = sid;
        changed = true;
      }
      if (row.cwd !== "" && row.cwd !== k.cwd) {
        k.cwd = row.cwd;
        changed = true;
      }
      if (row.harness !== "" && row.harness !== k.harness) {
        k.harness = row.harness;
        changed = true;
      }
      if (row.started_unix !== 0 && row.started_unix !== k.started) {
        k.started = row.started_unix;
        changed = true;
      }
      // The size is carried for the cache's life only: a resize is not worth a storage write.
      if (row.cols !== 0) k.cols = row.cols;
      if (row.rows !== 0) k.rows = row.rows;
      rows.push(withTitle(titles, row));
      continue;
    }
    // A stale row that names a session itself is the newest word on it: a later stale read
    // without one must carry that session, not the one before it.
    if (typeof row.session_id === "string" && row.session_id !== "") {
      if (k === undefined) {
        k = { cwd: "", harness: "", started: 0, cols: 0, rows: 0, sid: "" };
        known.set(row.id, k);
      }
      if (k.sid !== row.session_id) {
        k.sid = row.session_id;
        changed = true;
      }
    }
    const own = { cwd: row.cwd, harness: row.harness, started: row.started_unix, cols: row.cols, rows: row.rows };
    if (!lacksFacts(own)) {
      rows.push(withTitle(titles, withKnownPrefs(row, k)));
      continue;
    }
    if ((k === undefined || lacksFacts(k)) && !asked.has(row.id)) {
      asked.add(row.id);
      stored ??= loadTermFacts(store);
      const s = stored.get(row.id);
      if (s !== undefined) {
        k = {
          cwd: k?.cwd || s.cwd,
          harness: k?.harness || s.harness,
          started: k?.started || s.started,
          cols: k?.cols ?? 0,
          rows: k?.rows ?? 0,
          sid: k === undefined ? (s.sid ?? "") : k.sid,
          label: k?.label === undefined ? s.label : k.label,
          pinned: k?.pinned ?? s.pinned,
        };
        restoreTitle(titles, row.id, s);
        known.set(row.id, k);
      }
    }
    if (k === undefined) {
      rows.push(row);
      continue;
    }
    const carried: TermRow = {
      ...withKnownPrefs(row, k),
      cwd: row.cwd || k.cwd,
      harness: row.harness || k.harness,
      started_unix: row.started_unix || k.started,
      cols: row.cols || k.cols,
      rows: row.rows || k.rows,
    };
    // The stale row names no session: without the last known one its session's live row (and so
    // its name) would be matched on no surface.
    if (!row.session_id && k.sid !== "") carried.session_id = k.sid;
    rows.push(withTitle(titles, carried));
  }
  for (const id of titles.keys()) if (!listed.has(id)) titles.delete(id);
  for (const id of known.keys()) {
    if (!listed.has(id)) {
      known.delete(id);
      changed = true;
    }
  }
  for (const id of asked) if (!listed.has(id)) asked.delete(id);
  if (changed) {
    rememberFacts(
      rows.map((r) => {
        const k = known.get(r.id);
        const t = titles.get(r.id);
        return {
          id: r.id,
          cwd: k?.cwd ?? "",
          harness: k?.harness ?? "",
          started: k?.started ?? 0,
          sid: k?.sid,
          label: k?.label,
          pinned: k?.pinned,
          title: t?.title ?? undefined,
          titleSid: t?.sid,
        };
      }),
      store,
    );
  }
  return rows;
}

/** One successful list read, presented: the hold first, then the facts. Called once per read, never per render. */
export function presentTerms(
  mem: TermsMemory,
  raw: readonly TermRow[],
  store?: StorageLike | null,
  read = Infinity,
): TermRow[] {
  const { rows: answered, held, chain } = holdStale(mem.last, raw);
  const rows = carryTermFacts(mem, answered, store, held, read);
  mem.last = { rows, held, chain };
  return rows;
}

/**
 * The settling reads failed: the held rows are presented stale after all, as
 * the rows they were. Null when nothing is held.
 */
export function releaseHeld(mem: TermsMemory): TermRow[] | null {
  const last = mem.last;
  if (last === null || last.held.size === 0) return null;
  const rows = last.rows.map((r) => (last.held.has(r.id) ? { ...r, stale: true } : r));
  mem.last = { rows, held: NONE_HELD, chain: 0 };
  return rows;
}

/** How long after a held read the list is read once more. Just over the runner's 2 s probe. */
export const STALE_CONFIRM_MS = 3_000;

interface CacheState {
  mem: TermsMemory;
  /** The pending settling read of a held one, if any. */
  confirm: ReturnType<typeof setTimeout> | undefined;
  /** The read in flight is the second and last settling read: if it fails, the held rows are released. */
  lastChance: boolean;
}

// Per query cache, so two clients (and two tests) never share a previous read.
const states = new WeakMap<QueryClient, CacheState>();

/**
 * The terminal did not answer the last list read and is shown as its previous
 * row (HELD READ). What that row says may have changed since: it is good for
 * display, not for a decision that needs the present state.
 */
export function isHeldTerm(client: QueryClient, id: string): boolean {
  return states.get(client)?.mem.last?.held.has(id) ?? false;
}

/**
 * The settling read of a held one. A successful read settles it by itself
 * (it never holds the same terminal again). A failed one is tried once more; the second failure
 * releases the held rows inside `readTerms`. With no reader mounted nothing
 * is fetched, and the next reader's own read settles it.
 */
async function settle(client: QueryClient, state: CacheState, lastChance: boolean): Promise<void> {
  state.confirm = undefined;
  state.lastChance = lastChance;
  await client.invalidateQueries({ queryKey: TERMS_KEY });
  state.lastChance = false;
  if (lastChance || state.mem.last === null || state.mem.last.held.size === 0) return;
  if (client.getQueryState(TERMS_KEY)?.status !== "error") return;
  state.confirm = setTimeout(() => void settle(client, state, true), STALE_CONFIRM_MS);
}

async function readTerms(client: QueryClient, signal: AbortSignal): Promise<TermRow[]> {
  const edits = editsOf(client);
  const read = ++edits.reads;
  let state = states.get(client);
  if (state === undefined) {
    state = { mem: newTermsMemory(edits.titles), confirm: undefined, lastChance: false };
    states.set(client, state);
  }
  const s = state;
  let raw: TermRow[];
  try {
    raw = await listTerms(signal);
  } catch (e) {
    if (s.lastChance && !signal.aborted) {
      // Nothing more is scheduled: say what the last answer said, and let the read fail as it did.
      const released = releaseHeld(s.mem);
      // These are the rows of the last read that succeeded, so they keep its time.
      if (released !== null) {
        const shown = overlayWrites(edits, released, NONE_HELD, read);
        client.setQueryData(TERMS_KEY, shown, { updatedAt: client.getQueryState(TERMS_KEY)?.dataUpdatedAt });
      }
    }
    throw e;
  }
  const rows = presentTerms(s.mem, raw, undefined, read);
  const held = s.mem.last?.held ?? NONE_HELD;
  moveLocalPrefs(client, rows, held);
  clearTimeout(s.confirm);
  s.confirm =
    held.size > 0 ? setTimeout(() => void settle(client, s, false), STALE_CONFIRM_MS) : undefined;
  return holdOrder(client, overlayWrites(edits, rows, held, read), read);
}

/// The ONE definition of the `["terms"]` query, shared by `useTerms`, the
/// notifier's read and the nav state's blocked count (HUBDOOR) so they never
/// drift, and so every one of them sees presented rows.
export const termsQueryOptions = queryOptions({
  queryKey: ["terms"] as const,
  queryFn: ({ client, signal }) => readTerms(client, signal),
  staleTime: 15_000,
  // A grid owner can change while this tab was hidden (another tab, a local
  // attach): one refetch when the tab is visible again, only if the row is
  // older than staleTime. Not polling; the global default is off.
  refetchOnWindowFocus: true,
});

/// One empty list for every "no data yet" read, so memoised joins keyed on the
/// list's identity do not recompute on each render while the query is pending.
const NO_TERMS: TermRow[] = [];

export function useTerms(): {
  terms: TermRow[];
  isLoading: boolean;
  /// The last read failed. `terms` keeps whatever an earlier read returned (or
  /// is empty): callers must not treat an error as "no such terminal".
  isError: boolean;
} {
  const q = useQuery(termsQueryOptions);
  return { terms: q.data ?? NO_TERMS, isLoading: q.isPending, isError: q.isError };
}
