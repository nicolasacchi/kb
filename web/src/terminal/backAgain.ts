// "The daemon answers again", as the page's own traffic says it: the event stream has reconnected, or a request
// got an answer after one that got none. A terminal that waits for its next try need not wait then
// (`enginePool.ts`).
//
// It only listens: `main.tsx` hands it the event stream and the query cache once, both there already, so it costs
// no request and no timer. The pool, which every list of terminals imports, needs neither of the two for it.

import type { QueryClient } from "@tanstack/react-query";
import { currentDaemonBase } from "../api/base";
import type { AggregatedStatus } from "../api/sse";

const listeners = new Set<() => void>();

/** Call `fn` each time the daemon answers again. Returns the function that stops it. */
export function onBackAgain(fn: () => void): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

function tell(): void {
  for (const fn of [...listeners]) fn();
}

/**
 * What a read's error says: "down" when nothing answered (no network, or a proxy with no daemon behind it), "up"
 * when the daemon answered with a refusal, null when it says neither (a read that was given up).
 */
export function outcomeOf(error: unknown): "up" | "down" | null {
  const status = (error as { status?: unknown } | null)?.status;
  if (typeof status === "number" && status > 0) return status >= 502 && status <= 504 ? "down" : "up";
  return error instanceof TypeError ? "down" : null;
}

/** The daemon the terminals are on: this page's own, unless another one was chosen. */
function streamUp(s: AggregatedStatus): boolean {
  const base = currentDaemonBase() || window.location.origin;
  return s.daemons.some((d) => d.url === base && d.phase !== "disconnected");
}

/** Once, before the first render. The returned function is for tests. */
export function startBackAgain(client: QueryClient, stream: { subscribe(fn: (s: AggregatedStatus) => void): () => void }): () => void {
  let up: boolean | null = null;
  const unsubscribe = stream.subscribe((s) => {
    const now = streamUp(s);
    const again = now && up === false;
    up = now;
    if (again) tell();
  });
  let down = false;
  const heard = (outcome: "up" | "down" | null): void => {
    if (outcome === null) return;
    const again = down && outcome === "up";
    down = outcome === "down";
    if (again) tell();
  };
  const unwatch = client.getQueryCache().subscribe((e) => {
    if (e.type !== "updated") return;
    const { action } = e;
    // `manual`: the page wrote the entry itself.
    if (action.type === "success") heard(action.manual === true ? null : "up");
    else if (action.type === "failed" || action.type === "error") heard(outcomeOf(action.error));
  });
  return () => {
    unsubscribe();
    unwatch();
  };
}
