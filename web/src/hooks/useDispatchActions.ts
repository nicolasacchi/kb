// DISP14 — in-flight and refusal bookkeeping for the board's operator buttons.
// A button disables while its request runs and shows the server's refusal; it
// never marks anything done itself (the `dispatch.updated` SSE re-reads, #23).
// DISPSTALE: it also re-reads the board once its own POST settles, so the
// operator's tap never depends on a live stream to leave Needs-you.

import { useCallback, useRef, useState } from "react";
import { DispatchApiError } from "../api/dispatch";
import { queryClient } from "../api/queryClient";

export interface DispatchActions {
  /** True while the action `key` is in flight. */
  busy: (key: string) => boolean;
  /** Any action in flight (the global toggles disable while one runs). */
  anyBusy: boolean;
  /** The refusal caption of the last attempt at `key`, or null. */
  error: (key: string) => string | null;
  /** Run `fn` as action `key`: sets busy, clears then records the error. */
  run: (key: string, fn: () => Promise<unknown>) => Promise<void>;
}

/** The caption a refusal gets: the server's reason, with the tier-off 404 spelled out. */
export function refusalCaption(e: unknown): string {
  if (e instanceof DispatchApiError) {
    if (e.status === 404 && e.code === null) {
      return "Operator actions need both [dispatch] and [terminal] enabled on the daemon.";
    }
    if (e.status === 403) return `Refused by the terminal gate: ${e.message}`;
    return e.message;
  }
  return e instanceof Error ? e.message : String(e);
}

export function useDispatchActions(): DispatchActions {
  const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());
  const inFlight = useRef(new Set<string>());

  const run = useCallback(async (key: string, fn: () => Promise<unknown>) => {
    if (inFlight.current.has(key)) return;
    inFlight.current.add(key);
    setBusyKeys(new Set(inFlight.current));
    setErrors((m) => {
      if (!m.has(key)) return m;
      const next = new Map(m);
      next.delete(key);
      return next;
    });
    try {
      await fn();
    } catch (e) {
      setErrors((m) => new Map(m).set(key, refusalCaption(e)));
    } finally {
      inFlight.current.delete(key);
      setBusyKeys(new Set(inFlight.current));
      // A refused POST (409 stale-block / not-pending) means the card is
      // already stale, so a failure re-reads too.
      void queryClient.invalidateQueries({ queryKey: ["dispatch"] });
      void queryClient.invalidateQueries({ queryKey: ["sessions", "card"] });
    }
  }, []);

  return {
    busy: (key) => busyKeys.has(key),
    anyBusy: busyKeys.size > 0,
    error: (key) => errors.get(key) ?? null,
    run,
  };
}
