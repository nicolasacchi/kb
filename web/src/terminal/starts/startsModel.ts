// What the launcher offers first: which projects, in which order, and what each
// row starts. Pure: the answer of `/api/term-starts`, the terminals, the saved
// launches and what this browser remembers come in, rows come out. No clock, no
// network.
//
// The order is the daemon's and is held while the dialog is open: the caller
// passes the answer it opened with, and the newest one only for the last session
// of each project (`latest`).

import type { TermRow } from "../../api/terms";
import { dayBucket, timeAgo } from "../../lib/time";
import { isLaunchHarness, launchHarnessLabel, pickLaunchHarness, validateCwd } from "../../lib/termLaunch";
import { resumeRefusal } from "../hub/launchResume";
import { coerceTermFacts, cwdProject, type WholeTermRow } from "../hub/termHub";
import type { TermLaunch } from "../launches/launchesApi";
import type { LaunchTarget } from "../launches/startTerminal";
import { isPausedRow } from "../pause/pauseModel";
import type { TermStartLast, TermStartProject, TermStarts } from "./startsApi";
import type { MadeProject } from "./madeProject";

/** How many projects the first view has. */
export const SHORT_ROWS = 5;
/** A session that stopped longer ago is among the older ones. */
export const GO_ON_SECS = 7 * 86_400;

/** Whose New session button was pressed: its project comes first. */
export type StartsDoor = { term: string } | { project: string };

/** A project as a row is made from it; without a `last` when only a terminal knows it. */
export interface StartProject extends Omit<TermStartProject, "last" | "starts_30d"> {
  last: TermStartLast | null;
}

/** What the project's last session offers: its terminal, or going on with it. */
export type StartNext =
  | { kind: "open"; term: string; name: string }
  | { kind: "goon"; last: TermStartLast; label: string };

export interface StartRow {
  id: string;
  name: string;
  /** As it is sent. */
  cwd: string;
  /** As it is shown. */
  folder: string;
  harness: string;
  /** Tool, model, screen and time, as far as they are known. */
  meta: string;
  fullscreen: boolean;
  next: StartNext | null;
}

export interface StartRows {
  door: StartRow | null;
  short: StartRow[];
  all: StartRow[];
}

/** A folder a start did not find any more, and when (unix seconds). */
export interface GoneCwd {
  cwd: string;
  at: number;
}

const HOME_RE = /^(?:\/home\/[^/]+|\/Users\/[^/]+|\/root)(?=\/|$)/;

/** A folder to read: the home folder is `~`. */
export const shownFolder = (cwd: string): string => cwd.replace(HOME_RE, "~");

const rowName = (p: StartProject): string => (shownFolder(p.cwd).replace(/\/$/, "") === "~" ? "Home folder" : p.name);

/** `today`, or how long ago. */
export function lastActive(unix: number, nowMs: number): string {
  if (!(unix > 0)) return "";
  return dayBucket(unix) === dayBucket(Math.floor(nowMs / 1000)) ? "today" : timeAgo(unix, nowMs);
}

const usable = (p: { cwd: string; harness: string }): boolean => isLaunchHarness(p.harness) && validateCwd(p.cwd) === null;

/** Own-property read: a tool's name such as "constructor" must not reach the prototype. */
export function usualModel(answer: TermStarts | undefined, harness: string): string | undefined {
  if (answer === undefined || !Object.prototype.hasOwnProperty.call(answer.models, harness)) return undefined;
  return answer.models[harness];
}

/** Whether `term` runs, or could bring back, the session `sid`. */
function belongsTo(term: WholeTermRow, sid: string): boolean {
  return (
    term.session_id === sid ||
    term.resume_sid === sid ||
    term.session_hint?.session_id === sid ||
    term.ended?.resume.resume_sid === sid
  );
}

const isLive = (t: WholeTermRow): boolean => !t.stale && !t.pane_dead && t.ended === undefined;

const newest = (terms: readonly WholeTermRow[]): WholeTermRow | undefined =>
  terms.reduce<WholeTermRow | undefined>((best, t) => (best === undefined || t.started_unix > best.started_unix ? t : best), undefined);

/** A project that only a terminal knows. Null when the terminal lost its facts. */
function fromTerminal(t: WholeTermRow, answer: TermStarts): StartProject | null {
  if (validateCwd(t.cwd) !== null) return null;
  return {
    id: `term:${t.id}`,
    name: t.project ?? cwdProject(t.cwd),
    cwd: t.cwd,
    harness: isLaunchHarness(t.harness) ? t.harness : pickLaunchHarness(answer.last_harness),
    last_start_unix: t.started_unix,
    active_unix: 0,
    last: null,
  };
}

/** A project whose folder this browser made. */
const fromMade = (m: MadeProject): StartProject => ({
  id: `made:${m.cwd}`,
  name: cwdProject(m.cwd),
  cwd: m.cwd,
  harness: m.harness,
  last_start_unix: m.at,
  active_unix: m.at,
  last: null,
});

/** The project of the door the dialog was opened by, or null when nothing here knows it. */
export function doorProject(
  door: StartsDoor | undefined,
  answer: TermStarts,
  given: readonly TermRow[],
): StartProject | null {
  if (door === undefined) return null;
  const terms = given.map(coerceTermFacts);
  const known = answer.projects.filter(usable);
  if ("project" in door) {
    // An address says the id of a declared project, and another project can have that word for its name.
    const named = known.find((p) => p.id === door.project) ?? known.find((p) => p.name === door.project);
    if (named !== undefined) return named;
    const there = newest(terms.filter((t) => (t.project ?? cwdProject(t.cwd)) === door.project && validateCwd(t.cwd) === null));
    return there === undefined ? null : fromTerminal(there, answer);
  }
  const t = terms.find((x) => x.id === door.term);
  if (t === undefined) return null;
  const its = t.project ?? cwdProject(t.cwd);
  const at = known.find((p) => p.cwd === t.cwd) ?? known.find((p) => p.id === its) ?? known.find((p) => p.name === its);
  return at ?? fromTerminal(t, answer);
}

function nextOf(last: TermStartLast | null, tool: string, terms: readonly WholeTermRow[] | null, nowMs: number): StartNext | null {
  // Without the list of terminals nobody knows whether the session runs in one: going on could run it twice.
  if (last === null || terms === null) return null;
  const own = terms.filter((t) => belongsTo(t, last.session_id));
  const at = own.find(isLive) ?? own.find(isPausedRow);
  if (at !== undefined) return { kind: "open", term: at.id, name: last.name };
  // It runs outside kb, or in a terminal that does not answer just now.
  if (last.running || own.some((t) => t.stale && t.ended === undefined)) return null;
  const late = nowMs / 1000 - last.active_unix > GO_ON_SECS;
  if (late || !usable(last) || resumeRefusal(last) !== null) return null;
  const label = last.harness === tool ? last.name : `${last.name} (${launchHarnessLabel(last.harness)})`;
  return { kind: "goon", last, label };
}

export interface StartsInput {
  /** The answer the dialog opened with: which rows, and their order. */
  answer: TermStarts;
  /** The newest answer: only the last sessions are taken from it. */
  latest: TermStarts;
  door: StartProject | null;
  terms: readonly TermRow[];
  /** False while the list of terminals was never read: then no session is offered to go on with. */
  termsKnown: boolean;
  saved: readonly TermLaunch[];
  /** The projects this browser made, newest first. */
  made: readonly MadeProject[];
  gone: readonly GoneCwd[];
  /** The tools that can start full screen here, and what this browser started last for each. */
  canFullscreen: readonly string[];
  fullscreen: Readonly<Record<string, boolean>>;
  nowMs: number;
}

export function startRows(i: StartsInput): StartRows {
  const terms = i.terms.map(coerceTermFacts);
  const last = new Map(i.latest.projects.map((p) => [p.id, p.last]));
  // The daemon does not know that a folder is gone: this browser found out. A session there since then says it is back.
  const there = (p: StartProject): boolean => !i.gone.some((g) => g.cwd === p.cwd && g.at >= p.last_start_unix);
  const fullscreen = (tool: string): boolean => {
    if (!i.canFullscreen.includes(tool)) return false;
    const t = newest(terms.filter((x) => x.harness === tool && x.started_unix > 0));
    return t !== undefined ? t.renderer === "fullscreen" : i.fullscreen[tool] === true;
  };
  const row = (p: StartProject): StartRow => {
    const full = fullscreen(p.harness);
    const model = usualModel(i.answer, p.harness);
    const when = lastActive(p.active_unix, i.nowMs);
    const meta = [
      launchHarnessLabel(p.harness),
      ...(model !== undefined ? [`usually ${model}`] : []),
      ...(full ? ["full screen"] : []),
      ...(when !== "" ? [when] : []),
    ];
    return {
      id: p.id,
      name: rowName(p),
      cwd: p.cwd,
      folder: shownFolder(p.cwd),
      harness: p.harness,
      meta: meta.join(" · "),
      fullscreen: full,
      next: nextOf(last.get(p.id) ?? p.last, p.harness, i.termsKnown ? terms : null, i.nowMs),
    };
  };
  // The daemon knows a project from its first saved session on. Until then the browser that made it does.
  const known = new Set(i.answer.projects.map((p) => p.cwd));
  const made = i.made.filter((m) => !known.has(m.cwd) && i.door?.cwd !== m.cwd).map(fromMade);
  const listed: StartProject[] = [...made, ...i.answer.projects].filter((p) => usable(p) && there(p));
  const door = i.door !== null && there(i.door) ? i.door : null;
  const doorId = door?.id;
  const all = door === null || listed.some((p) => p.id === doorId) ? listed : [door, ...listed];
  // One press starts the same thing from the saved launches above.
  const isSaved = (p: StartProject): boolean =>
    i.saved.some((l) => l.cwd === p.cwd && l.harness === p.harness && !l.prompt && l.timer === undefined);
  const short = all.filter((p) => p.id !== doorId && !isSaved(p)).slice(0, SHORT_ROWS - (door === null ? 0 : 1));
  return { door: door === null ? null : row(door), short: short.map(row), all: all.map(row) };
}

/** What a press on the row's large part starts. Its model is only shown: kb knows neither its provider nor its thinking level. */
export function startTarget(r: StartRow): LaunchTarget {
  return { harness: r.harness, cwd: r.cwd, ...(r.fullscreen ? { renderer: "fullscreen" as const } : {}) };
}

/** Going on with the last session, in its own tool and folder. */
export function goOnTarget(last: TermStartLast): LaunchTarget {
  return { harness: last.harness, cwd: last.cwd, sid: last.session_id, name: last.name };
}

/** Everything a press on the row can do: when it changes, the row is another target. */
export function rowKey(r: StartRow): string {
  const next = r.next === null ? "" : r.next.kind === "open" ? `open ${r.next.term}` : `goon ${r.next.last.session_id}`;
  return [r.id, r.cwd, r.harness, r.fullscreen ? "full" : "", next].join("\n");
}

const plain = (s: string): string => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** The rows whose name or folder has every word of `query`, wherever they stand. The order stays. */
export function searchRows(rows: readonly StartRow[], query: string): StartRow[] {
  const words = plain(query).split(/\s+/).filter((w) => w !== "");
  return rows.filter((r) => {
    const text = plain(`${r.name} ${r.cwd} ${r.folder}`);
    return words.every((w) => text.includes(w));
  });
}
