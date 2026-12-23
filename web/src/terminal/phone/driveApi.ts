// T18 — the phone Drive REST client.
//
// Every request here is a POST to `/api/terms/{id}/…` carrying the
// terminal intent header (and, for JSON bodies, the viewer id the tap's
// `hello` frame gave this panel, so the tap can tell WHICH device typed and
// release an OSC 52 clipboard write only to it). Same-origin: the browser
// adds `Origin`; this module never sets it and sends no token (the gate
// refuses token callers).
//
// ONE `sendKey` / `sendText` wrapper owns the Claude background guard, so a
// button, a menu entry and the composer cannot each grow their own check.
// Terminal bytes and pictures never enter TanStack Query and nothing here
// polls or subscribes.

import { currentDaemonBase } from "../../api/base";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";
import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { ConfirmOptions } from "../../components/ConfirmProvider";
import { needsConfirm } from "./guards";
import { askGuard } from "./leftConfirm";
import { guardCtx, keyLineEvent, lineFact } from "./lineFact";
import type { KeyName } from "./keys";

/** A non-2xx answer (or a client-side refusal, status 0) from a Drive call. */
export class DriveError extends Error {
  readonly status: number;
  /** problem+json `type` (e.g. `urn:kb:errors:terminal-conflict`), or null. */
  readonly type: string | null;
  /** The problem `detail`, verbatim (what the runner said), or the status line. */
  readonly detail: string;
  constructor(status: number, type: string | null, detail: string) {
    super(detail);
    this.name = "DriveError";
    this.status = status;
    this.type = type;
    this.detail = detail;
  }
}

export async function driveError(res: Response): Promise<DriveError> {
  let type: string | null = null;
  let detail = `${res.status} ${res.statusText}`.trim();
  try {
    const p = (await res.json()) as { type?: string; detail?: string; title?: string };
    if (typeof p.type === "string") type = p.type;
    if (typeof p.detail === "string" && p.detail !== "") detail = p.detail;
    else if (typeof p.title === "string") detail = p.title;
  } catch {
    // A bodiless answer (terminal disabled): the status line is the message.
  }
  return new DriveError(res.status, type, detail);
}

export function url(termId: string, op: string): string {
  return `${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/${op}`;
}

async function postJson<T>(termId: string, op: string, body: Record<string, unknown>): Promise<T> {
  const res = await fetch(url(termId, op), {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw await driveError(res);
  return (await res.json()) as T;
}

/** `viewer` is sent only when the tap named one (an older tap does not). */
function withViewer(body: Record<string, unknown>, viewer: string | null): Record<string, unknown> {
  return viewer === null ? body : { ...body, viewer };
}

export type ConfirmFn = (opts: ConfirmOptions) => Promise<boolean>;

/** What every Drive call needs. `confirm` is the one `useConfirm()` host. */
export interface Drive {
  termId: string;
  harness: string;
  viewer: string | null;
  confirm: ConfirmFn;
}

/** `POST …/paste`. Throws `DriveError` (422 `multi-line-refused`, …). */
export async function paste(d: Drive, text: string): Promise<void> {
  await postJson(d.termId, "paste", withViewer({ text }, d.viewer));
  lineFact.feed(d.termId, { kind: "paste" });
}

/** `POST …/enter`: the runner waits for a quiet pane and refuses (409) while the session is blocked. */
export async function pressEnter(d: Drive): Promise<void> {
  await postJson(d.termId, "enter", withViewer({}, d.viewer));
  lineFact.feed(d.termId, { kind: "submit" });
}

/** `POST …/keys` with ONE named key (no guard: use [`sendKey`]). */
export async function postKey(d: Drive, key: KeyName): Promise<void> {
  await postJson(d.termId, "keys", withViewer({ keys: [key] }, d.viewer));
  const ev = keyLineEvent(key);
  if (ev) lineFact.feed(d.termId, ev);
}

/**
 * The question an answer from a list is for, as the live-status row showed it. The daemon compares it in the
 * request that writes the keys and refuses (409, one of the types below) when it is not what the session
 * asks now, or has its answer. The names are those of `ExpectBody` in `crates/kb-server/src/routes/terms.rs`.
 * `marked`: the option Enter would take, as it was on show. The daemon reads the screen again for it, and
 * refuses when another one is marked by then; an answer with Enter and no `marked` is a 400.
 * `repeat`: the terminal itself is on the screen beside the keys, so a prompt of several questions takes one
 * answer after the other. Without it a question takes ONE answer.
 */
export interface AnswerExpect {
  session_id: string;
  blocked_since_unix: number;
  request: BlockedRequest | null;
  marked?: string;
  repeat?: boolean;
}

export const PROMPT_CHANGED_TYPE = "urn:kb:errors:term-prompt-changed";
export const PROMPT_ANSWERED_TYPE = "urn:kb:errors:term-prompt-answered";
export const SELECTION_MOVED_TYPE = "urn:kb:errors:term-selection-moved";
export const SCREEN_UNREAD_TYPE = "urn:kb:errors:term-screen-unread";

/** `POST …/keys` with several named keys in ONE request (no guard: use [`sendKeys`]). */
export async function postKeys(d: Drive, keys: readonly KeyName[], expect?: AnswerExpect): Promise<void> {
  await postJson(d.termId, "keys", withViewer({ keys: [...keys], ...(expect ? { expect } : {}) }, d.viewer));
  for (const key of keys) {
    const ev = keyLineEvent(key);
    if (ev) lineFact.feed(d.termId, ev);
  }
}

export interface GridData {
  cols: number;
  rows: number;
  owner: string | null;
}

/** `POST …/take-size`: the explicit "Fit to phone". 409 `grid-owned` carries the owner in `detail`. */
export async function takeSize(d: Drive, cols: number, rows: number): Promise<GridData> {
  return postJson<GridData>(d.termId, "take-size", withViewer({ cols, rows }, d.viewer));
}

/**
 * `POST …/release-size`: give the grid back. The body is exactly `{}`: the
 * route rejects unknown fields, so (unlike take-size) no viewer rides along.
 * 409 `grid-owned` when the relay does not own the grid.
 */
export async function releaseSize(d: Pick<Drive, "termId">): Promise<void> {
  await postJson(d.termId, "release-size", {});
}

export type SendKeyResult = { kind: "sent" } | { kind: "declined" };

/** Send one key. The Claude guard asks first (every `Left`); declining sends nothing. */
export async function sendKey(d: Drive, key: KeyName): Promise<SendKeyResult> {
  const copy = needsConfirm(d.harness, { kind: "key", key }, guardCtx(d.termId));
  if (copy !== null && !(await askGuard(d.confirm, copy, d.termId, key))) return { kind: "declined" };
  await postKey(d, key);
  return { kind: "sent" };
}

/**
 * Send several keys in one request. The guard asks about each key first; declining sends nothing. With
 * `expect` the keys go only while the session still asks that question.
 */
export async function sendKeys(d: Drive, keys: readonly KeyName[], expect?: AnswerExpect): Promise<SendKeyResult> {
  for (const key of keys) {
    const copy = needsConfirm(d.harness, { kind: "key", key }, guardCtx(d.termId));
    if (copy !== null && !(await askGuard(d.confirm, copy, d.termId, key))) return { kind: "declined" };
  }
  await postKeys(d, keys, expect);
  return { kind: "sent" };
}

export type SendTextResult =
  | { kind: "declined" }
  | { kind: "sent" }
  /** The text is in the pane but the Enter did not go (`conflict`: the runner refused it with 409). */
  | { kind: "pasted-not-sent"; detail: string; conflict: boolean };

/** What `POST …/paste` answers; `entered`/`enter_error` only when the request asked for Enter. */
interface PasteReply {
  entered?: boolean;
  enter_error?: { status?: number; type?: string; detail?: string };
}

/**
 * Paste `text`; with `enter`, then press Enter, in ONE request (`paste` with
 * `enter: true`: the server pastes, waits out the quiet guard and sends the
 * Enter, so a send costs one round trip instead of two). The Claude guard
 * asks BEFORE any request. A paste failure throws (nothing was written); an
 * Enter refusal after a successful paste is a result, not a throw, because the
 * text already is in the pane and the caller must not offer a resend.
 */
export async function sendText(
  d: Drive,
  text: string,
  opts: { enter: boolean },
): Promise<SendTextResult> {
  const copy = needsConfirm(d.harness, { kind: "text", text });
  if (copy !== null && !(await d.confirm(copy))) return { kind: "declined" };
  const reply = await postJson<PasteReply>(
    d.termId,
    "paste",
    withViewer(opts.enter ? { text, enter: true } : { text }, d.viewer),
  );
  // The text is in the pane either way; only a delivered Enter empties the line.
  lineFact.feed(d.termId, opts.enter && reply.entered !== false ? { kind: "submit" } : { kind: "composer-send-no-enter" });
  if (opts.enter && reply.entered === false) {
    const e = reply.enter_error;
    return {
      kind: "pasted-not-sent",
      detail: e?.detail ?? "Enter was not sent",
      conflict: e?.status === 409,
    };
  }
  return { kind: "sent" };
}
