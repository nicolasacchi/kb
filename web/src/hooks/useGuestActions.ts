// GSPA1 — in-flight and refusal bookkeeping for the Guests board's two buttons
// (pause, resume). A button disables while its request runs and shows the
// server's refusal inline; it never marks anything done itself (the
// `guest.updated` event re-reads the overview). When its own request settles
// the hook also re-reads the overview, so the tap never depends on a live
// stream, and a refused tap (the state moved under it) re-reads too. Nothing
// here retries: a refused resume stays refused until the operator taps again.
//
// An action key is `<verb>:<subject>` (`pause:all`, `resume:abcd1234`). The
// pause and the resume of ONE subject are one slot: while either is in flight
// both read as busy, and a new run on the subject clears the error of both.
// The button for a subject is the same place on screen whichever verb it
// carries, so a second tap on it must never reach the other verb.

import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { GuestApiError } from "../api/guest";
import { cleanText } from "../lib/guestBoard";

/** How long a Resume that has just replaced a Pause stays disabled. */
export const RESUME_HOLD_MS = 1000;

export interface GuestActions {
  /** True while a pause or a resume of the subject of `key` is in flight. */
  busy: (key: string) => boolean;
  /** The refusal caption of the last attempt on the subject of `key`, or null. */
  error: (key: string) => string | null;
  /** Run `fn` as action `key`: sets busy, clears then records the error. */
  run: (key: string, fn: () => Promise<unknown>) => Promise<void>;
}

/** The part of an action key after the verb: `all`, or a key's id. */
function subjectOf(key: string): string {
  const i = key.indexOf(":");
  return i < 0 ? key : key.slice(i + 1);
}

/**
 * The caption a refusal gets: the server's own sentence, with the tier-off 404 spelled out. A server sentence can
 * name a file derived from guest text, so it is made safe to show (`cleanText`) like every other string of the page.
 */
export function guestRefusalCaption(e: unknown): string {
  if (e instanceof GuestApiError) {
    if (e.status === 404 && e.type === null) return "The guest tier is off on this daemon.";
    return cleanText(e.message);
  }
  return cleanText(e instanceof Error ? e.message : String(e));
}

export function useGuestActions(): GuestActions {
  const queryClient = useQueryClient();
  const [busySubjects, setBusySubjects] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());
  const inFlight = useRef(new Set<string>());

  const run = useCallback(async (key: string, fn: () => Promise<unknown>) => {
    const subject = subjectOf(key);
    if (inFlight.current.has(subject)) return;
    inFlight.current.add(subject);
    setBusySubjects(new Set(inFlight.current));
    setErrors((m) => {
      if (!m.has(subject)) return m;
      const next = new Map(m);
      next.delete(subject);
      return next;
    });
    try {
      await fn();
    } catch (e) {
      setErrors((m) => new Map(m).set(subject, guestRefusalCaption(e)));
    } finally {
      inFlight.current.delete(subject);
      setBusySubjects(new Set(inFlight.current));
      // The overview only: the activity feed is not refreshed by a tap.
      void queryClient.invalidateQueries({ queryKey: ["guest"] });
    }
  }, [queryClient]);

  return {
    busy: (key) => busySubjects.has(subjectOf(key)),
    error: (key) => errors.get(subjectOf(key)) ?? null,
    run,
  };
}

/**
 * True for `holdMs` after a control that was a Pause becomes a Resume, whatever flipped it (the answer to the tap,
 * the `guest.updated` event, the poll). A hurried second tap on the same spot then lands on a disabled button, not
 * on the Resume that has just taken the Pause's place. A Resume that is there from the start is never held.
 */
export function useResumeHold(kind: "pause" | "resume" | "none", holdMs: number = RESUME_HOLD_MS): boolean {
  const prev = useRef(kind);
  const until = useRef(0);
  const [, tick] = useState(0);
  if (prev.current !== kind) {
    if (kind === "resume" && prev.current === "pause") until.current = Date.now() + holdMs;
    prev.current = kind;
  }
  useEffect(() => {
    const left = until.current - Date.now();
    if (kind !== "resume" || left <= 0) return undefined;
    const t = setTimeout(() => tick((n) => n + 1), left + 5);
    return () => clearTimeout(t);
  }, [kind]);
  return until.current > Date.now();
}
