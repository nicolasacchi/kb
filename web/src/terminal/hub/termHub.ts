// HUBCORE — everything the Terminals hub decides, as pure functions.
//
// No React, no DOM, no clock: the join of terminal rows with live-session rows,
// the row order, the filters and the one URL builder/parser for `/terminals`.
// A row's own label, pin and program title are the server's and always win. The
// browser-local ones and the remembered names arrive as plain arguments (see
// termPrefs.ts): a local label or pin speaks for a row that has none, a
// remembered title for a row that lacks the field. Nothing here fetches anything.
//
// A row carries two readings of the same daemon facts: `tier` is the ORDER
// (a pin is a tier), `run` is what the terminal is doing (a pin is not a run
// state). Neither is ever guessed from screen text.

import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { isLaunchHarness } from "../../lib/termLaunch";
import { termAsks, termState } from "../asks";
import { describeActivity, isUnplaced } from "./activity";
import { resolveTitle, type AutoNameEntry } from "./autoName";
import { rowGroup, type RowGroup } from "../groups/groupPlace";
import { byChain, fixedFirst, sinceOf } from "../order/ownOrder";
import { runOf, type RunState, type TermActivity, type TitleSource } from "./runState";
import { scopeFrom, scopeHere, type Scope } from "./scopeHere";

export type HubTier = "needs" | "pinned" | "working" | "idle" | "ended";

/** The named group of a row, and the heading it is drawn under, are in `RowGroup`; `project` never says a group. */
export interface HubRow extends RowGroup {
  term: WholeTermRow;
  /** The live-status row whose `session_id` equals the term's; null when unbound or absent. */
  live: LiveStatusRow | null;
  tier: HubTier;
  /** What the terminal is doing; never "pinned" (a pinned terminal is still working or idle). */
  run: RunState;
  /** `run` in words plus the typed facts behind it. */
  activity: TermActivity;
  label: string | null;
  pinned: boolean;
  /** The name from the one ladder (`resolveTitle`). */
  title: string;
  /** Which rung of the ladder produced `title`. */
  titleSource: TitleSource;
  /**
   * The project the daemon knows for the term's folder, else the basename of its cwd ("/" for the
   * root); `UNPLACED_PROJECT` for a terminal that does not answer and whose folder this browser never
   * learned.
   */
  project: string;
  /** Unix seconds the block began (blocked rows only), else null. */
  needsSince: number | null;
  /** True when the row ended and its session runs outside kb now, however silent it is. */
  outside?: boolean | undefined;
}

/** What the Terminals page leaves out by itself, inside the scope of its window. */
export interface HubFilter {
  harness: string | null;
  needs: boolean;
}

export const NO_FILTER: HubFilter = { harness: null, needs: false };

export interface HubUrl {
  /** `/terminals/:id` */
  id: string | null;
  /** `?project=<name>` or `?group=<group id>`: what the window is about; null is everything. */
  scope: Scope | null;
  filter: HubFilter;
  /** `?launch=1` */
  launch: boolean;
  /** `?resume=<sid>`; only ever set together with `launch`. */
  resume: string | null;
  /** `?anyway=1`: a second copy of that session was asked for, knowing that it runs. Only with `resume`. */
  anyway: boolean;
  /** `?past=1`: the launcher opens at the past sessions. Only with `launch`, and not with `resume`. */
  past: boolean;
  /** `?from=<terminal id>`: the launcher offers that terminal's project first. Only with `launch`, and with neither of the two above. */
  from: string | null;
}

export interface HubUrlInput {
  id?: string | null;
  /** Not given: the one of this tab. Null: everything, said on purpose. */
  scope?: Scope | null;
  filter?: Partial<HubFilter>;
  launch?: boolean;
  resume?: string | null;
  anyway?: boolean;
  past?: boolean;
  from?: string | null;
}

export interface HubPrefs {
  /** Browser-local labels and pins: for a runner that does not keep them, or not moved to it yet. */
  labels: Readonly<Record<string, string>>;
  pins: ReadonlySet<string>;
  /** Automatic names this browser remembers, by term id. */
  names?: Readonly<Record<string, AutoNameEntry>>;
}

export const HUB_PATH = "/terminals";

/**
 * The project of a stale terminal with no known cwd. Not "/": that is the root
 * directory, and this terminal is in no folder we can name. It reads as the
 * heading of its own group.
 */
export const UNPLACED_PROJECT = "Not answering";

/** A `TermRow` whose runner facts are made whole ("" and 0 stand for "not known"); see `coerceTermFacts`. */
export type WholeTermRow = Omit<TermRow, "harness" | "cwd" | "started_unix" | "pane_pid" | "cols" | "rows"> & {
  harness: string;
  cwd: string;
  started_unix: number;
  pane_pid: number;
  cols: number;
  rows: number;
};

/**
 * The daemon lists a terminal whose holder does not answer with EVERY runner
 * fact null (`harness`, `cwd`, `started_unix`, `pane_pid`, `cols`, `rows`),
 * whatever `TermRow` says. This is the row with those as ""/0, so nothing
 * downstream meets a null; a complete row is returned as it is.
 */
export function coerceTermFacts(term: TermRow): WholeTermRow {
  const t: Record<"harness" | "cwd" | "started_unix" | "pane_pid" | "cols" | "rows", unknown> = term;
  const str = (v: unknown): v is string => typeof v === "string";
  const num = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
  if (str(t.harness) && str(t.cwd) && num(t.started_unix) && num(t.pane_pid) && num(t.cols) && num(t.rows)) {
    return term as WholeTermRow;
  }
  return {
    ...term,
    harness: str(t.harness) ? t.harness : "",
    cwd: str(t.cwd) ? t.cwd : "",
    started_unix: num(t.started_unix) ? t.started_unix : 0,
    pane_pid: num(t.pane_pid) ? t.pane_pid : 0,
    cols: num(t.cols) ? t.cols : 0,
    rows: num(t.rows) ? t.rows : 0,
  };
}

/** Router state stamped on an entry reached FROM the hub. `depth` counts the entries pushed since the
 * hub (1 for the row's own push, +1 per terminal-to-terminal switch), so a phone's panel close can
 * pop exactly back to the hub whatever happened in between; anything unmarked is not popped. */
export const fromHubState = (depth = 1): { fromHub: true; depth: number } => ({ fromHub: true, depth });
export const FROM_HUB_STATE = fromHubState(1);
export const hubDepth = (state: unknown): number => {
  if (typeof state !== "object" || state === null) return 0;
  const s = state as { fromHub?: unknown; depth?: unknown };
  return s.fromHub === true && typeof s.depth === "number" && Number.isInteger(s.depth) && s.depth > 0 ? s.depth : 0;
};
export const isFromHub = (state: unknown): boolean => hubDepth(state) > 0;
/** Terminal-to-terminal switch options: a PUSH (Back undoes the switch) that carries the marker one deeper. */
export const switchNavOptions = (state: unknown): { state?: unknown } =>
  isFromHub(state) ? { state: fromHubState(hubDepth(state) + 1) } : {};

// Same grammar as `openTermParam` in lib/termId.ts (a test pins the
// two against each other); kept local so this module imports no component.
const TERM_ID_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;
const RESUME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

const TIER_RANK: Readonly<Record<HubTier, number>> = {
  needs: 0,
  pinned: 1,
  working: 2,
  idle: 3,
  ended: 4,
};

/** The word for a runner fact that is not known (a stale holder reports every fact as null). */
export const UNKNOWN_FACT = "unknown";

/** The harness word to show: the runner's, or "unknown" when it reported none. */
export function termHarness(term: Pick<TermRow, "harness">): string {
  return typeof term.harness === "string" && term.harness !== "" ? term.harness : UNKNOWN_FACT;
}

/** Basename of a directory, "/" for the root, "unknown" when the runner reported none. */
export function cwdProject(cwd: string | null | undefined): string {
  // A stale row's cwd is null and stays null (the wire type says so); a
  // non-string from any other source must not crash every page either.
  if (typeof cwd !== "string") return UNKNOWN_FACT;
  const parts = cwd.split("/").filter((p) => p !== "");
  return parts.length === 0 ? "/" : parts[parts.length - 1];
}

/** Own-property read: a term id such as "constructor" must not reach the prototype. */
function own<T>(rec: Readonly<Record<string, T>> | undefined, id: string): T | undefined {
  return rec !== undefined && Object.prototype.hasOwnProperty.call(rec, id) ? rec[id] : undefined;
}

function tierOf(term: TermRow, live: LiveStatusRow | null, pinned: boolean, ended: boolean): HubTier {
  if (ended) return "ended";
  if (termAsks(term, live)) return "needs";
  if (pinned) return "pinned";
  const s = termState(term, live);
  return s === "working" || s === "stalled" ? "working" : "idle";
}

/** Pure left join: one HubRow per term, input order; first live match wins. */
export function joinHub(
  terms: readonly TermRow[],
  live: readonly LiveStatusRow[],
  prefs: HubPrefs,
): HubRow[] {
  const bySid = new Map<string, LiveStatusRow>();
  for (const l of live) if (!bySid.has(l.session_id)) bySid.set(l.session_id, l);
  return terms.map((given) => {
    // First thing: a caller may hand in the daemon's stale shape (null facts) directly.
    const term = coerceTermFacts(given);
    const sid = term.session_id ?? null;
    const lv = sid !== null ? (bySid.get(sid) ?? null) : null;
    // One that ended is bound to nothing; the session a Resume would bring back still names it.
    const last = term.ended?.resume.resume_sid ?? null;
    // A local copy is forgotten once the server has it, so one that is left speaks where the server has none.
    const label = term.label || own(prefs.labels, term.id) || null;
    const pinned = term.pinned === true || prefs.pins.has(term.id);
    const folder = isUnplaced(term) ? UNPLACED_PROJECT : cwdProject(term.cwd);
    const project = folder === UNPLACED_PROJECT ? folder : (term.project ?? folder);
    // Ended, for every surface and every reading of the row = the pane died, its holder does
    // not answer, or it carries an `ended` fact (BPH-S3: a paused one has no pane).
    // `tier === "ended"` holds exactly when `run === "ended"`.
    const ended = term.pane_dead || term.stale || term.ended !== undefined;
    const tier = tierOf(term, lv, pinned, ended);
    const run = runOf({
      paneDead: ended,
      blocked: termAsks(term, lv),
      state: termState(term, lv),
      bound: sid !== null,
    });
    const { title, source: titleSource } = resolveTitle({
      id: term.id,
      label,
      live: lv ?? (sid === null && last !== null ? (bySid.get(last) ?? null) : null),
      bound: sid !== null,
      sid,
      paneDead: ended,
      // A name tells terminals apart, so it says the folder: working copies share the project.
      project: folder,
      harness: term.harness,
      cwd: term.cwd,
      started: term.started_unix,
      programTitle: term.title,
      remembered: own(prefs.names, term.id),
    });
    const needsSince =
      tier === "needs"
        ? ((lv?.blocked ? (lv.blocked_since_unix ?? lv.since_unix) : null) ?? term.started_unix)
        : null;
    const activity = describeActivity(term, lv, run, needsSince);
    const goesOn = ended ? bySid.get(sid ?? last ?? term.resume_sid ?? "") : undefined;
    const outside = goesOn?.place === "outside" ? true : undefined;
    return { term, live: lv, tier, run, activity, label, pinned, title, titleSource, project, needsSince, outside, ...rowGroup(term) };
  });
}

function cmpStr(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function cmpRows(a: HubRow, b: HubRow): number {
  const t = TIER_RANK[a.tier] - TIER_RANK[b.tier];
  if (t !== 0) return t;
  let c = 0;
  if (a.tier === "needs") {
    c = (a.needsSince ?? 0) - (b.needsSince ?? 0); // oldest block first
  } else if (a.tier === "pinned") {
    c = cmpStr(a.label ?? "", b.label ?? "");
  } else if (a.tier === "ended") {
    // BPH-S3: ended rows read newest-ended first; a row with no `ended` fact falls back to its start time.
    c = (b.term.ended?.at_unix ?? b.term.started_unix ?? 0) - (a.term.ended?.at_unix ?? a.term.started_unix ?? 0);
  } else {
    c = sinceOf(b) - sinceOf(a); // newest first; one that was started again is as old as its first terminal
  }
  return c !== 0 ? c : byChain(a, b);
}

/** Of the live rows those that stand still lead, in the operator's own order. */
function cmpShown(a: HubRow, b: HubRow): number {
  const own = a.tier === "ended" || b.tier === "ended" ? 0 : fixedFirst(a, b);
  return own !== 0 ? own : cmpRows(a, b);
}

/** Total, clock-free order. `rows[0..endedStart)` are live, the rest the ended group. */
export function orderHub(rows: readonly HubRow[]): { rows: HubRow[]; endedStart: number } {
  const out = [...rows].sort(cmpShown);
  const i = out.findIndex((r) => r.tier === "ended");
  return { rows: out, endedStart: i === -1 ? out.length : i };
}

/** The name of the row's own folder: a working copy stands under the project of its repository. */
export const folderOf = (r: Pick<HubRow, "term" | "project">): string =>
  r.term.project === undefined ? r.project : cwdProject(r.term.cwd);

export function filterHub(rows: readonly HubRow[], f: HubFilter): HubRow[] {
  return rows.filter((r) => (f.harness === null || r.term.harness === f.harness) && (!f.needs || r.tier === "needs"));
}

/**
 * Chips for the filter bar. `harnesses` lists real row values; the URL grammar only
 * carries LAUNCH_HARNESSES (and a bounded, control-free project), so a consumer must
 * offer only URL-representable chips.
 */
export function hubFilterOptions(rows: readonly HubRow[]): {
  projects: string[];
  harnesses: string[];
} {
  const uniq = (xs: string[]): string[] => [...new Set(xs.filter((x) => x !== ""))].sort(cmpStr);
  return {
    projects: uniq(rows.map((r) => r.project)),
    harnesses: uniq(rows.map((r) => r.term.harness ?? "")),
  };
}

/** Ids of the rows that need the operator, oldest block first. */
export function needsYouIds(rows: readonly HubRow[]): string[] {
  return rows
    .filter((r) => r.tier === "needs")
    .sort(cmpRows)
    .map((r) => r.term.id);
}

function validId(v: unknown): string | null {
  return typeof v === "string" && TERM_ID_RE.test(v) ? v : null;
}

/** The canonical form of any input: invalid parts dropped, resume only with launch. */
function normalise(u: HubUrlInput): HubUrl {
  const launch = u.launch === true;
  const resume = launch && typeof u.resume === "string" && RESUME_RE.test(u.resume) ? u.resume : null;
  const past = launch && resume === null && u.past === true;
  const given: { project?: unknown; group?: unknown } = u.scope ?? {};
  return {
    id: validId(u.id),
    scope: scopeFrom(given.project, given.group),
    filter: {
      harness: isLaunchHarness(u.filter?.harness as string | null | undefined)
        ? (u.filter?.harness as string)
        : null,
      needs: u.filter?.needs === true,
    },
    launch,
    resume,
    anyway: resume !== null && u.anyway === true,
    past,
    from: launch && resume === null && !past ? validId(u.from) : null,
  };
}

/**
 * `/terminals`, `/terminals/<id>`, plus `?project=` or `?group=`, then `&harness=&needs=1&launch=1&resume=&anyway=1&past=1&from=`
 * in that order. Every link to a terminal is built here, so every one keeps what the window is about.
 */
export function buildHubUrl(input: HubUrlInput = {}): string {
  const u = normalise(input.scope === undefined ? { ...input, scope: scopeHere() } : input);
  const q = new URLSearchParams();
  if (u.scope !== null) {
    if ("group" in u.scope) q.set("group", u.scope.group);
    else q.set("project", u.scope.project);
  }
  if (u.filter.harness !== null) q.set("harness", u.filter.harness);
  if (u.filter.needs) q.set("needs", "1");
  if (u.launch) q.set("launch", "1");
  if (u.resume !== null) q.set("resume", u.resume);
  if (u.anyway) q.set("anyway", "1");
  if (u.past) q.set("past", "1");
  if (u.from !== null) q.set("from", u.from);
  const qs = q.toString();
  return (u.id !== null ? `${HUB_PATH}/${u.id}` : HUB_PATH) + (qs === "" ? "" : `?${qs}`);
}

const empty = (id: string | null = null): HubUrl => ({
  id,
  scope: null,
  filter: { ...NO_FILTER },
  launch: false,
  resume: null,
  anyway: false,
  past: false,
  from: null,
});

/**
 * TOTAL: never throws; anything malformed degrades to the defaults. The result
 * has no cwd and no launch harness: `harness` is only the list filter. A launch
 * takes its cwd and harness from the resumed session's own row, never the URL.
 */
export function parseHubUrl(pathname: string, search: string | URLSearchParams): HubUrl {
  try {
    let id: string | null = null;
    if (typeof pathname === "string") {
      const m = /^\/terminals(?:\/([^/]*))?\/?$/.exec(pathname);
      if (m && m[1] !== undefined) id = validId(m[1]);
    }
    let q: URLSearchParams;
    if (typeof search === "string") q = new URLSearchParams(search);
    else if (search instanceof URLSearchParams) q = search;
    else return empty(id);
    const g = (k: string): string | null => {
      const v = q.get(k);
      return typeof v === "string" ? v : null;
    };
    return normalise({
      id,
      scope: scopeFrom(g("project"), g("group")),
      filter: { harness: g("harness"), needs: g("needs") === "1" },
      launch: g("launch") === "1",
      resume: g("resume"),
      anyway: g("anyway") === "1",
      past: g("past") === "1",
      from: g("from"),
    });
  } catch {
    return empty();
  }
}
