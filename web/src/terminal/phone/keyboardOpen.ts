// CVTYPE - is the soft keyboard up? A read-only probe the Conversation view uses to pick its geometry.
//
// The terminal never resizes the pty for the keyboard (the layout follows the visual viewport through
// `--kb-term-vvh`), so there is no keyboard event: the signal is the visual viewport being at least
// KB_MIN_DELTA_PX shorter than the tallest viewport seen on this page in the same orientation, while an
// editable element has focus and the page is not pinch-zoomed (zoom also shrinks the visual viewport).
// The baseline covers browsers that shrink the layout viewport too (innerHeight falls with the keyboard).
// UNVERIFIED on hardware: the real Android numbers; the e2e models the keyboard with a metrics override.

/** The visual viewport must be at least this many CSS px below the baseline (a URL-bar collapse is ~56). */
export const KB_MIN_DELTA_PX = 120;
/** Above this scale the shrink is a pinch zoom, not a keyboard. */
const MAX_SCALE = 1.05;

const baseline: Record<"p" | "l", number> = { p: 0, l: 0 };

function orientation(w: Window): "p" | "l" {
  const s = w.screen;
  return s && s.width > s.height ? "l" : "p";
}

function visibleHeight(w: Window): number {
  return w.visualViewport?.height ?? w.innerHeight;
}

/** Remember the tallest viewport of this orientation (call while the keyboard is down, and on resize). */
export function sampleKeyboardBaseline(w: Window = window): void {
  const o = orientation(w);
  // The baseline only ever rises: a sample taken while the keyboard is up is simply below it.
  baseline[o] = Math.max(baseline[o], w.innerHeight, visibleHeight(w));
}

function editableFocused(w: Window): boolean {
  const el = w.document.activeElement;
  if (!(el instanceof HTMLElement)) return false;
  return el.tagName === "TEXTAREA" || el.tagName === "INPUT" || el.isContentEditable;
}

export function keyboardOpen(w: Window = window): boolean {
  const vv = w.visualViewport;
  if (!vv) return false;
  sampleKeyboardBaseline(w);
  if (vv.scale > MAX_SCALE) return false;
  const base = baseline[orientation(w)];
  return base - vv.height >= KB_MIN_DELTA_PX && editableFocused(w);
}

export function resetKeyboardBaselineForTests(): void {
  baseline.p = 0;
  baseline.l = 0;
}
