// CVTYPE - is the soft keyboard up? A read-only probe the Conversation view uses to pick its geometry.
//
// The terminal never resizes the pty for the keyboard (the layout follows the visual viewport through
// `--kb-term-vvh`), so there is no keyboard event: the signal is the visual viewport being at least
// KB_MIN_DELTA_PX shorter than the tallest viewport seen on this page at the same layout WIDTH (rotating
// changes the width; the keyboard never does; `screen.*` is not used: an emulated keyboard keeps it), while an
// editable element has focus and the page is not pinch-zoomed (zoom also shrinks the visual viewport).
// The baseline covers browsers that shrink the layout viewport too (innerHeight falls with the keyboard).
// UNVERIFIED on hardware: the real Android numbers; the e2e models the keyboard with a metrics override.

/** The visual viewport must be at least this many CSS px below the baseline (a URL-bar collapse is ~56). */
export const KB_MIN_DELTA_PX = 120;
/** Above this scale the shrink is a pinch zoom, not a keyboard. */
const MAX_SCALE = 1.05;

/** Tallest viewport height seen per layout width (CSS px, rounded). */
const baseline = new Map<number, number>();

function widthKey(w: Window): number {
  return Math.round(w.innerWidth);
}

function visibleHeight(w: Window): number {
  return w.visualViewport?.height ?? w.innerHeight;
}

/** Remember the tallest viewport at this layout width (call while the keyboard is down, and on resize). */
export function sampleKeyboardBaseline(w: Window = window): void {
  const k = widthKey(w);
  // The baseline only ever rises: a sample taken while the keyboard is up is simply below it.
  baseline.set(k, Math.max(baseline.get(k) ?? 0, w.innerHeight, visibleHeight(w)));
  // A desktop window being dragged makes many widths: keep the map small (the live width is re-sampled at once).
  if (baseline.size > 8) {
    const keep = baseline.get(k) ?? 0;
    baseline.clear();
    baseline.set(k, keep);
  }
}

function editableFocused(w: Window): boolean {
  const el = w.document.activeElement;
  if (!(el instanceof HTMLElement)) return false;
  return el.tagName === "TEXTAREA" || el.tagName === "INPUT" || el.isContentEditable === true;
}

export function keyboardOpen(w: Window = window): boolean {
  const vv = w.visualViewport;
  if (!vv) return false;
  sampleKeyboardBaseline(w);
  if (vv.scale > MAX_SCALE) return false;
  const base = baseline.get(widthKey(w)) ?? 0;
  return base - vv.height >= KB_MIN_DELTA_PX && editableFocused(w);
}

export function resetKeyboardBaselineForTests(): void {
  baseline.clear();
}
