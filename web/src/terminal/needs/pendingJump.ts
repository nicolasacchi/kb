// CONVNEED — a tiny in-memory request channel from the needs-you banner to the
// Conversation rail ("scroll to the pending row"). Never persisted. The request
// expires so a stale one cannot fire when the rail mounts much later.

import { useSyncExternalStore } from "react";

export const JUMP_TTL_MS = 10_000;

let tick = 0;
interface Jump {
  readonly at: number;
  /** The terminal whose request it is; undefined = any. */
  readonly termId: string | undefined;
  readonly miss: (() => void) | undefined;
}
let requested: Jump | null = null;
const listeners = new Set<() => void>();

function notify(): void {
  for (const l of [...listeners]) l();
}

/** `miss` runs when the Conversation tab has no turn that asks this: what was opened for it is put back. */
export function requestPendingJump(now: number = Date.now(), termId?: string, miss?: () => void): void {
  tick += 1;
  requested = { at: now, termId, miss };
  notify();
}

/** True while an unexpired, unconsumed request exists, for terminal `termId` when one is named. */
export function hasPendingJump(now: number = Date.now(), termId?: string): boolean {
  if (requested === null || now - requested.at > JUMP_TTL_MS) return false;
  return termId === undefined || requested.termId === undefined || requested.termId === termId;
}

export function clearPendingJump(): void {
  requested = null;
}

/** The request cannot be met: it is over, and whoever made it puts things back. */
export function missPendingJump(): void {
  const was = requested;
  requested = null;
  was?.miss?.();
}

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  return () => {
    listeners.delete(cb);
  };
}

export function usePendingJumpTick(): number {
  return useSyncExternalStore(subscribe, () => tick, () => 0);
}

/** Test-only reset. */
export function resetPendingJumpForTests(): void {
  tick = 0;
  requested = null;
  listeners.clear();
}
