// The right edge of the left column: a drag, the arrow keys (Home and End for the least and the most) or a double
// click for the next of the three sizes. The page follows the pointer by a CSS property and one attribute written on
// the frame, at most once a frame, so a drag draws no row again. The width is told once, when it is settled: at the
// end of a drag or of a run of keys.

import { useCallback, useEffect, useLayoutEffect, useRef, type KeyboardEvent, type PointerEvent, type ReactElement, type RefObject } from "react";
import { KEYS_SETTLE_MS } from "../split/SplitDivider";
import { COL_MIN, FULL_LEVEL, KEY_STEP_PX, clampColumn, columnText, levelAt, maxColumn, snapColumn } from "./columnLevels";

/** The pointer has to go this far before a press is a drag: a click or a double click moves nothing. */
export const DRAG_START_PX = 3;

const most = (): number => maxColumn(window.innerWidth);

/**
 * Before the column shows less: a focus on something that goes with it is given to the row it belongs to, or to the
 * handle, which always stays.
 */
export function keepColumnFocus(frame: HTMLElement | null): void {
  const at = document.activeElement;
  if (frame === null || at === null || !frame.contains(at) || at.closest(".kb-hubsw__more") === null) return;
  const row = at.closest("li")?.querySelector<HTMLElement>("a[data-term]");
  (row ?? frame.querySelector<HTMLElement>(".kb-hubframe__toggle"))?.focus();
}

/** The column at this width, on the frame that lays it out. Answers the step it shows. */
function paint(frame: HTMLElement, px: number, level = levelAt(px, Number(frame.dataset.level) || 1)): number {
  if (level < FULL_LEVEL && Number(frame.dataset.level) === FULL_LEVEL) keepColumnFocus(frame);
  frame.style.setProperty("--hub-col-w", `${px}px`);
  if (frame.dataset.level !== String(level)) frame.dataset.level = String(level);
  return level;
}

export function ColumnEdge({
  frameRef,
  px,
  controls,
  onWidth,
  onNext,
}: {
  /** The box the column and the terminal stand in. */
  frameRef: RefObject<HTMLElement | null>;
  /** The width on show. */
  px: number;
  /** The column's element id. */
  controls: string;
  /** The edge is at rest at another width; `level` is the step the page shows already. */
  onWidth: (px: number, level: number) => void;
  /** A double click. */
  onNext: () => void;
}): ReactElement {
  const edge = useRef<HTMLDivElement | null>(null);
  const latest = useRef({ px, onWidth });
  latest.current = { px, onWidth };

  /** Where the edge is and the step on show, while that is not told yet. */
  const at = useRef<{ px: number; level: number } | null>(null);
  const show = useCallback(
    (next: number, level?: number): void => {
      const frame = frameRef.current;
      if (frame === null || (at.current?.px === next && level === undefined)) return;
      at.current = { px: next, level: paint(frame, next, level) };
      const el = edge.current;
      el?.setAttribute("aria-valuenow", String(next));
      el?.setAttribute("aria-valuetext", columnText(next));
      el?.setAttribute("aria-valuemax", String(most()));
    },
    [frameRef],
  );
  const tell = useCallback((): void => {
    const now = at.current;
    at.current = null;
    if (now !== null && now.px !== latest.current.px) latest.current.onWidth(now.px, now.level);
  }, []);

  const settle = useRef<number | null>(null);
  const tellKeys = useCallback((): void => {
    if (settle.current === null) return;
    window.clearTimeout(settle.current);
    settle.current = null;
    tell();
  }, [tell]);
  // The page goes in the middle of a run of keys: what is on show is what was chosen.
  useEffect(() => () => tellKeys(), [tellKeys]);

  const drag = useRef<{ x: number; px: number; level: number; moved: boolean; frame: number | null; to: number } | null>(null);
  // Another width came from outside (a button, the room in the window): it stands, and a drag starts anew from it.
  useLayoutEffect(() => {
    if (settle.current !== null) window.clearTimeout(settle.current);
    settle.current = null;
    at.current = null;
    const d = drag.current;
    if (d !== null && d.frame !== null) cancelAnimationFrame(d.frame);
    drag.current = null;
    delete edge.current?.dataset.dragging;
  }, [px]);

  const follow = (): void => {
    const d = drag.current;
    if (d === null) return;
    d.frame = null;
    show(clampColumn(snapColumn(d.px + d.to - d.x), most()));
  };
  const down = (e: PointerEvent<HTMLDivElement>): void => {
    if (e.button !== 0) return;
    tellKeys();
    e.currentTarget.setPointerCapture?.(e.pointerId);
    drag.current = { x: e.clientX, px: latest.current.px, level: Number(frameRef.current?.dataset.level) || 1, moved: false, frame: null, to: e.clientX };
  };
  const move = (e: PointerEvent<HTMLDivElement>): void => {
    const d = drag.current;
    if (d === null) return;
    d.to = e.clientX;
    if (!d.moved) {
      if (Math.abs(d.to - d.x) < DRAG_START_PX) return;
      d.moved = true;
      e.currentTarget.dataset.dragging = "";
    }
    d.frame ??= requestAnimationFrame(follow);
  };
  const up = (e: PointerEvent<HTMLDivElement>): void => {
    const d = drag.current;
    if (d === null) return;
    if (d.frame !== null) {
      cancelAnimationFrame(d.frame);
      follow();
    }
    drag.current = null;
    delete e.currentTarget.dataset.dragging;
    // Back where it was: as if nothing had been dragged, the details on show too.
    if (at.current?.px === d.px) show(d.px, d.level);
    tell();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const now = at.current?.px ?? px;
    const keys: Record<string, number | undefined> = { ArrowLeft: now - KEY_STEP_PX, ArrowRight: now + KEY_STEP_PX, Home: COL_MIN, End: most() };
    const to = keys[e.key];
    if (to === undefined) return;
    e.preventDefault();
    const next = clampColumn(to, most());
    if (next === now) return;
    show(next);
    if (settle.current !== null) window.clearTimeout(settle.current);
    settle.current = window.setTimeout(tellKeys, KEYS_SETTLE_MS);
  };

  return (
    <div
      ref={edge}
      role="separator"
      aria-orientation="vertical"
      aria-label="Width of the left column"
      aria-controls={controls}
      aria-valuemin={COL_MIN}
      aria-valuemax={most()}
      aria-valuenow={px}
      aria-valuetext={columnText(px)}
      tabIndex={0}
      title="Drag, or use the arrow keys. Double click for the next size."
      className="kb-hubframe__edge"
      data-testid="hub-column-edge"
      // The keyboard stays where it was, and no text is selected on the way.
      onMouseDown={(e) => e.preventDefault()}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onLostPointerCapture={up}
      onKeyDown={onKeyDown}
      onDoubleClick={onNext}
    />
  );
}
