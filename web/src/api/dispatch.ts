// DISP14 — the Dispatch board's wire. Hand-written types mirroring
// `crates/kb-server/src/routes/dispatch_api.rs` (the read routes) and
// `routes/dispatch_ops.rs` (the operator-only mutations); neither is
// ts-exported, so this file is the one place the shapes live.
//
// Reads ride the plain bearer/loopback admission and answer an EMPTY 404 when
// `[dispatch]` is off: that is a VALUE here (`{kind: "off"}`), never a throw.
// Mutations carry the terminal-tier intent header (the literals are the ones
// `api/terms.ts` exports, pinned against `terminal/gate.rs`); the browser adds
// the exact `Origin` itself. A refusal throws `DispatchApiError` carrying the
// server's problem+json `code` and detail so the board can caption it.

import { currentDaemonBase } from "./base";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

export type DispatchKind =
  | "start"
  | "send"
  | "answer"
  | "ask"
  | "stop"
  | "resume"
  | "reply"
  | "interrupt"
  | "rule"
  | "policy";

/** `operator` or `claimed`. There is never a `verified`. */
export type ActorLabel = "operator" | "claimed";

export interface DispatchActor {
  label: ActorLabel;
  kind: "operator" | "session" | "unknown";
  id: string;
  harness: string;
  strength: string;
}

export interface DispatchTarget {
  session_id?: string;
  term_id?: string;
  harness: string;
  cwd_basename: string;
}

export interface DispatchBody {
  scrubbed: string;
  sha256: string;
  len: number;
}

/** An `answer` act's subject: the tool, its scrubbed arguments, the question. */
export interface DispatchAnswers {
  tool: string;
  args_sha: string;
  args_scrubbed: string;
  question?: string;
}

/** One act of `GET /api/dispatch` (the stored row plus its derived fields). */
export interface DispatchAct {
  seq: number;
  id: string;
  at: number;
  /** BOARDCOLS: unix second the derived `state` was reached (the daemon's own derivation); absent on an older daemon. */
  state_at?: number;
  kind: DispatchKind;
  actor: DispatchActor;
  to?: DispatchTarget;
  parent: string | null;
  depth: number;
  root: string;
  body?: DispatchBody;
  answers?: DispatchAnswers;
  consent: string;
  /** Derived, never stored: `pending-operator|queued|delivered|seen|replied|refused:<why>|expired|cancelled|ended`. */
  state: string;
  unconfirmed: boolean;
  /** The daemon-rendered one line. */
  text: string;
  /**
   * DISP31: only on a `pending-operator` act, the unix second its 5-minute
   * consent window closes. The derived state turns `expired` only when the
   * daemon's expiry loop writes the row, so the client treats
   * `now >= expires_at` as expired locally.
   */
  expires_at?: number;
  /** DISP31: set when the operator edited the text before approving it. */
  edited?: { at: number; body: DispatchBody };
  /**
   * DISP32: only on a `pending-operator` `resume` act, what loading that session costs: the transcript size when
   * the daemon knows it (absent otherwise) and the number of segments. Surfaced, never scored; no dollar figure.
   */
  resume_cost?: DispatchResumeCost;
  /**
   * DISPFIX2: only on a `pending-operator` act, one plain paragraph about what approving does beyond the text
   * (lifts a stop, starts a second copy, runs a fork that costs tokens). Derived at read time, never stored.
   */
  consent_note?: string;
  /**
   * Only on a `pending-operator` `start` or permission request, and only when this read passed the daemon's terminal
   * gate: the full directory the session would start in, or works in. The target's `cwd_basename` is the folder name
   * alone.
   */
  cwd?: string;
  /**
   * PERMCARD: only on a `pending-operator` permission request, by the same gate: the whole argument, of which
   * `answers.args_scrubbed` has the start or a summary.
   */
  shown_text?: string;
  /** PERMCARD: `shown_text` is not all of it: the hook that sent it cut it, or never had more. */
  shown_cut?: true;
  /**
   * Only on a `pending-operator` act: the secrets scrub changed its text, so what is shown is not all of what would
   * run or be sent. The daemon answers 409 `text-redacted` to an allow, or to an approve without an edited text.
   */
  text_redacted?: true;
  /**
   * Only on a `pending-operator` permission request of a file tool: its input names more than one place, or not the
   * one its harness reads. No standing rule covers it.
   */
  target_unclear?: true;
  /** ASKTODO: only on a `pending-operator` permission request made by a subagent: its name. */
  asked_by?: string;
  /**
   * DISP41: set on a question row (an `ask` recorded by the Claude ask hook): the recorded questions and their
   * option labels. The operator answers by tapping one label per question.
   */
  question?: DispatchQuestion;
  /** DISP43: set when a standing rule, not a live tap, decided this act: which rule and what it decided. */
  decided_by_rule?: { rule_id: string; decision: "allow" | "deny" };
  /** DRAFTQ: only on a queued act the daemon is holding back: `held:operator-typing`. */
  hold_reason?: string;
}

/** DISP41: one recorded question of a Claude `AskUserQuestion`. */
export interface DispatchQuestionShape {
  header: string;
  question: string;
  options: string[];
}

/** DISP41: the `question` field of an `ask` act the ask hook recorded. */
export interface DispatchQuestion {
  questions: DispatchQuestionShape[];
}

export interface DispatchResumeCost {
  bytes?: number;
  segments: number;
}

export interface DispatchList {
  items: DispatchAct[];
  next_cursor: number | null;
}

export interface DispatchPolicy {
  paused: boolean;
  hands_off: string[];
}

/** A read's outcome: data, "dispatch is off" (bodiless 404), or a refusal. */
export type DispatchRead<T> =
  | { kind: "ok"; data: T }
  | { kind: "off" }
  | { kind: "denied"; status: number };

export class DispatchApiError extends Error {
  readonly status: number;
  /** problem+json `code` (`dispatch-not-pending`, …) or null. */
  readonly code: string | null;
  constructor(status: number, code: string | null, message: string) {
    super(message);
    this.name = "DispatchApiError";
    this.status = status;
    this.code = code;
  }
}

/**
 * What a refused answer says of its card. `answered`: nothing is asked any more. `closed`: this card can answer no
 * more, but the question may stand in the terminal (its hook left, the time was up). `unseen`: kb found no question
 * on the screen, which a view over it does too.
 */
type CardGone = "answered" | "closed" | "unseen";

const CLOSED_CODES: ReadonlySet<string> = new Set(["already-answered", "dispatch-not-pending"]);

/** Null for a refusal that leaves the card as it is: `stale-block` and `stale-dialog` refuse a CHANGED question too. */
export function cardGone(e: unknown): CardGone | null {
  if (!(e instanceof DispatchApiError) || e.status !== 409 || e.code === null) return null;
  if (CLOSED_CODES.has(e.code)) return "closed";
  if (e.code !== "stale-block" && e.code !== "stale-dialog") return null;
  if (/no longer blocked/.test(e.message)) return "answered";
  if (/shows no question/.test(e.message)) return "unseen";
  return /answered or closed|answered, expired or replaced/.test(e.message) ? "closed" : null;
}

/** Said to a press on a question that changed before it arrived. */
export const CHANGED_COPY = "The question changed. Nothing was sent. Check it and answer again.";

/** The daemon refused an answer because another question stands there now: nothing was sent. */
export function questionChanged(e: unknown): boolean {
  if (!(e instanceof DispatchApiError) || (e.code !== "stale-block" && e.code !== "stale-dialog")) return false;
  return cardGone(e) === null && /changed/.test(e.message);
}

async function readJson<T>(path: string, signal?: AbortSignal): Promise<DispatchRead<T>> {
  const base = currentDaemonBase();
  const headers: Record<string, string> = { Accept: "application/json" };
  // The intent header lets the daemon add the operator-only fields. Another daemon's origin gets a plain read: a
  // custom header would need a CORS preflight that the read-only `/api` surface does not grant.
  if (base === "") headers[TERMINAL_INTENT_HEADER] = TERMINAL_INTENT_VALUE;
  const res = await fetch(`${base}${path}`, { headers, signal });
  if (res.status === 404) return { kind: "off" };
  if (res.status === 401 || res.status === 403) return { kind: "denied", status: res.status };
  if (!res.ok) throw await opError(res);
  return { kind: "ok", data: (await res.json()) as T };
}

/** `GET /api/dispatch` newest first. `state` is the server's csv filter. */
export function fetchDispatchList(
  opts: { state?: string; limit?: number; session?: string; root?: string } = {},
  signal?: AbortSignal,
): Promise<DispatchRead<DispatchList>> {
  const q = new URLSearchParams();
  if (opts.state) q.set("state", opts.state);
  if (opts.session) q.set("session", opts.session);
  if (opts.root) q.set("root", opts.root);
  q.set("limit", String(opts.limit ?? 200));
  return readJson<DispatchList>(`/api/dispatch?${q.toString()}`, signal);
}

/** `GET /api/dispatch/policy`: the global pause flag and the hands-off sessions. */
export function fetchDispatchPolicy(signal?: AbortSignal): Promise<DispatchRead<DispatchPolicy>> {
  return readJson<DispatchPolicy>("/api/dispatch/policy", signal);
}

const ERROR_URN = "urn:kb:errors:";

async function opError(res: Response): Promise<DispatchApiError> {
  let code: string | null = null;
  let message = `${res.status} ${res.statusText}`;
  try {
    const p = (await res.json()) as { code?: string; type?: string; title?: string; detail?: string };
    // Some operator routes name the refusal only in `type`.
    if (typeof p.code === "string") code = p.code;
    else if (typeof p.type === "string" && p.type.startsWith(ERROR_URN)) code = p.type.slice(ERROR_URN.length);
    if (typeof p.detail === "string" && p.detail) message = p.detail;
    else if (typeof p.title === "string") message = p.title;
  } catch {
    // A bodiless 404 (tier off) or an unparseable body: the status line is the message.
  }
  return new DispatchApiError(res.status, code, message);
}

/** The 200 body of every operator mutation: the rows appended (empty for a no-op). */
export interface DispatchOpResult {
  ids: string[];
  state?: string;
}

async function operatorPost<T = DispatchOpResult>(path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {
    Accept: "application/json",
    [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
  };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const res = await fetch(`${currentDaemonBase()}${path}`, {
    method: "POST",
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!res.ok) throw await opError(res);
  return (await res.json()) as T;
}

const act = (id: string, verb: string) => `/api/dispatch/${encodeURIComponent(id)}/${verb}`;

/**
 * Approve releases the act (DISP31). With `text` the operator edits it first:
 * that text is what is delivered, and the row records the edit. A pending act
 * whose raw text is gone (a daemon restart) answers 409 `text-lost`.
 */
export const approveAct = (id: string, text?: string) =>
  operatorPost(act(id, "approve"), text === undefined ? undefined : { text });
export const denyAct = (id: string) => operatorPost(act(id, "deny"));
/**
 * BPH-S3: an operator `send` (`POST /api/dispatch {kind:"send", to, text}`), the same call `kb dispatch send` makes.
 * "Resume and send" uses it once the paused target is live again; the operator is free for any session.
 */
export const sendAct = (to: string, text: string) => operatorPost("/api/dispatch", { kind: "send", to, text });
/**
 * DISP42: decide a Claude permission request (or an agent's proposal on it). Compare-and-set on the tool and the
 * argument hash the card showed: a request that changed or was answered natively is 409 `stale-block`. `message` goes
 * with a deny only and reaches the model.
 */
export const decidePerm = (id: string, decision: "allow" | "deny", tool: string, argsSha: string, message?: string) =>
  operatorPost(act(id, "perm-decision"), {
    decision,
    tool,
    args_sha: argsSha,
    ...(decision === "deny" && message ? { message } : {}),
  });
export const stopChain = (root: string) => operatorPost(act(root, "stop-chain"));
export const setPaused = (paused: boolean) =>
  operatorPost(paused ? "/api/dispatch/pause" : "/api/dispatch/resume");
export const setHandsOff = (sessionId: string, on: boolean) =>
  operatorPost("/api/dispatch/hands-off", { session_id: sessionId, on });

/**
 * DISP41: the operator's tap on an option (one label per question, in order). The tap is the operator
 * answering their own session, so it is free; the daemon refuses a stale question (409 `stale-block`) and a
 * label that was not offered (400 `option-not-offered`).
 */
export const answerQuestion = (of: string, options: string[]) =>
  operatorPost("/api/dispatch", { kind: "answer", of, options });

/** DISP43: which session, harness or project a standing rule covers (a permission request's sender and target are one session). */
export type RuleScopeKind = "session" | "harness" | "project";
export type RuleTool = "Bash" | "Write" | "Edit" | "Read" | "MultiEdit" | "NotebookEdit";
export type RuleMatch = "exact" | "prefix";
export type RuleEffect = "allow" | "deny";

/** DISP43: the body of `POST /api/dispatch/rules`. A rule lives at most 24 hours; there is no glob. */
export interface RuleDraftBody {
  scope: { kind: RuleScopeKind; value: string };
  tool: RuleTool;
  arg_field: "command" | "file_path";
  match: RuleMatch;
  effect: RuleEffect;
  pattern: string;
  expires_in_secs: number;
  note?: string;
}

/** DISP43: one rule of `GET /api/dispatch/rules`. */
export interface DispatchRule {
  id: string;
  scope: { kind: RuleScopeKind; value: string };
  tool: RuleTool;
  arg_field: "command" | "file_path";
  match: RuleMatch;
  effect: RuleEffect;
  pattern: string;
  note: string;
  created_at: number;
  created_by: string;
  expires_at: number;
  remaining_secs: number;
  state: "active" | "expired" | "revoked";
  use_count: number;
}

/** `GET /api/dispatch/rules`: a bodiless 404 is a VALUE (`off`): dispatch or the permission hook is off. */
export function fetchDispatchRules(signal?: AbortSignal): Promise<DispatchRead<{ rules: DispatchRule[] }>> {
  return readJson<{ rules: DispatchRule[] }>("/api/dispatch/rules", signal);
}

/** DISP43: the operator creates one standing rule (terminal-tier gate; an agent can never). */
export const createRule = (body: RuleDraftBody) =>
  operatorPost<{ id: string; expires_at: number }>("/api/dispatch/rules", body);

/** DISP43: the operator revokes a rule; effective on the very next permission request. */
export const revokeRule = (id: string) => operatorPost(`/api/dispatch/rules/${encodeURIComponent(id)}/revoke`);

/**
 * DISP45: what the board may offer for a session blocked on a permission dialog that has no hook request. The daemon
 * computes `args_sha` and `blocked_since_unix`; the card sends this object back verbatim and never derives either.
 * `allow_label`/`deny_label` are present exactly when a key may be sent, `why` exactly when none may.
 */
export interface KeysOffer {
  session_id: string;
  tool: string;
  args_sha: string;
  blocked_since_unix: number;
  allow_label?: string;
  deny_label?: string;
  deny_note?: string;
  /** The secrets scrub changed the summary the card shows: the daemon refuses the allow key (409 `text-redacted`). */
  text_redacted?: true;
  /** The sentence that says so. */
  consent_note?: string;
  why?: string;
}

/**
 * `GET /api/dispatch/keys-offer?session_id=`. Needs the terminal-tier intent header (it is an operator read); a
 * bodiless 404 is a VALUE (`off`: dispatch or `[dispatch] keys_fallback` is off), and `data.keys_offer` is null when
 * there is nothing to offer.
 */
export async function fetchKeysOffer(
  sessionId: string,
  signal?: AbortSignal,
): Promise<DispatchRead<{ keys_offer: KeysOffer | null }>> {
  const res = await fetch(
    `${currentDaemonBase()}/api/dispatch/keys-offer?session_id=${encodeURIComponent(sessionId)}`,
    { headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE }, signal },
  );
  if (res.status === 404) return { kind: "off" };
  if (res.status === 401 || res.status === 403) return { kind: "denied", status: res.status };
  if (!res.ok) throw await opError(res);
  return { kind: "ok", data: (await res.json()) as { keys_offer: KeysOffer | null } };
}

/**
 * DISP45: the operator's tap on Allow once or Deny for a keys offer. The body is the offer's own tool, hash and block
 * instant: a dialog that changed since the card was drawn is 409 `stale-dialog`, a second tap on one block is 409
 * `already-answered`, and no key is sent for either.
 */
export const answerKeys = (decision: "allow" | "deny", offer: KeysOffer) =>
  operatorPost<{ state: string; decision: string }>("/api/dispatch/keys-answer", {
    session_id: offer.session_id,
    decision,
    tool: offer.tool,
    args_sha: offer.args_sha,
    blocked_since_unix: offer.blocked_since_unix,
  });
