// T14 — the SPA client for the kb-term terminal routes (`/api/terms/*`).
//
// Route paths, the intent-header pair, the ticket response shape and the
// list envelope below are copied from the merged server contract:
//
//   * `crates/kb-server/src/router.rs`: `GET /terms`,
//     `POST /terms/{id}/ticket`, `GET /terms/{id}/ws`.
//   * `crates/kb-server/src/terminal/gate.rs`: `TERMINAL_INTENT_HEADER`
//     is the `"x-kb-intent"` literal (HTTP header names are
//     case-insensitive); the gate requires the value `terminal` on
//     every POST. The SPA constant spells the canonical case.
//   * `crates/kb-server/src/routes/terms.rs`: `TicketResponse`
//     (`{ticket, expires_in, term}`, 32 lowercase-hex chars, single-use
//     ~30 s TTL) and the list envelope `{terms: [...]}` whose items are the
//     generated `TermItem` (the runner's facts, each nullable, plus the
//     T13-enriched `session_id`/`state`/`blocked`/`session_hint`).
//
// Terminal BYTES never enter TanStack Query; this module only mints
// tickets and lists rows. The per-panel WebSocket lives in
// `terminal/session.ts` and is deliberately NOT routed through
// `api/sse.ts` or the SharedWorker (invariant #24 carve-out).

import { BROWSER_HEADER, browserId } from "../terminal/browserId";
import { setClonesCount } from "../terminal/fromrepo/clonesCount";
import { beginLookRead, publishLooks, type Look } from "../terminal/toldLook";
import { currentDaemonBase } from "./base";
import { decodeRows, isRecord, num, oneOf, str } from "./decode";
import type { TermWayMade } from "./generated/TermWayMade";
import type { GroupBy } from "./generated/GroupBy";
import type { LiveState } from "./generated/LiveState";
import type { TermItem } from "./generated/TermItem";
import { decodeGoOn } from "./goOnDecode";
import { decodeEnded, decodeMemoryFacts, decodePausing } from "./pauseDecode";
import { decodeWay } from "./wayDecode";

/**
 * The intent-header pair the terminal gate requires on every POST and
 * every GET (`crates/kb-server/src/terminal/gate.rs`:
 * `TERMINAL_INTENT_HEADER` and the `terminal_intent()` value check). The literals are pinned by
 * `terms.test.ts`; change them together with the server file.
 */
export const TERMINAL_INTENT_HEADER = "X-Kb-Intent";
export const TERMINAL_INTENT_VALUE = "terminal";

/** A non-2xx answer from the terminal routes. */
export class TermsApiError extends Error {
  readonly status: number;
  /** problem+json `type` (e.g. `urn:kb:errors:terminal-not-found`), or null. */
  readonly type: string | null;
  constructor(status: number, type: string | null, message: string) {
    super(message);
    this.name = "TermsApiError";
    this.status = status;
    this.type = type;
  }
}

/** The `POST /api/terms/{id}/ticket` reply (`terms.rs` `TicketResponse`). */
export interface TicketResult {
  ticket: string;
  expires_in: number;
  term: string;
}

/**
 * One `GET /api/terms` row: the generated `TermItem` (ts-rs, from
 * `routes/terms.rs`), so every runner fact is as nullable here as on the wire
 * (a stale holder, a socket on disk that nothing answers, reports `{id,
 * stale: true}` with every fact `null`; consumers must handle that, the compiler
 * enforces it). Three deliberate differences, all checked in `drift.ts`:
 *
 *   * the enrichment fields (`session_id`, `state`, `blocked`, `session_hint`)
 *     are optional, so a reader tolerates a daemon from before them;
 *   * `renderer` is narrowed to the one value the SPA acts on. The wire carries
 *     any string (a newer runner may add one); `decodeTermRow` keeps
 *     `"fullscreen"` and treats every other value as the classic renderer;
 *   * `label`, `pinned` and `title` are not in the generated type: the daemon
 *     passes them through as the runner sends them, absent when it does not
 *     know them, so they are optional here.
 */
export type TermRow = Omit<
  TermItem,
  "renderer" | "session_id" | "state" | "blocked" | "session_hint" | "keep_running" | "ended" | "pausing" | "memory" | "unresponsive"
> & {
  /**
   * BPH-S2 pause facts (the daemon's typed `TermItem` fields): optional here so
   * a daemon from before them still reads. Decoded by the pause lane.
   */
  keep_running?: boolean;
  ended?: TermItem["ended"];
  pausing?: TermItem["pausing"];
  memory?: TermItem["memory"];
  unresponsive?: boolean;
  session_id?: string | null;
  state?: LiveState | null;
  blocked?: boolean;
  /**
   * Derived folder-match guess for a row with no verified binding (null
   * when absent). Never verified, never persisted, never a gate input; a
   * later verified beat replaces it with `session_id`.
   */
  session_hint?: TermSessionHint | null;
  /**
   * FSR2: the terminal's renderer. Present (as `"fullscreen"`) only for a
   * Claude or omp terminal launched with the harness's own full-screen
   * renderer; absent means the classic main-screen renderer (and every older
   * runner).
   */
  renderer?: "fullscreen";
  /**
   * The operator's label, whether the terminal is pinned, and the program's own
   * terminal title as tmux knows it. ABSENT: this runner does not know (an older
   * one, or a stale row that did not answer). `null` / `false`: known, not set.
   */
  label?: string | null;
  pinned?: boolean;
  title?: string | null;
};

/** The `PATCH /api/terms/{id}` body: only the fields to change; a null label clears it. */
export interface TermPrefsPatch {
  label?: string | null;
  pinned?: boolean;
  /** With `label`: a person renames it, so the session it has now gets the name too. */
  name_session?: true;
}

/** The renderer choice of Claude and omp (`classic` is the default and is never sent). */
export type Renderer = "classic" | "fullscreen";

/** A guessed session link: same harness and exactly the same cwd. */
export interface TermSessionHint {
  session_id: string;
  via: "cwd";
}

/** The refusal in a non-2xx answer of a terminal route. */
export async function termsError(res: Response): Promise<TermsApiError> {
  let type: string | null = null;
  let message = `${res.status} ${res.statusText}`;
  try {
    const p = (await res.json()) as { type?: string; title?: string; detail?: string };
    if (typeof p.type === "string") type = p.type;
    if (typeof p.title === "string") message = `${p.title}: ${p.detail ?? ""}`;
  } catch {
    // Bodiless 404 (terminal disabled) or unparseable body — the status
    // line above is the message.
  }
  return new TermsApiError(res.status, type, message);
}

/**
 * Mint a single-use ticket for `termId`. Same-origin, so the browser
 * adds `Origin` automatically (never set it — the server demands exact
 * Origin equality). No `Authorization` / `X-Kb-Token` (the gate refuses
 * token callers when `refuse_token_callers` is on). Non-2xx throws
 * `TermsApiError`; 404 = terminal disabled or session gone, no retry.
 */
export const AUTH_EXPIRED_TYPE = "urn:kb:errors:auth-expired";

export async function mintTicket(termId: string, signal?: AbortSignal): Promise<TicketResult> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/ticket`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
      [BROWSER_HEADER]: browserId(),
    },
    body: "{}",
    signal,
    // Never follow an edge-auth (login) redirect: it would surface as an opaque
    // cross-origin TypeError, indistinguishable from being offline.
    redirect: "manual",
  });
  if (res.type === "opaqueredirect") {
    throw new TermsApiError(401, AUTH_EXPIRED_TYPE, "session expired (redirected to sign in)");
  }
  if (!res.ok) throw await termsError(res);
  return (await res.json()) as TicketResult;
}

/**
 * The `POST /api/terms` reply: the runner's launch confirm (`terms.rs`
 * `launch` relays the runner `data`; `id` is guaranteed, dims are the
 * runner's).
 */
export interface LaunchResult {
  id: string;
  cols?: number;
  rows?: number;
  /**
   * FSR2: only ever `"fullscreen"` (classic is the absent value). Claude and
   * omp only, and for Claude never with `handoff_from`; the server and the
   * runner both refuse anything else.
   */
  renderer?: "fullscreen";
  /** It started, but its place could not be saved: it stands under its project. */
  group_not_saved?: true;
  /** Only for a launch with `way_from`. */
  way?: TermWayMade;
}

/** The `POST /api/terms` body (`terms.rs` `LaunchBody`). */
export interface LaunchBody {
  harness: string;
  cwd: string;
  /**
   * Source session id of a cross-harness handoff: the pane runs
   * `kb sessions handoff <id> --to <harness> --transplant --launch`.
   * Mutually exclusive with `resume_sid`.
   */
  handoff_from?: string;
  resume_sid?: string;
  cols?: number;
  rows?: number;
  /** FSR2: only ever `"fullscreen"` (classic is the absent value); Claude and omp only, for Claude never with `handoff_from`. */
  renderer?: "fullscreen";
  /** Only ever `false`: start without the operator's rules for new sessions. */
  rules?: false;
  /** The model a fresh session starts on; absent is the tool's own choice. */
  model?: string;
  /**
   * The id of the named group it starts in. Absent: where the session stands that it goes on from, else by its
   * project. Only for a daemon that has groups: an older one refuses the body.
   */
  group?: string;
  /** Only ever `true`: the session runs already, and the person asked for a second copy of it. */
  second_copy?: true;
  /**
   * The terminal this new one is started in place of, or as a copy of: it stands there in the list. Only for a daemon
   * that keeps the order (`order_fixed` on its rows): an older one refuses the body.
   */
  place_of?: string;
  /** How this page shows terminals; only for a runner that takes it (`terminal/liveLook.ts` adds both). */
  look?: Look;
  /** Only ever `true`: the tool stays on the theme it is set to. */
  own_theme?: true;
}

/**
 * Launch a terminal. Operator-intent only (call from a click handler):
 * same gate as `mintTicket` — same-origin, intent header, no token.
 * Non-2xx throws `TermsApiError` (400 = rejected body, 404 = terminal
 * disabled, 5xx = runner failure).
 */
export async function launchTerm(body: LaunchBody, signal?: AbortSignal): Promise<LaunchResult> {
  const res = await fetch(`${currentDaemonBase()}/api/terms`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify(body),
    signal,
  });
  if (!res.ok) throw await termsError(res);
  return (await res.json()) as LaunchResult;
}

/**
 * List all terminals (`{terms: [...]}` envelope unwrapped). A same-origin
 * GET carries no `Origin`, so the GET gate (`terminal/gate.rs`
 * `gate_read`) admits it on the intent header alone: without it the
 * list is refused 403 and no row ever reaches the panel.
 */
export async function listTerms(signal?: AbortSignal): Promise<TermRow[]> {
  const read = beginLookRead();
  const { terms, limit, fullscreenHarnesses, launchLook, moveIn, restartRev, fileDelete, clones } = await listTermsEnvelope(signal);
  publishLooks(read, launchLook, terms);
  setTermsLimit(limit);
  setFullscreenHarnesses(fullscreenHarnesses);
  setMoveIn(moveIn);
  setFileDelete(fileDelete);
  setRestartRev(restartRev);
  setClonesCount(clones);
  return terms;
}

/** The `[terminal] max_terms` facts the list route reports (absent on an older daemon). */
export type TermsLimit = { max: number; live: number };

function nonNegInt(v: unknown): v is number {
  return typeof v === "number" && Number.isInteger(v) && v >= 0;
}

const LOOKS: readonly Look[] = ["light", "dark"];
const GROUP_BY: readonly GroupBy[] = ["you", "command", "inherited"];
const BROWSER_USERS = ["idle", "agent", "person"] as const;
const LIVE_STATES: readonly LiveState[] = ["working", "stalled", "waiting", "cold", "finished", "presumed_ended"];

/**
 * Decode one wire row, or null when it is not a terminal row at all (no id).
 * Total: it never throws and never invents a value. A fact the runner did not
 * report stays `null`; a fact of the wrong type is read as not reported; a
 * `state` or `renderer` this build does not know is read as absent. A stale
 * row is a valid row (it is the only way the operator can remove it).
 */
export function decodeTermRow(raw: unknown): TermRow | null {
  if (!isRecord(raw)) return null;
  const id = str(raw.id);
  if (id === null || id === "") return null;
  const h = raw.session_hint;
  const hintSid = isRecord(h) ? str(h.session_id) : null;
  const hint: TermSessionHint | null =
    isRecord(h) && h.via === "cwd" && hintSid !== null && hintSid !== "" ? { session_id: hintSid, via: "cwd" } : null;
  const row: TermRow = {
    id,
    harness: str(raw.harness),
    cwd: str(raw.cwd),
    started_unix: num(raw.started_unix),
    resume_sid: str(raw.resume_sid),
    pane_pid: num(raw.pane_pid),
    cols: num(raw.cols),
    rows: num(raw.rows),
    bracket_paste_flag: raw.bracket_paste_flag === true,
    pane_dead: raw.pane_dead === true,
    exit_code: num(raw.exit_code),
    grid_owner: str(raw.grid_owner),
    conf_version: num(raw.conf_version) ?? 0,
    anchor_pid: num(raw.anchor_pid),
    stale: raw.stale === true,
    session_id: str(raw.session_id),
    state: oneOf(raw.state, LIVE_STATES),
    blocked: raw.blocked === true,
    session_hint: hint,
  };
  if (raw.renderer === "fullscreen") row.renderer = "fullscreen";
  // Light or dark, as the program was told, and whether it follows a change. Absent: it was told neither.
  const look = oneOf(raw.look, LOOKS);
  if (look !== null) row.look = look;
  if (raw.look_follows === true) row.look_follows = true;
  const ended = decodeEnded(raw.ended);
  if (ended !== null) row.ended = ended;
  const pausing = decodePausing(raw.pausing);
  if (pausing !== null) row.pausing = pausing;
  const memory = decodeMemoryFacts(raw.memory);
  if (memory !== null) row.memory = memory;
  // The daemon reports the flag on every row (false when not kept); an older daemon leaves it absent.
  if (typeof raw.keep_running === "boolean") row.keep_running = raw.keep_running;
  if (raw.unresponsive === true) row.unresponsive = true;
  // Label, pin and title stay ABSENT unless the runner reported them; a value
  // of the wrong type is read as not reported.
  if (raw.label === null || typeof raw.label === "string") row.label = raw.label;
  if (typeof raw.pinned === "boolean") row.pinned = raw.pinned;
  if (raw.title === null || typeof raw.title === "string") row.title = raw.title;
  // Which browser took the size last: absent when nobody named one (or an older daemon).
  const by = raw.grid_browser;
  const browser = isRecord(by) ? str(by.id) : null;
  if (isRecord(by) && browser !== null && typeof by.here === "boolean") row.grid_browser = { id: browser, here: by.here };
  // How many messages wait for it, or did not go: absent for none.
  if (nonNegInt(raw.when_done) && raw.when_done > 0) row.when_done = raw.when_done;
  // Who has the browser of its agent: absent while none is open.
  const browserUser = oneOf(raw.browser, BROWSER_USERS);
  if (browserUser !== null) row.browser = browserUser;
  // Whether it goes on by itself after a turn that failed, and how the last one did.
  const goOn = decodeGoOn(raw.go_on);
  if (goOn !== null) row.go_on = goOn;
  // The project of its folder: a copy counts to its main folder. Absent: the folder is all there is.
  const project = str(raw.project);
  if (project !== null && project !== "") row.project = project;
  // The name that project's board and prompt queue have.
  const slug = str(raw.project_slug);
  if (slug !== null && slug !== "") row.project_slug = slug;
  // Where its folder stands in git. Absent: nobody could say.
  const at = raw.place;
  const main = isRecord(at) ? at.main : undefined;
  if (isRecord(at) && (main === null || typeof main === "string")) {
    const place: NonNullable<TermRow["place"]> = { main };
    for (const k of ["root", "copy", "branch"] as const) {
      const v = str(at[k]);
      if (v !== null && v !== "") place[k] = v;
    }
    row.place = place;
  }
  // The open named group it stands in, who put it there and when (`terminal/groups/`): absent, its project.
  const group = str(raw.group);
  const groupName = str(raw.group_name);
  if (group !== null && group !== "" && groupName !== null && groupName !== "") {
    row.group = group;
    row.group_name = groupName;
    const groupBy = oneOf(raw.group_by, GROUP_BY);
    if (groupBy !== null) row.group_by = groupBy;
    const groupHarness = str(raw.group_harness);
    if (groupHarness !== null) row.group_harness = groupHarness;
    const groupAt = num(raw.group_at_unix);
    if (groupAt !== null) row.group_at_unix = groupAt;
    if (raw.group_alone === true) row.group_alone = true;
  }
  // Where it stands in the operator's own order (`terminal/order/`): absent from an older daemon.
  if (typeof raw.order_fixed === "boolean") {
    row.order_fixed = raw.order_fixed;
    if (nonNegInt(raw.order_id)) row.order_id = raw.order_id;
    const since = num(raw.order_since_unix);
    if (since !== null) row.order_since_unix = since;
    if (nonNegInt(raw.order_at)) row.order_at = raw.order_at;
    if (nonNegInt(raw.order_block)) row.order_block = raw.order_block;
  }
  // The session it came from, what came from it, and how many ways the conversation has.
  const origin = decodeWay(raw.origin);
  if (origin !== null) row.origin = origin;
  const ways = (Array.isArray(raw.ways) ? raw.ways : []).flatMap((w) => decodeWay(w) ?? []);
  if (ways.length > 0) row.ways = ways;
  if (nonNegInt(raw.way_count) && raw.way_count > 1) row.way_count = raw.way_count;
  // A first message that was given before it could start waits for a page (`split/useFirstPrompt.ts`).
  if (raw.first_message === true) row.first_message = true;
  return row;
}

// Rows the list left out (the daemon could not parse them, or this client could
// not): said once per change on the console, never a render error and never silent.
let reportedDropped = 0;
function reportDroppedRows(n: number): void {
  if (n === reportedDropped) return;
  reportedDropped = n;
  if (n > 0) console.warn(`kb: ${n} terminal row${n === 1 ? "" : "s"} could not be read and ${n === 1 ? "was" : "were"} left out of the list`);
}

const NO_HARNESS: readonly string[] = [];
/** What a runner means that lists `fullscreen` and does not say for whom: it takes it for Claude alone. */
const CLAUDE_ALONE: readonly string[] = ["claude"];

const strings = (v: unknown): v is string[] => Array.isArray(v) && v.every((x) => typeof x === "string");

/** `GET /api/terms` with the additive limit fields kept: `limit` is null unless BOTH are valid. */
export async function listTermsEnvelope(signal?: AbortSignal): Promise<{
  terms: TermRow[];
  limit: TermsLimit | null;
  fullscreenHarnesses: readonly string[];
  /** The runner takes a look at launch and later. */
  launchLook: boolean;
  /** An idle session that runs outside kb can be moved here. */
  moveIn: boolean;
  /** A file that was sent into a terminal can be deleted. */
  fileDelete: boolean;
  /** See `setRestartRev`. */
  restartRev: number | null | undefined;
  /** Rows left out: the daemon's own count plus the ones this client could not decode. */
  dropped: number;
  /** Repositories that are fetched for new projects, or ask to be looked at (`terminal/fromrepo/`). */
  clones: number;
}> {
  const res = await fetch(`${currentDaemonBase()}/api/terms`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (!res.ok) throw await termsError(res);
  const body = (await res.json()) as {
    terms?: unknown;
    dropped_rows?: unknown;
    max_terms?: unknown;
    live_count?: unknown;
    launch_renderers?: unknown;
    fullscreen_harnesses?: unknown;
    launch_look?: unknown;
    move_in?: unknown;
    file_delete?: unknown;
    restart_rev?: unknown;
    clones?: unknown;
  };
  const limit =
    nonNegInt(body.max_terms) && nonNegInt(body.live_count)
      ? { max: body.max_terms, live: body.live_count }
      : null;
  const restartRev = body.restart_rev === null || nonNegInt(body.restart_rev) ? body.restart_rev : undefined;
  // FSR2: without `launch_renderers` (an older runner or daemon, or a failed
  // probe) no harness can: the launcher then hides the full-screen choice.
  const canFullscreen = strings(body.launch_renderers) && body.launch_renderers.includes("fullscreen");
  const fullscreenHarnesses = !canFullscreen
    ? NO_HARNESS
    : strings(body.fullscreen_harnesses)
      ? body.fullscreen_harnesses
      : CLAUDE_ALONE;
  const { ok, dropped: clientDropped } = decodeRows(body.terms, decodeTermRow);
  const dropped = clientDropped + (nonNegInt(body.dropped_rows) ? body.dropped_rows : 0);
  reportDroppedRows(dropped);
  return { terms: ok, limit, fullscreenHarnesses, launchLook: body.launch_look === true, moveIn: body.move_in === true, restartRev, fileDelete: body.file_delete === true, dropped, clones: nonNegInt(body.clones) ? body.clones : 0 };
}

// The harnesses the runner can launch full screen ride beside the `["terms"]`
// query like the limit does (same publish-on-read pattern, no new SSE, no new
// query).
let fullscreenHarnesses = NO_HARNESS;
const fullscreenListeners = new Set<() => void>();

export function setFullscreenHarnesses(next: readonly string[]): void {
  const prev = fullscreenHarnesses;
  if (next.length === prev.length && next.every((h, i) => h === prev[i])) return;
  fullscreenHarnesses = next;
  fullscreenListeners.forEach((l) => l());
}
export function getFullscreenHarnesses(): readonly string[] {
  return fullscreenHarnesses;
}
export function subscribeFullscreenHarnesses(l: () => void): () => void {
  fullscreenListeners.add(l);
  return () => fullscreenListeners.delete(l);
}

// Whether "Move here" can be offered rides beside the `["terms"]` query as well.
let moveIn = false;
const moveInListeners = new Set<() => void>();

export function setMoveIn(next: boolean): void {
  if (next === moveIn) return;
  moveIn = next;
  moveInListeners.forEach((l) => l());
}
export function getMoveIn(): boolean {
  return moveIn;
}
export function subscribeMoveIn(l: () => void): () => void {
  moveInListeners.add(l);
  return () => moveInListeners.delete(l);
}

// So does whether a file that was sent into a terminal can be deleted.
let fileDelete = false;
const fileDeleteListeners = new Set<() => void>();

export function setFileDelete(next: boolean): void {
  if (next === fileDelete) return;
  fileDelete = next;
  fileDeleteListeners.forEach((l) => l());
}
export function getFileDelete(): boolean {
  return fileDelete;
}
export function subscribeFileDelete(l: () => void): () => void {
  fileDeleteListeners.add(l);
  return () => fileDeleteListeners.delete(l);
}

// The number of what the last restart of the machine closed (`terminal/restart/`): another one, and there is something
// else to read. Null: there is nothing. Undefined: this daemon knows no such thing, or no list was read yet.
let restartRev: number | null | undefined;
const restartRevListeners = new Set<() => void>();

export function setRestartRev(next: number | null | undefined): void {
  if (next === restartRev) return;
  restartRev = next;
  restartRevListeners.forEach((l) => l());
}
export function getRestartRev(): number | null | undefined {
  return restartRev;
}
export function subscribeRestartRev(l: () => void): () => void {
  restartRevListeners.add(l);
  return () => restartRevListeners.delete(l);
}

// The limit rides beside the `["terms"]` query (whose cache value stays a
// `TermRow[]`): the list read publishes it here, `useTermsLimit` subscribes.
let termsLimit: TermsLimit | null = null;
const limitListeners = new Set<() => void>();

export function setTermsLimit(next: TermsLimit | null): void {
  if (termsLimit?.max === next?.max && termsLimit?.live === next?.live) return;
  termsLimit = next;
  limitListeners.forEach((l) => l());
}
export function getTermsLimit(): TermsLimit | null {
  return termsLimit;
}
export function subscribeTermsLimit(l: () => void): () => void {
  limitListeners.add(l);
  return () => limitListeners.delete(l);
}

/**
 * Tell a running terminal whether it is shown light or dark: `PUT /api/terms/{id}/look`, same gate as `killTerm`. Its
 * program hears of a change once. Non-2xx throws `TermsApiError` (409: the runner is too old; 404: gone).
 */
export async function setTermLook(termId: string, look: Look): Promise<void> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/look`, {
    method: "PUT",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify({ look }),
  });
  if (!res.ok) throw await termsError(res);
}

/** Problem type of a reap-only removal whose holder answered: the terminal is alive, nothing was removed. */
export const TERMINAL_NOT_STALE_TYPE = "urn:kb:errors:terminal-not-stale";
/** Problem type of a reap-only removal against a runner too old to know the op (never falls back to a kill). */
export const TERMINAL_REAP_UNSUPPORTED_TYPE = "urn:kb:errors:terminal-reap-unsupported";

/** True when `e` is the typed "this terminal answered, it is alive" refusal of a reap-only removal. */
export function isNotStale(e: unknown): boolean {
  return e instanceof TermsApiError && e.type === TERMINAL_NOT_STALE_TYPE;
}

/** What a stale-row Remove tells the operator when the holder answered after all. */
export const NOT_STALE_MESSAGE = "This terminal answered, so it is alive. Nothing was removed.";

/**
 * End a terminal: `POST /api/terms/{id}/kill`. Operator-intent only (call from
 * a confirmed click): same gate as `mintTicket` (same-origin Origin, intent
 * header, no token), no body. A 200 is success even when the holder was
 * already gone (`exit_code: null`). Non-2xx throws `TermsApiError`. The caller
 * never marks the terminal ended itself: the exit frame and the `term.ended`
 * SSE do.
 *
 * `reapOnly` (BPH-A4) sends `?only=stale`: the runner removes the leftovers of
 * a stale row only when no holder answers, and refuses with the typed
 * `terminal-not-stale` 409 (see `isNotStale`) when one does. Use it for every
 * row listed as `stale`: that word means a holder did not answer the list's
 * short probe, which a slow live holder can also do. It is never a fall back to
 * a kill, also not against an old runner (a typed 409 instead).
 */
export async function killTerm(
  termId: string,
  signal?: AbortSignal,
  opts?: { reapOnly?: boolean },
): Promise<void> {
  const query = opts?.reapOnly ? "?only=stale" : "";
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/kill${query}`, {
    method: "POST",
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (!res.ok) throw await termsError(res);
}

/**
 * Save a terminal's label and/or pin: `PATCH /api/terms/{id}`, same gate as
 * `killTerm`. Answers what the runner now holds. Non-2xx throws
 * `TermsApiError` (409: the runner is too old to keep them; 404: gone); a reply
 * without both fields is a 502.
 */
export async function patchTerm(
  termId: string,
  patch: TermPrefsPatch,
): Promise<{ label: string | null; pinned: boolean; session_named?: boolean }> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}`, {
    method: "PATCH",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify(patch),
  });
  if (!res.ok) throw await termsError(res);
  const body = (await res.json().catch(() => null)) as { label?: unknown; pinned?: unknown; session_named?: unknown } | null;
  const label = body?.label;
  if ((label !== null && typeof label !== "string") || typeof body?.pinned !== "boolean") {
    throw new TermsApiError(502, null, "bad label and pin reply");
  }
  // Only when it was asked, and the terminal has a session.
  const named = typeof body.session_named === "boolean" ? { session_named: body.session_named } : {};
  return { label, pinned: body.pinned, ...named };
}

/**
 * A prompt on the screen of a terminal whose session reports that it asks: its own lines, from the question to
 * the last option, and the token that names them (`Prompt` in `crates/kb-server/src/terminal/ask.rs`). A key
 * that answers sends the token back, and goes only while the daemon still sees the same prompt.
 */
export interface TermPrompt {
  lines: string[];
  token: string;
  /** The program itself left out a part of what it asks about: the daemon takes only a refusal. */
  abridged: boolean;
}

/**
 * TERMUI: the pane's visible screen as plain text, `GET /api/terms/{id}/read`.
 * One runner call per request, no viewer slot, never cached (`no-store`).
 * The text is terminal bytes: the caller keeps it out of TanStack Query (the
 * peek card's module store holds it). `prompt` is there only when the daemon
 * found a whole one; `promptCut`: one that is not whole is on the screen.
 * Non-2xx throws `TermsApiError`; a reply without a string `text` is
 * a 502.
 */
export async function readTermScreen(
  termId: string,
  signal?: AbortSignal,
): Promise<{ text: string; truncated: boolean; prompt?: TermPrompt; promptCut?: true }> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/read`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    cache: "no-store",
    signal,
  });
  if (!res.ok) throw await termsError(res);
  const body = (await res.json().catch(() => null)) as {
    text?: unknown;
    truncated?: unknown;
    prompt?: { lines?: unknown; token?: unknown; abridged?: unknown } | null;
    prompt_cut?: unknown;
  } | null;
  if (typeof body?.text !== "string") throw new TermsApiError(502, null, "bad read reply");
  const { lines, token, abridged } = body.prompt ?? {};
  const known = typeof token === "string" && Array.isArray(lines) && lines.every((l) => typeof l === "string");
  return {
    text: body.text,
    truncated: body.truncated === true,
    ...(known ? { prompt: { lines: lines as string[], token: token as string, abridged: abridged === true } } : {}),
    ...(body.prompt_cut === true ? { promptCut: true as const } : {}),
  };
}

/**
 * The WebSocket URL for a panel. `ws:`/`wss:` is derived from
 * `currentDaemonBase()` (or `location` for a same-origin daemon);
 * `from` is the resume offset, included only when `from > 0`; `epoch`
 * (the tap stream epoch `from` belongs to) and `mseq` (newest marker
 * sequence applied, only when > 0) ride along with it and are dropped
 * without it. `profile` is a phone's request for the shorter history; it goes
 * on a resume too, which may still end in a full join. A desktop leaves it out,
 * and a daemon that does not know it ignores it. So it is with `deflate`: this
 * browser reads compressed frames (see `terminal/inflate.ts`), and with
 * `history`: a full join sends at most this many lines (left out: all of them).
 * `run` is a small terminal of this one (`api/termRuns.ts`): the same socket, below its own path.
 * Same-origin daemons only (the server demands exact Origin equality).
 */
export function wsUrl(
  termId: string,
  ticket: string,
  from?: number,
  epoch?: string,
  mseq?: number,
  profile?: "phone",
  deflate = false,
  history?: number,
  run?: string,
): string {
  const base = currentDaemonBase();
  let scheme: string;
  let host: string;
  if (base !== "") {
    const u = new URL(base);
    scheme = u.protocol === "https:" ? "wss" : "ws";
    host = u.host;
  } else if (typeof location !== "undefined") {
    scheme = location.protocol === "https:" ? "wss" : "ws";
    host = location.host;
  } else {
    // Node/vitest only: there is no page origin to derive the scheme or
    // host from. The host is inert (no real socket is opened here).
    scheme = "ws";
    host = "localhost";
  }
  const q = new URLSearchParams();
  q.set("ticket", ticket);
  if (from !== undefined && from > 0) {
    q.set("from", String(from));
    // The resume coordinates travel together: an epoch (and the marker
    // sequence applied under it) means nothing without an offset.
    if (epoch !== undefined && epoch !== "") q.set("epoch", epoch);
    if (mseq !== undefined && Number.isSafeInteger(mseq) && mseq > 0) q.set("mseq", String(mseq));
  }
  if (profile !== undefined) q.set("profile", profile);
  if (history !== undefined) q.set("history", String(history));
  if (deflate) q.set("deflate", "1");
  return `${scheme}://${host}/api/terms/${encodeURIComponent(termId)}${run === undefined ? "" : `/runs/${encodeURIComponent(run)}`}/ws?${q.toString()}`;
}
