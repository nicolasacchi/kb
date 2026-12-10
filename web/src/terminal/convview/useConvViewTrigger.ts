// CVTRIG - when the Conversation view opens by itself.
//
// Intent is user-armed, never from `onScroll` alone: reseed, `term.reset()`,
// output while scrolled up and our own scrolls all fire it. Arming inputs:
//   - a document-level PASSIVE capture `wheel` (deltaY < 0, no ctrl) whose
//     target is inside the xterm element or the shell scope (so a wheel over the
//     chrome, which SCROLLPIN turns into scrollLines, still arms);
//   - `pointerdown` inside the xterm element, then an onScroll (scrollbar drag;
//     live while the button is held, 400 ms after release);
//   - `keydown` Shift+PageUp inside the xterm element (plain PageUp goes to the
//     agent and never arms).
// All three are DOCUMENT-level capture listeners that call bind() first, so the
// lazily created Terminal (termRef null at attach) is picked up by whichever
// gesture comes first; no `bindKey` is needed for a late first Terminal.
// Contract: every onOpen must be matched by noteClosed() when the view closes
// (or onOpen returns false to say it declined); otherwise the trigger stays
// latched open and never auto-opens again.
// Unverified: scrollback-trim viewportY decreases (full scrollback, output while
// scrolled up) can feed the unarmed `pending` baseline by a few lines.
// An armed intent lives 400 ms (refreshed by the same gesture). It opens when,
// on an onScroll that DECREASED viewportY since the intent began,
// `viewportY <= baseY - K`, K = max(8, ceil(rows/4)), baseY >= K, the buffer is
// the normal one, no gate refuses and hysteresis allows. Scrolls made inside
// `noteProgrammatic(fn)` are invisible.

import { useEffect, useMemo, useRef, type RefObject } from "react";
import { gatesAllowAutoOpen, type ConvGates, type ConvTerm } from "./convTerm";

export const INTENT_WINDOW_MS = 400;
export const UNDO_WINDOW_MS = 1500;
/** A refusal caused ONLY by the lazy eligibility read is resumable for this long (ms). */
export const CONV_DEFER_MS = 3000;
/**
 * CVPHONE2: with `deferFrom: "answer"` the bound is a hard cap from the intent's start instead. The answer
 * lands at `resume()` (the caller resumes the moment the read answers), so "3 s after the answer" is the
 * immediate resume and the only thing left to bound is how stale the gesture may be.
 */
export const CONV_DEFER_CAP_MS = 10_000;

/** Why an otherwise-complete (deliberate, past K) drag was refused. */
export type ConvRefuseWhy = "ineligible" | "blocked" | "stale" | "raw";

export function openThreshold(rows: number): number {
  return Math.max(8, Math.ceil(rows / 4));
}

export interface ConvTriggerOptions {
  termRef: RefObject<ConvTerm | null>;
  /** The shell scope `termWheel.pickPanel` uses (`.kb-termshell`), or the panel. Read at event time. */
  readonly scopeEl: HTMLElement | null;
  enabled: boolean;
  /** Return false when the view declined to open (overlayBox/stripRowsFor null): the latch is released. */
  onOpen: () => void | boolean;
  /** A wheel down right after an auto-open: close the view. */
  onUndo?: () => void;
  /** Read once at attach; the React hook passes a stable wrapper. */
  now?: () => number;
  /** Read at decision time. */
  gates?: ConvGates | (() => ConvGates);
  /**
   * What `resume()` counts the deferral from. "intent" (default, the desktop) = CONV_DEFER_MS from the
   * intent's start; "answer" = a hard cap (`deferCapMs`, default CONV_DEFER_CAP_MS) so a slow read does not
   * eat the window. Every cancel rule is the same in both.
   */
  deferFrom?: "intent" | "answer" | undefined;
  deferCapMs?: number | undefined;
  /** A drag that passed K was refused by this gate (not called for a non-claude harness). Default: none. */
  onRefuse?: (why: ConvRefuseWhy) => void;
}

export interface ConvViewTrigger {
  /** An intent window is currently alive. */
  readonly armed: boolean;
  /** `now()` of the last auto-open, or null. */
  readonly openedAtMs: number | null;
  /** Run a scroll that must be invisible to the trigger (our own pin). */
  noteProgrammatic(fn: () => void): void;
  /**
   * Start or refresh an intent window baselined at the current viewportY, from a
   * gesture the trigger cannot observe itself (the phone scroller's drag).
   */
  arm(): void;
  /** The xterm was observed at the bottom: hysteresis is satisfied. */
  noteAtBottom(): void;
  /** The view closed: no auto-reopen until the bottom is observed once. */
  noteClosed(): void;
  /**
   * The eligibility answer landed. Opens when the last evaluation refused ONLY
   * because the gate was ineligible, it was within CONV_DEFER_MS, nothing was typed
   * or clicked since, and the viewport is still at least K rows above the bottom.
   */
  resume(): void;
  dispose(): void;
}

const OK_GATES: ConvGates = { raw: false, ineligible: false, blocked: false, stale: false, harnessOk: true };

export function attachConvViewTrigger(o: ConvTriggerOptions): ConvViewTrigger {
  const now = o.now ?? (() => performance.now());
  let intentUntil = -Infinity;
  let intentY: number | null = null;
  let pointerAt: number | null = null;
  let pointerHeld = false;
  let programmatic = 0;
  let lastY: number | null = null;
  // An onScroll decrease seen while unarmed: a wheel that arrives right after
  // SCROLLPIN already routed it (listener order) still counts.
  let pending: { from: number; at: number } | null = null;
  let isOpen = false;
  let needBottom = false;
  let openedAtMs: number | null = null;
  let undoArmed = false;
  let boundTerm: ConvTerm | null = null;
  let sub: { dispose(): void } | null = null;
  let disposed = false;
  // Set when an otherwise-complete open decision refused only because the lazy
  // eligibility read had not answered yet; `resume()` consumes it.
  let deferredAt: number | null = null;
  // When the current intent began, and how many upward wheel events it has seen: the
  // CONV_DEFER_MS bound runs from the intent's start, and a SINGLE notch never defers
  // (a one-notch gesture stays refused exactly as before the lazy read).
  let intentStartedAt = 0;
  let intentWheels = 0;

  const gates = (): ConvGates => {
    const g = o.gates;
    return typeof g === "function" ? g() : (g ?? OK_GATES);
  };
  const active = (t: number): boolean => t <= intentUntil;

  const inScope = (target: Element, term: ConvTerm | null): boolean =>
    (term?.element?.contains(target) ?? false) || (o.scopeEl?.contains(target) ?? false);

  const tryOpen = (): void => {
    isOpen = true;
    openedAtMs = now();
    undoArmed = true;
    const r = o.onOpen();
    dk("tryOpen", r);
    if (r === false) {
      isOpen = false;
      openedAtMs = null;
      undoArmed = false;
    }
  };

  const dk = (...a: unknown[]): void => {
    if ((window as unknown as { __dkdiag?: boolean }).__dkdiag) console.log("DKDIAG", ...a);
  };
  const evaluate = (term: ConvTerm): void => {
    dk("eval", { isOpen, needBottom, enabled: o.enabled, vy: term.buffer.active.viewportY, by: term.buffer.active.baseY, intentY });
    if (isOpen || needBottom || !o.enabled) return;
    const b = term.buffer.active;
    const k = openThreshold(term.rows);
    if (b.type !== "normal" || b.baseY < k || b.viewportY > b.baseY - k) return;
    if (intentY === null || b.viewportY >= intentY) return;
    const g = gates();
    dk("gates", g);
    if (!gatesAllowAutoOpen(g)) {
      if (g.harnessOk) o.onRefuse?.(g.raw ? "raw" : g.ineligible ? "ineligible" : g.blocked ? "blocked" : "stale");
      deferredAt = g.ineligible && !g.raw && !g.blocked && !g.stale && g.harnessOk && intentWheels !== 1 ? intentStartedAt : null;
      return;
    }
    deferredAt = null;
    tryOpen();
  };

  const resume = (): void => {
    const at = deferredAt;
    deferredAt = null;
    const term = boundTerm;
    if (at === null || !term || disposed || isOpen || needBottom || !o.enabled) return;
    const bound = o.deferFrom === "answer" ? (o.deferCapMs ?? CONV_DEFER_CAP_MS) : CONV_DEFER_MS;
    if (now() - at > bound) return;
    const b = term.buffer.active;
    const k = openThreshold(term.rows);
    if (b.type !== "normal" || b.baseY < k || b.viewportY > b.baseY - k) return;
    if (!gatesAllowAutoOpen(gates())) return;
    tryOpen();
  };

  const onScroll = (): void => {
    const term = boundTerm;
    if (!term) return;
    const y = term.buffer.active.viewportY;
    const before = lastY;
    lastY = y;
    if (programmatic > 0) return;
    if (y >= term.buffer.active.baseY) {
      needBottom = false;
      pending = null;
      deferredAt = null;
      return;
    }
    const t = now();
    const decreased = before !== null && y < before;
    const pointerLive = pointerHeld || (pointerAt !== null && t - pointerAt <= INTENT_WINDOW_MS);
    if (active(t) || pointerLive) {
      if (!decreased) return;
      if (!active(t)) {
        intentY = before;
        intentStartedAt = t;
        intentWheels = 0;
      }
      intentUntil = t + INTENT_WINDOW_MS;
      evaluate(term);
      return;
    }
    if (decreased && before !== null) {
      pending = { from: pending && t - pending.at <= INTENT_WINDOW_MS ? pending.from : before, at: t };
    }
  };

  const bind = (): ConvTerm | null => {
    const term = o.termRef.current;
    if (term === boundTerm) return term;
    sub?.dispose();
    boundTerm = term;
    sub = null;
    if (term) {
      lastY = term.buffer.active.viewportY;
      sub = term.onScroll(onScroll);
    }
    return term;
  };

  const noteInteraction = (endGesture = true): void => {
    undoArmed = false;
    deferredAt = null;
    if (!endGesture) return;
    // A key or click ends the gesture: later scroll events cannot re-arm a deferral from it.
    intentUntil = -Infinity;
    intentY = null;
    pending = null;
  };

  const inXterm = (e: Event, term: ConvTerm | null): boolean =>
    e.target instanceof Node && (term?.element?.contains(e.target) ?? false);

  function onKey(e: KeyboardEvent): void {
    if (disposed) return;
    const term = bind();
    if (!inXterm(e, term)) return;
    noteInteraction();
    if (e.key !== "PageUp" || !e.shiftKey || e.ctrlKey || e.altKey || e.metaKey) return;
    arm(term);
  }

  function onPointer(e: Event): void {
    if (disposed) return;
    const term = bind();
    if (!inXterm(e, term)) return;
    noteInteraction();
    pointerAt = now();
    pointerHeld = true;
    if (term) lastY = term.buffer.active.viewportY;
  }

  function onPointerEnd(): void {
    if (!pointerHeld) return;
    pointerHeld = false;
    pointerAt = now();
  }

  /** Start or refresh an intent; a new one baselines at the current viewportY. */
  function arm(term: ConvTerm | null, wheel = false): void {
    const t = now();
    if (!active(t)) {
      intentY = term?.buffer.active.viewportY ?? lastY;
      intentStartedAt = t;
      intentWheels = 0;
    }
    if (wheel) intentWheels += 1;
    intentUntil = t + INTENT_WINDOW_MS;
  }

  const onWheel = (e: WheelEvent): void => {
    if (disposed || e.ctrlKey || e.deltaY === 0 || !Number.isFinite(e.deltaY)) return;
    const target = e.target instanceof Element ? e.target : null;
    const term = bind();
    if (!target || !inScope(target, term)) return;
    const t = now();
    if (e.deltaY > 0) {
      if (isOpen && undoArmed && openedAtMs !== null && t - openedAtMs <= UNDO_WINDOW_MS) {
        undoArmed = false;
        o.onUndo?.();
      }
      return;
    }
    // A wheel up after the gesture's window lapsed is "other interaction".
    if (!active(t)) noteInteraction(false);
    if (pending && t - pending.at <= INTENT_WINDOW_MS && !active(t)) {
      intentY = pending.from;
      intentStartedAt = t;
      intentWheels = 1;
      intentUntil = t + INTENT_WINDOW_MS;
      pending = null;
      if (term) evaluate(term);
      return;
    }
    arm(term, true);
    if (term && intentWheels >= 2) evaluate(term);
  };

  document.addEventListener("wheel", onWheel, { capture: true, passive: true });
  document.addEventListener("keydown", onKey, true);
  document.addEventListener("pointerdown", onPointer, true);
  document.addEventListener("pointerup", onPointerEnd, true);
  document.addEventListener("pointercancel", onPointerEnd, true);
  bind();

  return {
    get armed() {
      return active(now());
    },
    get openedAtMs() {
      return openedAtMs;
    },
    noteProgrammatic(fn) {
      programmatic += 1;
      try {
        fn();
      } finally {
        programmatic -= 1;
      }
    },
    arm() {
      if (disposed) return;
      arm(bind());
    },
    noteAtBottom() {
      needBottom = false;
    },
    noteClosed() {
      isOpen = false;
      undoArmed = false;
      needBottom = true;
      intentUntil = -Infinity;
      intentY = null;
      pending = null;
      deferredAt = null;
    },
    resume,
    dispose() {
      disposed = true;
      deferredAt = null;
      document.removeEventListener("wheel", onWheel, { capture: true });
      sub?.dispose();
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("pointerdown", onPointer, true);
      document.removeEventListener("pointerup", onPointerEnd, true);
      document.removeEventListener("pointercancel", onPointerEnd, true);
    },
  };
}

/** The React seam: one trigger per (termRef, enabled, bindKey); stable identity.
 * `now` and `scopeEl` are read live, so inline arrows do not reset the state machine. */
export function useConvViewTrigger(
  opts: ConvTriggerOptions & { /** Change to re-bind after the Terminal is re-created. */ bindKey?: unknown },
): ConvViewTrigger {
  const latest = useRef(opts);
  useEffect(() => {
    latest.current = opts;
  });
  const holder = useRef<ConvViewTrigger | null>(null);
  const stable = useMemo<ConvViewTrigger>(
    () => ({
      get armed() {
        return holder.current?.armed ?? false;
      },
      get openedAtMs() {
        return holder.current?.openedAtMs ?? null;
      },
      noteProgrammatic: (fn) => (holder.current ? holder.current.noteProgrammatic(fn) : fn()),
      arm: () => holder.current?.arm(),
      noteAtBottom: () => holder.current?.noteAtBottom(),
      noteClosed: () => holder.current?.noteClosed(),
      resume: () => holder.current?.resume(),
      dispose: () => holder.current?.dispose(),
    }),
    [],
  );
  useEffect(() => {
    if (!opts.enabled) return;
    const t = attachConvViewTrigger({
      termRef: opts.termRef,
      get scopeEl() {
        return latest.current.scopeEl;
      },
      enabled: true,
      now: () => (latest.current.now ?? (() => performance.now()))(),
      onOpen: () => latest.current.onOpen(),
      onUndo: () => latest.current.onUndo?.(),
      get deferFrom() {
        return latest.current.deferFrom;
      },
      get deferCapMs() {
        return latest.current.deferCapMs;
      },
      onRefuse: (why) => latest.current.onRefuse?.(why),
      gates: () => {
        const g = latest.current.gates;
        return typeof g === "function" ? g() : (g ?? OK_GATES);
      },
    });
    holder.current = t;
    return () => {
      t.dispose();
      if (holder.current === t) holder.current = null;
    };
  }, [opts.enabled, opts.termRef, opts.bindKey]);
  return stable;
}
