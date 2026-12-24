// GSPA1 — the Guests board's wire. Hand-written types mirroring the Serialize
// structs in `crates/kb-server/src/routes/guest_api.rs` (the daemon exports
// only `GuestIdentity`, which `generated/` already holds), so this file is the
// one place the operator wire's shapes live. Times are unix seconds.
//
// Reads ride the plain bearer/loopback admission and answer an EMPTY 404 when
// `[guest]` is off: that is a VALUE here (`{kind: "off"}`), never a throw.
// The log read and both mutations carry the guest intent header: the server
// returns a guest's query text only to a request that carries it, and a resume
// is refused without it. The browser adds the exact `Origin` itself; this file
// never sets one. A refusal throws `GuestApiError` carrying the problem+json
// `type` and `detail` so the board can caption it.

import { currentDaemonBase } from "./base";

/** The literals the guest gate checks (`routes/guest_gate.rs`). */
export const GUEST_INTENT_HEADER = "X-Kb-Intent";
export const GUEST_INTENT_VALUE = "guest";

/** Who paused, when, why. `by` is a username or `daemon`; `why` is a machine word. */
export interface GuestPauseMark {
  at: number;
  by: string;
  via: string;
  why: string;
}

export type GuestGrantState = "live" | "expired" | "revoked" | "not-yet";

export interface GuestKbs {
  granted: string[];
  effective: string[];
  blocked: string[];
}

export interface GuestStats24h {
  calls: number;
  reads: number;
  searches: number;
  lists: number;
  refusals: number;
  throttled: number;
  bytes_out: number;
  distinct_docs: number;
}

export interface GuestCap {
  cap: number;
  used: number;
}

export interface GuestNet {
  net: string;
  first_at: number;
  last_at: number;
}

/** One key, as the overview lists it. */
export interface GuestGrant {
  id: string;
  label: string;
  created: number;
  expires: number;
  state: GuestGrantState;
  /** This key's OWN pause mark. */
  paused: GuestPauseMark | null;
  /** Paused by any means (its own mark, the global one, an unreadable ledger): this drives the chip and the button. */
  effective_paused: boolean;
  drop: boolean;
  /** May follow the operator's sessions in progress (GSESS). Absent on an older daemon: read as false. */
  sessions?: boolean;
  kbs: GuestKbs;
  last_call_at: number | null;
  stats24h: GuestStats24h;
  /** The meters read THIS, not `stats24h`: after a resume the two differ on purpose. */
  budget: { bytes: GuestCap; docs: GuestCap };
  networks: GuestNet[];
  pending_drops: number;
}

export interface GuestBlocked {
  kb: string;
  why: string;
}

/** The tier's own switch for sessions: `projects` are the names a guest sees (never paths). Absent on an older daemon. */
export interface GuestSessionsTier {
  enabled: boolean;
  projects: string[];
}

/** `GET /api/guest` when the tier is mounted. */
export interface GuestOverview {
  state: "mounted";
  problems: string[];
  hostname: string | null;
  ceiling: string[];
  blocked: GuestBlocked[];
  drops: { enabled: boolean; why_not: string | null };
  sessions?: GuestSessionsTier;
  store: { ok: boolean; why: string | null };
  paused_all: GuestPauseMark | null;
  /** Every key reads as paused and no mark says why: show this text. */
  ledger_unreadable: string | null;
  pending_drops: number;
  head_seq: { acts: number | null; access: number | null };
  log_floor_at: number | null;
  preauth: { failures: number; throttled: number; dead_presentations: number; since: number };
  edge_warning: boolean;
  budget_built: boolean;
  grants: GuestGrant[];
}

/** `GET /api/guest` when `[guest]` is enabled but was refused at boot: nothing else is on the wire. */
export interface GuestUnmounted {
  state: "unmounted";
  problems: string[];
}

export type GuestOverviewData = GuestOverview | GuestUnmounted;

/** One row of the access log (`kind=access`). `q` is the ONLY guest-written string on this wire. */
export interface GuestAccessRow {
  seq: number;
  at: number;
  grant: string;
  verb: string;
  net: string;
  bytes_out: number;
  status: number;
  kb?: string;
  doc?: string;
  rel?: string;
  rev?: string;
  offset?: number;
  limit?: number;
  doc_bytes?: number;
  /** Guest-written. Absent when the server withheld it or when the query probed withheld text. */
  q?: string;
  q_len?: number;
  hits?: number;
  hit_ids?: string[];
  code?: string;
}

/** One row of the acts ledger (`kind=acts`). Holds no guest-written text. */
export interface GuestActRow {
  seq: number;
  at: number;
  kind: string;
  by: string;
  via: string;
  grant?: string;
  drop?: string;
  why?: string;
  reason?: string;
  kb?: string;
  rel?: string;
  id?: string;
  sha256?: string;
  bytes?: number;
  label?: string;
  kbs?: string[];
  drop_flag?: boolean;
  expires?: number;
  refused?: string[];
}

export interface GuestAccessPage {
  kind: "access";
  rows: GuestAccessRow[];
  next_cursor: number | null;
  head_seq: number;
  log_floor_at: number | null;
  text_included: boolean;
}

export interface GuestActsPage {
  kind: "acts";
  rows: GuestActRow[];
  next_cursor: number | null;
  head_seq: number;
}

export type GuestLogPage = GuestAccessPage | GuestActsPage;

/** The 200 body of pause and resume: `changed: false` means it was already so. */
export interface GuestSwitchResult {
  changed: boolean;
  grant: string;
  seq: number | null;
}

/** A read's outcome: data, "the tier is off" (bodiless 404), or a refusal. */
export type GuestRead<T> =
  | { kind: "ok"; data: T }
  | { kind: "off" }
  | { kind: "denied"; status: number };

export class GuestApiError extends Error {
  readonly status: number;
  /** The problem+json `type` (`urn:kb:errors:guest-...`) or null. */
  readonly type: string | null;
  constructor(status: number, type: string | null, message: string) {
    super(message);
    this.name = "GuestApiError";
    this.status = status;
    this.type = type;
  }
}

async function opError(res: Response): Promise<GuestApiError> {
  let type: string | null = null;
  let message = `${res.status} ${res.statusText}`;
  try {
    const p = (await res.json()) as { type?: string; title?: string; detail?: string };
    if (typeof p.type === "string") type = p.type;
    if (typeof p.detail === "string" && p.detail) message = p.detail;
    else if (typeof p.title === "string") message = p.title;
  } catch {
    // A bodiless 404 (tier off) or an unparseable body: the status line is the message.
  }
  return new GuestApiError(res.status, type, message);
}

async function readJson<T>(path: string, headers: Record<string, string>, signal?: AbortSignal): Promise<GuestRead<T>> {
  const res = await fetch(`${currentDaemonBase()}${path}`, { headers: { Accept: "application/json", ...headers }, signal });
  if (res.status === 404) return { kind: "off" };
  if (res.status === 401 || res.status === 403) return { kind: "denied", status: res.status };
  if (!res.ok) throw await opError(res);
  return { kind: "ok", data: (await res.json()) as T };
}

/** `GET /api/guest`: the board's one read. No intent header: the overview holds no guest-written text. */
export function fetchGuestOverview(signal?: AbortSignal): Promise<GuestRead<GuestOverviewData>> {
  return readJson<GuestOverviewData>("/api/guest", {}, signal);
}

export interface GuestLogParams {
  kind: "access" | "acts";
  grant?: string;
  verb?: string;
  status?: string;
  cursor?: number;
  limit?: number;
}

/**
 * `GET /api/guest/log`. Sent WITH the intent header: without it the server leaves the guest's query text out of
 * every row. `kb` and `doc` are not offered by the board, so they are not here.
 */
export function fetchGuestLog(p: GuestLogParams, signal?: AbortSignal): Promise<GuestRead<GuestLogPage>> {
  const q = new URLSearchParams();
  q.set("kind", p.kind);
  if (p.grant) q.set("grant", p.grant);
  if (p.verb) q.set("verb", p.verb);
  if (p.status) q.set("status", p.status);
  if (p.cursor !== undefined) q.set("cursor", String(p.cursor));
  q.set("limit", String(p.limit ?? 50));
  return readJson<GuestLogPage>(`/api/guest/log?${q.toString()}`, { [GUEST_INTENT_HEADER]: GUEST_INTENT_VALUE }, signal);
}

/**
 * Pause and resume both send the intent header: resume REQUIRES it, and a pause uses it only so the act is
 * recorded as coming from the board (`via: spa`) rather than from a script. `grant` absent is every key.
 */
async function switchPost(path: string, grant?: string): Promise<GuestSwitchResult> {
  const res = await fetch(`${currentDaemonBase()}${path}`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [GUEST_INTENT_HEADER]: GUEST_INTENT_VALUE,
    },
    body: JSON.stringify(grant === undefined ? {} : { grant }),
  });
  if (!res.ok) throw await opError(res);
  return (await res.json()) as GuestSwitchResult;
}

export const pauseGuest = (grant?: string) => switchPost("/api/guest/pause", grant);
export const resumeGuest = (grant?: string) => switchPost("/api/guest/resume", grant);

// ---- GSPA2: the drops ----------------------------------------------------------------------------------------
//
// A drop is Markdown an outside agent filed. Its title, note, tags and body are guest-written: the daemon returns
// them only to a request that carries the intent header, so every drop read here sends it, and the text is ABSENT
// from an answer that did not get it. The three decisions (promote, reject, restore) send it too. Ids are `d-` and
// eight lowercase hex characters; the board checks that shape before an id goes into a path.

export type GuestDropState = "pending" | "promoted" | "rejected" | "withdrawn";
export type GuestDropGrantState = "live" | "expired" | "revoked" | "not-yet" | "unknown";

export interface GuestDropDecided {
  at: number;
  /** A username, or the key's id for a drop the agent withdrew. */
  by: string;
  /** `spa`, `api`, `guest` or `daemon`. */
  via: string;
  /** The operator's own words on a reject (the agent can read them). */
  reason?: string;
}

export interface GuestDropPromoted {
  kb: string | null;
  rel: string | null;
  id: string | null;
}

/** One drop as the daemon lists it. `title`, `note` and `tags` are guest-written and gated. */
export interface GuestDrop {
  id: string;
  grant: string;
  grant_label: string;
  state: GuestDropState;
  created: number;
  bytes: number;
  sha256: string;
  decided: GuestDropDecided | null;
  promoted: GuestDropPromoted | null;
  /** A reject that did not come from this page: the daemon marks it so a gated Restore is offered. */
  rejected_via_api: boolean;
  grant_state: GuestDropGrantState;
  title?: string;
  note?: string;
  tags?: string[];
}

export interface GuestDropsPage {
  drops: GuestDrop[];
  next_cursor: string | null;
  head_seq: number;
  /** False when the daemon left the guest-written text out of this answer. */
  text_included: boolean;
}

/** A corpus the daemon will let a drop be promoted into, and who else can already read that corpus. */
export interface GuestPromoteTarget {
  kb: string;
  capture_dir: string;
  /** `reader` and/or `guest`: promoting here republishes the text to the links of those boundaries. */
  readable_by: string[];
}

export interface GuestUnfinishedPromote {
  kb: string;
  rel: string;
}

export interface GuestDropDetail extends GuestDrop {
  /** The stored Markdown, verbatim. Absent when withheld, and for a promoted drop (its body was deleted). */
  body?: string;
  promote_targets: GuestPromoteTarget[];
  unfinished_promote?: GuestUnfinishedPromote;
  text_included: boolean;
}

export interface GuestDecisionResult {
  id: string;
  state: GuestDropState;
  seq: number;
}

export interface GuestPromoteResult {
  kb: string;
  rel: string;
  id: string;
}

/** The problem+json `type`s the board tells apart (the rest are shown by their `detail`). */
export const DROP_BODY_CHANGED_TYPE = "urn:kb:errors:drop-body-changed";

export const GUEST_DROP_ID = /^d-[0-9a-f]{8}$/;
export const isGuestDropId = (s: string): boolean => GUEST_DROP_ID.test(s);

export interface GuestDropsParams {
  state?: GuestDropState;
  cursor?: string;
  limit?: number;
}

/** `GET /api/guest/drops`, newest first. With the intent header, so the text comes back. */
export function fetchGuestDrops(p: GuestDropsParams, signal?: AbortSignal): Promise<GuestRead<GuestDropsPage>> {
  const q = new URLSearchParams();
  if (p.state) q.set("state", p.state);
  if (p.cursor) q.set("cursor", p.cursor);
  q.set("limit", String(p.limit ?? 50));
  return readJson<GuestDropsPage>(`/api/guest/drops?${q.toString()}`, { [GUEST_INTENT_HEADER]: GUEST_INTENT_VALUE }, signal);
}

/** `GET /api/guest/drops/{id}`: the record, the body and the targets, all from one answer. */
export function fetchGuestDrop(id: string, signal?: AbortSignal): Promise<GuestRead<GuestDropDetail>> {
  if (!isGuestDropId(id)) return Promise.resolve({ kind: "off" });
  return readJson<GuestDropDetail>(`/api/guest/drops/${id}`, { [GUEST_INTENT_HEADER]: GUEST_INTENT_VALUE }, signal);
}

async function dropPost<T>(id: string, verb: "promote" | "reject" | "restore", body?: unknown): Promise<T> {
  if (!isGuestDropId(id)) throw new GuestApiError(404, null, "That is not a drop id.");
  const res = await fetch(`${currentDaemonBase()}/api/guest/drops/${id}/${verb}`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [GUEST_INTENT_HEADER]: GUEST_INTENT_VALUE,
    },
    body: JSON.stringify(body ?? {}),
  });
  if (!res.ok) throw await opError(res);
  return (await res.json()) as T;
}

/** Narrowing: the reason (one line, optional) is shown to the agent. */
export const rejectGuestDrop = (id: string, reason?: string) =>
  dropPost<GuestDecisionResult>(id, "reject", reason ? { reason } : {});

/** Widening: a rejected drop is pending again. */
export const restoreGuestDrop = (id: string) => dropPost<GuestDecisionResult>(id, "restore");

/** Widening: writes the text whose `sha256` the operator was shown into the corpus `kb`. */
export const promoteGuestDrop = (id: string, req: { kb: string; sha256: string; tags?: string[] }) =>
  dropPost<GuestPromoteResult>(id, "promote", req.tags && req.tags.length > 0 ? req : { kb: req.kb, sha256: req.sha256 });
