// The client of `/api/term-copies`: a separate copy of a project for a new session (server side:
// crates/kb-server/src/terminal/own_copies.rs). Same gate as every terminal route.
//
// One press is one copy: it has a key of its own, and every request for it carries that key. So an answer that was
// lost on the way is asked for again, and a copy that takes long is followed until it is there or has failed.

import { currentDaemonBase } from "../../api/base";
import type { TermCopyPlan } from "../../api/generated/TermCopyPlan";
import type { TermOwnCopy } from "../../api/generated/TermOwnCopy";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

export type { TermCopyPlan, TermOwnCopy };

/** Between two questions about a copy that is being made. */
export const ASK_AGAIN_MS = 1_500;
/** So many answers in a row may be missing before the page gives up. */
export const MISSES = 5;

const url = (): string => `${currentDaemonBase()}/api/term-copies`;
const HEADERS = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

export interface CopyAsk {
  cwd: string;
  /** Empty: kb chooses. */
  name: string;
}

export async function fetchPlan({ cwd, name }: CopyAsk, signal?: AbortSignal): Promise<TermCopyPlan> {
  const res = await fetch(`${url()}?cwd=${encodeURIComponent(cwd)}${name === "" ? "" : `&name=${encodeURIComponent(name)}`}`, { headers: HEADERS, signal });
  if (!res.ok) throw await termsError(res);
  const plan = (await res.json().catch(() => null)) as TermCopyPlan | null;
  if (plan === null || typeof plan.state !== "string") throw new TermsApiError(502, null, "bad copy reply");
  return plan;
}

/** It will not be made; `copy` says why, and what was left. */
export class CopyFailed extends Error {
  constructor(readonly copy: TermOwnCopy) {
    super("the copy was not made");
    this.name = "CopyFailed";
  }
}

async function postCopy({ cwd, name }: CopyAsk, key: string, signal: AbortSignal): Promise<TermOwnCopy> {
  const res = await fetch(url(), {
    method: "POST",
    headers: { ...HEADERS, "Content-Type": "application/json" },
    body: JSON.stringify({ cwd, ...(name === "" ? {} : { name }), key }),
    signal,
  });
  if (!res.ok) throw await termsError(res);
  const copy = (await res.json().catch(() => null)) as TermOwnCopy | null;
  if (copy === null || typeof copy.state !== "string") throw new TermsApiError(502, null, "bad copy reply");
  return copy;
}

/** No word came back, so nobody knows here whether the copy is being made. */
export const isNoAnswer = (e: unknown): boolean => !(e instanceof CopyFailed) && (!(e instanceof TermsApiError) || e.status >= 502);

const pause = (ms: number, signal: AbortSignal): Promise<void> =>
  new Promise((done) => {
    const t = setTimeout(done, ms);
    signal.addEventListener(
      "abort",
      () => {
        clearTimeout(t);
        done();
      },
      { once: true },
    );
  });

/** The copy `key` stands for, once it is there. `onWait`: it is not there at once. */
export async function makeOwnCopy(ask: CopyAsk, key: string, signal: AbortSignal, onWait: () => void): Promise<TermOwnCopy & { cwd: string }> {
  let missed = 0;
  for (;;) {
    try {
      const copy = await postCopy(ask, key, signal);
      missed = 0;
      if (copy.state === "failed") throw new CopyFailed(copy);
      if (copy.state === "made") {
        if (typeof copy.cwd !== "string") throw new CopyFailed({ ...copy, state: "failed" });
        return { ...copy, cwd: copy.cwd };
      }
    } catch (e) {
      missed += 1;
      if (signal.aborted || !isNoAnswer(e) || missed > MISSES) throw e;
    }
    onWait();
    await pause(ASK_AGAIN_MS, signal);
  }
}
