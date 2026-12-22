// GSPA1 — in-flight and refusal bookkeeping for the Guests board's two buttons
// (pause, resume). A button disables while its request runs and shows the
// server's refusal inline; it never marks anything done itself (the
// `guest.updated` event re-reads the overview). When its own request settles
// the hook also re-reads the overview, so the tap never depends on a live
// stream, and a refused tap (the state moved under it) re-reads too. Nothing
// here retries: a refused resume stays refused until the operator taps again.

import { useCallback, useRef, useState } from "react";
import { GuestApiError } from "../api/guest";
import { queryClient } from "../api/queryClient";

export interface GuestActions {
  /** True while the action `key` is in flight. */
  busy: (key: string) => boolean;
  /** The refusal caption of the last attempt at `key`, or null. */
  error: (key: string) => string | null;
  /** Run `fn` as action `key`: sets busy, clears then records the error. */
  run: (key: string, fn: () => Promise<unknown>) => Promise<void>;
}

/** The caption a refusal gets: the server's own sentence, with the tier-off 404 spelled out. */
export function guestRefusalCaption(e: unknown): string {
  if (e instanceof GuestApiError) {
    if (e.status === 404 && e.type === null) return "The guest tier is off on this daemon.";
    return e.message;
  }
  return e instanceof Error ? e.message : String(e);
}

export function useGuestActions(): GuestActions {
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
      setErrors((m) => new Map(m).set(key, guestRefusalCaption(e)));
    } finally {
      inFlight.current.delete(key);
      setBusyKeys(new Set(inFlight.current));
      // The overview only: the activity feed never refetches on its own.
      void queryClient.invalidateQueries({ queryKey: ["guest"] });
    }
  }, []);

  return {
    busy: (key) => busyKeys.has(key),
    error: (key) => errors.get(key) ?? null,
    run,
  };
}
