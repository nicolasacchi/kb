// Who may scroll the review diff, and how a landing stays put.
//
// File bodies load as they come near the view, so the page grows for seconds after it opens. Two rules keep
// the reader where they are: the hunk cursor scrolls only when it really moved, and an element a link opened
// on is held at its place until the content around it has settled.

/// The hunk cursor's place as the page last showed it. `part` is what stood there: the file's head while its
/// body was still loading, or the hunk itself. `acts` counts what the reader had done by then.
export interface ShownCursor {
  at: string;
  part: "head" | "hunk";
  acts: number;
}

/// Named by path, so a list that is sorted again does not count as a move.
export function cursorAt(mode: string, path: string, hunkIdx: number): string {
  return `${mode}|${path}|${hunkIdx}`;
}

/// Whether the page owes the cursor a scroll, and what to remember as shown.
///
/// A cursor nobody has moved yet (`moved` is false) leaves the page where it is. A cursor that moved is
/// brought into view. A cursor that landed on a head because the body was still loading gets one more scroll
/// when the hunk arrives, unless the reader has moved on by then.
export function showCursor(
  prev: ShownCursor | null,
  next: ShownCursor,
  moved: boolean,
): { scroll: boolean; shown: ShownCursor } {
  if (!moved) return { scroll: false, shown: { ...next, part: "hunk" } };
  if (prev === null || prev.at !== next.at) return { scroll: true, shown: next };
  if (prev.part === "head" && next.part === "hunk") {
    return { scroll: prev.acts === next.acts, shown: next };
  }
  return { scroll: false, shown: prev };
}

/// What counts as the reader taking over: after any of these the page stops moving things for them.
export const READER_ACTS = ["wheel", "touchstart", "pointerdown", "keydown"] as const;

const HOLD_MS = 10_000;

/// Keep an element at the height it has now while `content` grows or shrinks around it. `find` is asked each
/// time, because a refetch can replace the node. Ends when the reader acts, when something else scrolls the
/// page, or after ten seconds. Returns the way to end it early.
export function holdInPlace(
  find: () => HTMLElement | null,
  scroller: HTMLElement,
  content: HTMLElement,
): () => void {
  const first = find();
  if (!first || typeof ResizeObserver === "undefined") return () => undefined;
  const topOf = (el: HTMLElement) =>
    el.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
  const want = topOf(first);
  let height = scroller.scrollHeight;
  let done = false;

  const settle = () => {
    const el = done ? null : find();
    if (!el) return;
    const off = topOf(el) - want;
    const grew = scroller.scrollHeight !== height;
    height = scroller.scrollHeight;
    if (Math.abs(off) <= 1) return;
    // It moved and the page did not change size: someone scrolled, and that wins.
    if (!grew) stop();
    else scroller.scrollTop += off;
  };

  const observer = new ResizeObserver(settle);
  const timer = window.setTimeout(() => stop(), HOLD_MS);
  function stop() {
    if (done) return;
    done = true;
    observer.disconnect();
    window.clearTimeout(timer);
    scroller.removeEventListener("scroll", settle);
    for (const type of READER_ACTS) window.removeEventListener(type, stop, true);
  }

  observer.observe(content);
  scroller.addEventListener("scroll", settle, { passive: true });
  for (const type of READER_ACTS) {
    window.addEventListener(type, stop, { passive: true, capture: true });
  }
  return stop;
}
