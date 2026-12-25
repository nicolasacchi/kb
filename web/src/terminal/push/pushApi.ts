// The client of `/api/term-push[/{id}[/test]]`, the devices that get push messages, and `/api/term-push/quiet`, their
// quiet hours (server side: crates/kb-server/src/terminal/push/). Same gate as every terminal route.

import { currentDaemonBase } from "../../api/base";
import type { TermPush } from "../../api/generated/TermPush";
import type { TermPushAdd } from "../../api/generated/TermPushAdd";
import type { TermPushAdded } from "../../api/generated/TermPushAdded";
import type { TermPushQuiet } from "../../api/generated/TermPushQuiet";
import type { TermPushQuietWrite } from "../../api/generated/TermPushQuietWrite";
import type { TermPushTest } from "../../api/generated/TermPushTest";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

/** The query key; the `term.quiet` SSE event invalidates it. */
export const TERM_PUSH_KEY = ["term", "push"] as const;

const base = (): string => `${currentDaemonBase()}/api/term-push`;
const itemUrl = (id: string): string => `${base()}/${encodeURIComponent(id)}`;
const HEADERS = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };
const JSON_HEADERS = { ...HEADERS, "Content-Type": "application/json" };

async function answer<T>(res: Response, ok: (v: Partial<T>) => boolean): Promise<T> {
  if (!res.ok) throw await termsError(res);
  const v = (await res.json().catch(() => null)) as Partial<T> | null;
  if (v === null || !ok(v)) throw new TermsApiError(502, null, "bad push reply");
  return v as T;
}

export async function fetchPush(signal?: AbortSignal): Promise<TermPush> {
  const res = await fetch(base(), { headers: HEADERS, signal });
  return answer<TermPush>(res, (v) => typeof v.public_key === "string" && Array.isArray(v.devices));
}

/** Register this browser, or change what it wants. The same browser keeps its id. */
export async function registerPush(device: TermPushAdd): Promise<string> {
  const res = await fetch(base(), { method: "POST", headers: JSON_HEADERS, body: JSON.stringify(device) });
  return (await answer<TermPushAdded>(res, (v) => typeof v.id === "string")).id;
}

/** Forget a device. One that is gone already is fine. */
export async function removePush(id: string): Promise<void> {
  const res = await fetch(itemUrl(id), { method: "DELETE", headers: HEADERS });
  if (!res.ok && res.status !== 404) throw await termsError(res);
}

/** Set the quiet hours of every device. `rev` is the revision the caller saw. */
export async function putQuiet(quiet: TermPushQuietWrite, rev: number): Promise<TermPushQuiet> {
  const headers = { ...JSON_HEADERS, "If-Match": `"${rev}"` };
  const res = await fetch(`${base()}/quiet`, { method: "PUT", headers, body: JSON.stringify(quiet) });
  return answer<TermPushQuiet>(res, (v) => typeof v.rev === "number");
}

export async function testPush(id: string): Promise<TermPushTest> {
  const res = await fetch(`${itemUrl(id)}/test`, { method: "POST", headers: JSON_HEADERS, body: "{}" });
  return answer<TermPushTest>(res, (v) => typeof v.outcome === "string");
}
