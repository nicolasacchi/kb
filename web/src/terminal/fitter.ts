// FUTERMPOLISH — the fit driver of the desktop panel: one place that decides
// WHEN a font fit is trusted.
//
// xterm paints its screen after the grid or the font changes, not at the call:
// a measurement taken straight after `term.resize()` / `fontSize = n` can still
// show the PREVIOUS screen. A fit that believed that stale screen stepped the
// font down for a grid that no longer existed and reported Cropped for it, and
// nothing later repaired it. So:
//   * a fit of a NEW situation (another grid, another box, other bounds) is
//     planned from scratch (`fresh`: the no-ratchet guard does not apply), and
//   * every fit is followed by verification passes after the renderer had time
//     to paint, repeated while the font still changes (at most `maxPasses`), so
//     the last result is read from a settled screen.
// A refit of the SAME grid in the SAME box keeps a font that already fits
// (no ratchet down to the floor).
//
// A pass is not free (it forces layout several times), and a terminal open asks
// for several refits of one unchanged situation. With `inputs` (everything a
// pass reads), the work that cannot decide anything is left out, and nothing
// else changes: the passes that still run are the ones that ran before, in
// the same order, and every refit is still answered by `onSettled` after the
// renderer had time to paint.
//   * A pass is a function of its inputs. One that left them exactly as it
//     found them would do so again, so while they stay like that the next step
//     (a refit's first pass, a verification) is only a comparison of the
//     inputs. A pass that moved anything proves nothing: the step after it
//     runs. That is the verification after a real change, and it is never
//     left out.
//   * A refit that finds a verification armed and the inputs exactly as the
//     last pass left them is merged into that verification, which will run
//     from this very state (or from a newer paint).
// A paint that lands late changes the inputs (the rendered screen is one of
// them), so the step after it runs a pass.

import type { FitResult } from "./fit";

export interface FitterDeps<T, H> {
  /** One fit pass; null when the host cannot be measured (closed, zero width). */
  run(term: T, host: H, fresh: boolean): FitResult | null;
  /** What makes a situation new: grid, box and bounds, as one string. */
  key(host: H): string;
  /**
   * Everything a pass reads (`fitInputs`), including what `key` names, as one
   * string; null when it cannot be told. Absent or null: no refit is skipped.
   */
  inputs?(term: T, host: H): string | null;
  /** Run `fn` after the renderer has painted. Returns a handle for `cancel`. */
  schedule(fn: () => void): unknown;
  cancel(handle: unknown): void;
  /** Every pass result (the panel's chip and Cropped hint follow it). */
  onResult(r: FitResult): void;
  maxPasses?: number;
  /** A refit began: the box may still move until `onSettled` (the e2e `data-kb-term-fit` seam). */
  onPending?(): void;
  /** The last verification pass ran and nothing is scheduled: the box will not move on its own. */
  onSettled?(): void;
}

export interface Fitter<T, H> {
  refit(term: T, host: H): void;
  dispose(): void;
}

export function createFitter<T, H>(deps: FitterDeps<T, H>): Fitter<T, H> {
  const maxPasses = deps.maxPasses ?? 4;
  let lastKey: string | null = null;
  // The last pass that ran: whose it was, what `inputs` answered right after it
  // (null = unknown), whether it left them as it found them, and its font.
  let lastTerm: T | null = null;
  let lastHost: H | null = null;
  let lastInputs: string | null = null;
  let lastWasNoop = false;
  let lastFont: number | null = null;
  let pending: unknown = null;
  let generation = 0;

  const clearPending = (): void => {
    if (pending !== null) deps.cancel(pending);
    pending = null;
  };

  /** `inputs` (as just read) are those of `term` in `host` exactly as the last pass left them. */
  const unmoved = (term: T, host: H, inputs: string | null): boolean =>
    inputs !== null && inputs === lastInputs && term === lastTerm && host === lastHost;

  const pass = (term: T, host: H, fresh: boolean, gen: number, n: number, prevFont: number | null): void => {
    if (gen !== generation) return;
    // A fresh pass plans from scratch: it is never compared, and never proves anything.
    const before = fresh ? null : (deps.inputs?.(term, host) ?? null);
    let font = prevFont;
    let changed = false;
    if (lastWasNoop && unmoved(term, host, before)) {
      // Nothing to decide: what the last pass decided stands.
      font = lastFont ?? prevFont;
    } else {
      const r = deps.run(term, host, fresh);
      lastTerm = term;
      lastHost = host;
      lastInputs = deps.inputs?.(term, host) ?? null;
      lastWasNoop = before !== null && before === lastInputs;
      lastFont = r ? r.fontSize : null;
      if (r) {
        font = r.fontSize;
        deps.onResult(r);
      }
      changed = r !== null && prevFont !== null && r.fontSize !== prevFont;
    }
    // Verify after the paint: always once, then while the font keeps moving.
    if (n >= maxPasses || (n > 1 && !changed)) {
      deps.onSettled?.();
      return;
    }
    pending = deps.schedule(() => {
      pending = null;
      pass(term, host, false, gen, n + 1, font);
    });
  };

  return {
    refit(term, host) {
      const k = deps.key(host);
      const fresh = k !== lastKey;
      // Merged into the armed verification (see the header), which settles it.
      if (!fresh && pending !== null && unmoved(term, host, deps.inputs?.(term, host) ?? null)) {
        deps.onPending?.();
        return;
      }
      clearPending();
      generation += 1;
      deps.onPending?.();
      lastKey = k;
      pass(term, host, fresh, generation, 1, null);
    },
    dispose() {
      clearPending();
      generation += 1;
      lastTerm = null;
      lastHost = null;
      lastInputs = null;
    },
  };
}
