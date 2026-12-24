// The divider between two terminals: a drag, the arrow keys (Home and End for the narrowest and the widest
// left pane) or a double click for equal halves. The panes follow the pointer by a CSS property written on
// their box, so a drag renders nothing; the width is told once, when it is settled, and the layout signal
// with it: each terminal's grid follows once, at the end of the drag or of a run of keys.

import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactElement, type RefObject } from "react";
import { announceLayout } from "../layoutSignal";
import { PANE_DIVIDER_PX } from "../paneRoom";
import { EQUAL_SHARE, clampShare, shareForKey, shareRange } from "./splitModel";

/** A run of key presses is over when none came for this long (ms). */
export const KEYS_SETTLE_MS = 250;

/** The panes' columns for this share, on the box that lays them out. */
export function writeColumns(box: HTMLElement, share: number): void {
  box.style.setProperty("--kb-split-l", `${share}fr`);
  box.style.setProperty("--kb-split-r", `${100 - share}fr`);
}

export function SplitDivider({
  boxRef,
  share,
  minPane,
  controls,
  onShare,
}: {
  /** The box that holds the two panes. */
  boxRef: RefObject<HTMLElement | null>;
  share: number;
  /** The narrowest pane, in px. */
  minPane: number;
  /** The left pane's element id. */
  controls: string;
  onShare: (share: number) => void;
}): ReactElement {
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const box = boxRef.current;
    if (box === null || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => setWidth(box.clientWidth));
    ro.observe(box);
    return () => ro.disconnect();
  }, [boxRef]);
  const rangeNow = (): { min: number; max: number } =>
    shareRange((boxRef.current?.getBoundingClientRect().width ?? 0) - PANE_DIVIDER_PX, minPane);

  const drag = useRef<{ at: number; from: number } | null>(null);
  const [dragging, setDragging] = useState(false);
  const settle = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (settle.current !== null) window.clearTimeout(settle.current);
    },
    [],
  );
  const set = useCallback(
    (next: number): void => {
      if (boxRef.current !== null) writeColumns(boxRef.current, next);
      onShare(next);
    },
    [boxRef, onShare],
  );

  const down = (e: PointerEvent<HTMLDivElement>): void => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    drag.current = { at: share, from: share };
    setDragging(true);
  };
  const move = (e: PointerEvent<HTMLDivElement>): void => {
    const box = boxRef.current;
    if (drag.current === null || box === null) return;
    const r = box.getBoundingClientRect();
    const room = r.width - PANE_DIVIDER_PX;
    if (!(room > 0)) return;
    const raw = ((e.clientX - r.left - PANE_DIVIDER_PX / 2) / room) * 100;
    const next = Math.round(clampShare(raw, shareRange(room, minPane)) * 10) / 10;
    drag.current.at = next;
    writeColumns(box, next);
  };
  const up = (): void => {
    const d = drag.current;
    if (d === null) return;
    drag.current = null;
    setDragging(false);
    if (d.at === d.from) return;
    set(d.at);
    announceLayout("panes");
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const next = shareForKey(e.key, share, rangeNow());
    if (next === null) return;
    e.preventDefault();
    if (next === share) return;
    set(next);
    if (settle.current !== null) window.clearTimeout(settle.current);
    settle.current = window.setTimeout(() => {
      settle.current = null;
      announceLayout("panes");
    }, KEYS_SETTLE_MS);
  };

  const range = shareRange(width - PANE_DIVIDER_PX, minPane);
  const now = Math.round(clampShare(share, range));
  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label="Width of the left terminal"
      aria-controls={controls}
      aria-valuemin={range.min}
      aria-valuemax={range.max}
      aria-valuenow={now}
      aria-valuetext={`${now}%`}
      tabIndex={0}
      title="Drag, or use the arrow keys. Double click for equal halves."
      className="kb-split__divider"
      data-testid="split-divider"
      data-dragging={dragging ? "" : undefined}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onLostPointerCapture={up}
      onKeyDown={onKeyDown}
      onDoubleClick={() => {
        if (share === EQUAL_SHARE) return;
        set(EQUAL_SHARE);
        announceLayout("panes");
      }}
    />
  );
}
