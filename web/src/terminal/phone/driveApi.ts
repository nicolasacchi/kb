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
// Everything that types goes through the terminal's one line (`../inputLine.ts`),
// so it arrives in the order it was made; a grid call is no input and does not.
// Terminal bytes and pictures never enter TanStack Query and nothing here
// polls or subscribes.

import { currentDaemonBase } from "../../api/base";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";
import type { ConfirmOptions } from "../../components/ConfirmProvider";
import { BROWSER_HEADER, browserId } from "../browserId";
import { composerOf } from "../composeHere";
import { inLine, keysInLine, type Overtakes } from "../inputLine";
import { DriveError } from "./driveError";
import { needsConfirm } from "./guards";
import { askGuard } from "./leftConfirm";
import { guardCtx, keyLineEvent, lineFact, reduceLineFact } from "./lineFact";
import type { KeyName } from "./keys";

export { DriveError };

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

async function postJson<T>(
  termId: string,
  op: string,
  body: Record<string, unknown>,
  signal?: AbortSignal,
  extra?: Record<string, string>,
): Promise<T> {
  const res = await fetch(url(termId, op), {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
      ...extra,
    },
    body: JSON.stringify(body),
    signal,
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

/** `POST …/paste`. Throws `DriveError` (422 `multi-line-refused`, …). Without the terminal on show: see `sendText`. */
export async function paste(d: Drive, text: string): Promise<void> {
  const composer = composerOf(d.termId);
  if (composer !== null) return composer.insert(text);
  lineFact.moved(d.termId);
  await inLine(d.termId, { send: (signal) => postJson(d.termId, "paste", withViewer({ text }, d.viewer), signal) });
  lineFact.feed(d.termId, { kind: "paste" });
}

/** `POST …/enter`: the runner waits for a quiet pane and refuses (409) while the session is blocked. */
export async function pressEnter(d: Drive): Promise<void> {
  lineFact.moved(d.termId);
  await inLine(d.termId, {
    enter: true,
    empties: true,
    send: (signal) => postJson(d.termId, "enter", withViewer({}, d.viewer), signal),
  });
  lineFact.feed(d.termId, { kind: "submit" });
}

function postKeys(d: Drive, keys: readonly KeyName[], signal: AbortSignal, prompt?: string): Promise<void> {
  return postJson(d.termId, "keys", withViewer({ keys: [...keys], ...(prompt === undefined ? {} : { prompt }) }, d.viewer), signal);
}

/** Why the daemon wrote no key of an answer: another prompt is on the screen, or none; it got its answer; only a part of what it asks about is shown; somebody types there; it cannot be read. */
export const PROMPT_CHANGED_TYPE = "urn:kb:errors:term-prompt-changed";
export const PROMPT_ANSWERED_TYPE = "urn:kb:errors:term-prompt-answered";
export const PROMPT_ABRIDGED_TYPE = "urn:kb:errors:term-prompt-abridged";
export const JUST_TYPED_TYPE = "urn:kb:errors:term-just-typed";
export const SCREEN_UNREAD_TYPE = "urn:kb:errors:term-screen-unread";

function empties(key: KeyName): boolean {
  const ev = keyLineEvent(key);
  return ev !== null && !reduceLineFact(true, ev);
}

/** One named key, no guard. `overtakes`: see `inputLine.ts`. */
async function postKey(d: Drive, key: KeyName, overtakes?: Overtakes): Promise<void> {
  lineFact.moved(d.termId);
  await keysInLine(d.termId, d.viewer, [key], {
    empties: empties(key),
    overtakes,
    post: (keys, signal) => postKeys(d, keys, signal),
  });
  feedKeys(d.termId, [key]);
}

function feedKeys(termId: string, keys: readonly KeyName[]): void {
  for (const key of keys) {
    const ev = keyLineEvent(key);
    if (ev) lineFact.feed(termId, ev);
  }
}

export interface GridData {
  cols: number;
  rows: number;
  owner: string | null;
}

/** `POST …/take-size`: the explicit "Fit to phone". 409 `grid-owned` carries the owner in `detail`. */
export async function takeSize(d: Drive, cols: number, rows: number): Promise<GridData> {
  const body = withViewer({ cols, rows }, d.viewer);
  return postJson<GridData>(d.termId, "take-size", body, undefined, { [BROWSER_HEADER]: browserId() });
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

/** Ask the guard about each key. Null when there is nothing to ask: the keys then take their place at once. */
function confirmKeys(d: Drive, keys: readonly KeyName[]): Promise<boolean> | null {
  const copyFor = (key: KeyName) => needsConfirm(d.harness, { kind: "key", key }, guardCtx(d.termId));
  if (keys.every((key) => copyFor(key) === null)) return null;
  return (async () => {
    for (const key of keys) {
      const copy = copyFor(key);
      if (copy !== null && !(await askGuard(d.confirm, copy, d.termId, key))) return false;
    }
    return true;
  })();
}

/** Send one key. The Claude guard asks first (every `Left`); declining sends nothing. */
export async function sendKey(d: Drive, key: KeyName): Promise<SendKeyResult> {
  const asked = confirmKeys(d, [key]);
  if (asked !== null && !(await asked)) return { kind: "declined" };
  await postKey(d, key, overtakes(key));
  return { kind: "sent" };
}

/** What a key made now does not wait for. */
function overtakes(key: KeyName): Overtakes | undefined {
  return key === "C-c" ? "all" : key === "Esc" ? "enter" : undefined;
}

/**
 * Send several keys in one request. The guard asks about each key first; declining sends nothing. With
 * `prompt` (the token of `TermPrompt`) the keys go only while that prompt is on the screen.
 */
export async function sendKeys(d: Drive, keys: readonly KeyName[], prompt?: string): Promise<SendKeyResult> {
  const asked = confirmKeys(d, keys);
  if (asked !== null && !(await asked)) return { kind: "declined" };
  lineFact.moved(d.termId);
  await inLine<void>(d.termId, {
    empties: keys.some(empties),
    send: (signal) => postKeys(d, keys, signal, prompt),
  });
  feedKeys(d.termId, keys);
  return { kind: "sent" };
}

/**
 * Send a chord: its keys one after the other, with nothing between them that was made later. The guard asks
 * about each key first; declining sends nothing. A chord that starts with Ctrl-C or Esc passes like that key.
 */
export async function sendChord(d: Drive, keys: readonly KeyName[]): Promise<SendKeyResult> {
  const asked = confirmKeys(d, keys);
  if (asked !== null && !(await asked)) return { kind: "declined" };
  await Promise.all(keys.map((key, i) => postKey(d, key, i === 0 ? overtakes(key) : undefined)));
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
 *
 * While the terminal is not on show (`composeHere.ts`) text without Enter is not left in a prompt nobody sees:
 * it goes into the message being written. `toPrompt`: the caller knows, and means the prompt.
 *
 * `ifFree`: nobody looks at the terminal, so the daemon writes nothing while its agent asks something, right
 * after somebody typed there, or without a linked session (a 409, thrown). A `/` command is then entered too:
 * the caller knows that it opens no menu.
 */
export async function sendText(
  d: Drive,
  text: string,
  opts: { enter: boolean; toPrompt?: boolean; ifFree?: boolean },
): Promise<SendTextResult> {
  const composer = opts.enter || opts.toPrompt === true ? null : composerOf(d.termId);
  if (composer !== null) {
    composer.insert(text);
    return { kind: "sent" };
  }
  const copy = needsConfirm(d.harness, { kind: "text", text });
  if (copy !== null && !(await d.confirm(copy))) return { kind: "declined" };
  lineFact.moved(d.termId);
  const reply = await inLine<PasteReply>(d.termId, {
    enter: opts.enter,
    empties: opts.enter,
    send: (signal) =>
      postJson<PasteReply>(
        d.termId,
        "paste",
        withViewer({ text, ...(opts.enter ? { enter: true } : {}), ...(opts.ifFree === true ? { if_free: true } : {}) }, d.viewer),
        signal,
      ),
    // The Enter was refused: keys made after it must not meet the text without it.
    took: (r) => !opts.enter || r.entered !== false,
  });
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
