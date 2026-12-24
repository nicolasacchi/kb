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
//     ~30 s TTL) and the list envelope `{terms: [...]}` whose items are
//     `SessionInfo` plus the T13-enriched `session_id`/`state`/
//     `blocked` fields.
//
// Terminal BYTES never enter TanStack Query; this module only mints
// tickets and lists rows. The per-panel WebSocket lives in
// `terminal/session.ts` and is deliberately NOT routed through
// `api/sse.ts` or the SharedWorker (invariant #24 carve-out).

import { currentDaemonBase } from "./base";
import type { LiveState } from "./generated/LiveState";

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
 * One `GET /api/terms` row. There is no ts-rs-generated type for the
 * list (`TermsList` is private server-side), so this is copied from the
 * `SessionInfo` struct (`crates/kb-server/src/terminal/wire.rs`) plus
 * the three fields T13 enriches each item with (`routes/terms.rs`
 * `enrich_terms`): `session_id` (bound session, if any), the derived
 * `state`, and `blocked`.
 */
export interface TermRow {
  id: string;
  harness: string;
  cwd: string;
  started_unix: number;
  resume_sid: string | null;
  pane_pid: number;
  cols: number;
  rows: number;
  bracket_paste_flag: boolean;
  pane_dead: boolean;
  exit_code: number | null;
  grid_owner: string | null;
  conf_version: number;
  anchor_pid: number | null;
  stale: boolean;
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
}

/** The `PATCH /api/terms/{id}` body: only the fields to change; a null label clears it. */
export interface TermPrefsPatch {
  label?: string | null;
  pinned?: boolean;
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
  const { terms, limit, fullscreenHarnesses } = await listTermsEnvelope(signal);
  setTermsLimit(limit);
  setFullscreenHarnesses(fullscreenHarnesses);
  return terms;
}

/** The `[terminal] max_terms` facts the list route reports (absent on an older daemon). */
export type TermsLimit = { max: number; live: number };

function nonNegInt(v: unknown): v is number {
  return typeof v === "number" && Number.isInteger(v) && v >= 0;
}

const NO_HARNESS: readonly string[] = [];
/** What a runner means that lists `fullscreen` and does not say for whom: it takes it for Claude alone. */
const CLAUDE_ALONE: readonly string[] = ["claude"];

const strings = (v: unknown): v is string[] => Array.isArray(v) && v.every((x) => typeof x === "string");

/** `GET /api/terms` with the additive limit fields kept: `limit` is null unless BOTH are valid. */
export async function listTermsEnvelope(
  signal?: AbortSignal,
): Promise<{ terms: TermRow[]; limit: TermsLimit | null; fullscreenHarnesses: readonly string[] }> {
  const res = await fetch(`${currentDaemonBase()}/api/terms`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (!res.ok) throw await termsError(res);
  const body = (await res.json()) as {
    terms?: TermRow[];
    max_terms?: unknown;
    live_count?: unknown;
    launch_renderers?: unknown;
    fullscreen_harnesses?: unknown;
  };
  const limit =
    nonNegInt(body.max_terms) && nonNegInt(body.live_count)
      ? { max: body.max_terms, live: body.live_count }
      : null;
  // FSR2: without `launch_renderers` (an older runner or daemon, or a failed
  // probe) no harness can: the launcher then hides the full-screen choice.
  const canFullscreen = strings(body.launch_renderers) && body.launch_renderers.includes("fullscreen");
  const fullscreenHarnesses = !canFullscreen
    ? NO_HARNESS
    : strings(body.fullscreen_harnesses)
      ? body.fullscreen_harnesses
      : CLAUDE_ALONE;
  return { terms: (body.terms ?? []).map(normalizeTermRow), limit, fullscreenHarnesses };
}

// The runner facts a stale row sends as explicit nulls (see normalizeTermRow).
const TERM_STRING_FACTS = ["harness", "cwd"] as const;
const TERM_NUMBER_FACTS = ["started_unix", "pane_pid", "cols", "rows"] as const;

/**
 * Fill in the runner facts of a STALE row. A session whose socket is still on
 * disk but whose holder no longer answers (an OOM-killed holder, say) is listed
 * as `{id, stale: true}` with every fact an explicit `null` (the `SessionInfo`
 * stale golden in `crates/kb-server/src/terminal/wire.rs`). `TermRow` types those
 * facts as plain strings and numbers, so the list read is the one place that
 * makes the type true: `""` for a string fact, `0` for a number fact. A row
 * without nulls comes back unchanged. Without this, one stale row's `cwd: null`
 * reached `cwd.split("/")` in the app-wide notifier and blanked every page.
 */
export function normalizeTermRow(row: TermRow): TermRow {
  const raw = row as unknown as Record<string, unknown>;
  const hasNull = [...TERM_STRING_FACTS, ...TERM_NUMBER_FACTS].some((k) => raw[k] === null);
  if (!hasNull) return row;
  const out = { ...row };
  for (const k of TERM_STRING_FACTS) if (raw[k] === null) out[k] = "";
  for (const k of TERM_NUMBER_FACTS) if (raw[k] === null) out[k] = 0;
  return out;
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
export async function patchTerm(termId: string, patch: TermPrefsPatch): Promise<{ label: string | null; pinned: boolean }> {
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
  const body = (await res.json().catch(() => null)) as { label?: unknown; pinned?: unknown } | null;
  const label = body?.label;
  if ((label !== null && typeof label !== "string") || typeof body?.pinned !== "boolean") {
    throw new TermsApiError(502, null, "bad label and pin reply");
  }
  return { label, pinned: body.pinned };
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
  return `${scheme}://${host}/api/terms/${encodeURIComponent(termId)}/ws?${q.toString()}`;
}
