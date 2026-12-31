// The two edges of the conversation's text. Dragging one makes the centred column wider or narrower, so both
// move and the one that is dragged stays under the pointer. A drag writes one CSS property on the view, at most
// once a frame, and renders nothing; the width is stored once, at its end. The right edge is the separator the
// keyboard reaches (the arrows go the way it moves); the left one is its mirror for the pointer.
//
// They are drawn inside the list's scroller, first in it and stuck to its top, so they stand on the column's own
// box whatever the scrollbar takes.

import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactElement, type RefObject } from "react";
import { keepFocus } from "./ConvText";
import { prefs } from "./convViewPrefs";
import { DRAG_PX, EDGES_FROM_CH, MIN_CH, READING, SNAP_PX, draggedWidth, sameWidth, shownCh, widthCss, widthForKey, type ConvWidth } from "./convWidth";

/** One character in px, and the room for text in characters; null while the list is not laid out. */
function measure(probe: HTMLElement | null): { ch: number; room: number } | null {
  const list = probe?.closest<HTMLElement>(".kb-convview__scroll");
  if (!probe || !list) return null;
  const px = (v: string): number => Number.parseFloat(v) || 0;
  // The probe is 100 characters, and as padding what stands beside the text on every line.
  const beside = px(getComputedStyle(probe).paddingRight);
  const ch = (probe.getBoundingClientRect().width - beside) / 100;
  if (!(ch > 0)) return null;
  const pad = getComputedStyle(list);
  return { ch, room: (list.clientWidth - px(pad.paddingLeft) - px(pad.paddingRight) - beside) / ch };
}

interface Drag {
  x0: number;
  x: number;
  /** 1 = the right edge, -1 = the left one. */
  side: 1 | -1;
  ch: number;
  room: number;
  start: number;
  from: ConvWidth;
  at: ConvWidth;
  frame: number | null;
  moved: boolean;
}

export function ConvWidthEdges({
  rootRef,
  width,
  room,
  onRoom,
  onRewrap,
}: {
  /** The view, which has `--kbcv-col`. */
  rootRef: RefObject<HTMLElement | null>;
  width: ConvWidth;
  /** The room for text in whole characters, as `onRoom` last said it; 0 = not known. */
  room: number;
  onRoom: (ch: number) => void;
  /** The text was wrapped again during a drag: the list puts the reader's place back. */
  onRewrap: () => void;
}): ReactElement {
  const probe = useRef<HTMLSpanElement | null>(null);
  useEffect(() => {
    const el = probe.current;
    const list = el?.closest(".kb-convview__scroll");
    if (!el || !list || typeof ResizeObserver === "undefined") return;
    // The probe too: another text size changes how many characters the same room holds.
    const ro = new ResizeObserver(() => onRoom(Math.floor(measure(el)?.room ?? 0)));
    ro.observe(list);
    ro.observe(el);
    return () => ro.disconnect();
  }, [onRoom]);

  const drag = useRef<Drag | null>(null);
  const [dragging, setDragging] = useState(false);
  useEffect(
    () => () => {
      const frame = drag.current?.frame ?? null;
      if (frame !== null) window.cancelAnimationFrame(frame);
      drag.current = null;
    },
    [],
  );
  const draw = (): void => {
    const d = drag.current;
    if (d === null) return;
    d.frame = null;
    const next = draggedWidth(d.start + (2 * d.side * (d.x - d.x0)) / d.ch, { room: d.room, snap: SNAP_PX / d.ch, kept: d.from.ch });
    if (sameWidth(next, d.at)) return;
    d.at = next;
    rootRef.current?.style.setProperty("--kbcv-col", widthCss(next));
    onRewrap();
  };
  const down = (e: PointerEvent<HTMLDivElement>, side: 1 | -1): void => {
    // Not a press on the list, which would take it for the reader's own scroll.
    e.stopPropagation();
    const m = measure(probe.current);
    if (e.button !== 0 || m === null) return;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    drag.current = { x0: e.clientX, x: e.clientX, side, ...m, start: shownCh(width, m.room), from: width, at: width, frame: null, moved: false };
    setDragging(true);
  };
  const move = (e: PointerEvent<HTMLDivElement>): void => {
    const d = drag.current;
    if (d === null || e.clientX === d.x) return;
    if (!d.moved && Math.abs(e.clientX - d.x0) < DRAG_PX) return;
    d.moved = true;
    d.x = e.clientX;
    d.frame ??= window.requestAnimationFrame(draw);
  };
  const up = (): void => {
    const d = drag.current;
    if (d === null) return;
    if (d.frame !== null) {
      window.cancelAnimationFrame(d.frame);
      draw();
    }
    drag.current = null;
    setDragging(false);
    if (!sameWidth(d.at, d.from)) prefs.setWidth(d.at);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const next = widthForKey(e.key, width, room);
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    if (!sameWidth(next, width)) prefs.setWidth(next);
  };

  const shown = room >= EDGES_FROM_CH || dragging;
  const now = Math.max(MIN_CH, Math.round(shownCh(width, room)));
  const pointer = (side: 1 | -1): object => ({
    title: "Drag to make the conversation wider or narrower. Double click for the reading width.",
    "data-dragging": dragging ? "" : undefined,
    onMouseDown: keepFocus,
    onPointerDown: (e: PointerEvent<HTMLDivElement>) => down(e, side),
    onPointerMove: move,
    onPointerUp: up,
    onLostPointerCapture: up,
    onDoubleClick: () => prefs.setWidth(READING),
  });
  return (
    <>
      <div className="kb-convview__edges">
        <span className="kb-convview__probe" ref={probe} aria-hidden="true" />
        {shown ? (
          <div
            className="kb-convview__edge kb-convview__edge--right"
            role="separator"
            aria-orientation="vertical"
            aria-label="Width of the conversation"
            aria-valuemin={MIN_CH}
            aria-valuemax={Math.max(MIN_CH, room)}
            aria-valuenow={now}
            aria-valuetext={width.full ? "Full width" : `${now} characters per line`}
            tabIndex={0}
            data-testid="convview-edge-right"
            onKeyDown={onKeyDown}
            {...pointer(1)}
          />
        ) : null}
      </div>
      {shown ? (
        <div className="kb-convview__edges kb-convview__edges--left" aria-hidden="true">
          <div className="kb-convview__edge kb-convview__edge--left" data-testid="convview-edge-left" {...pointer(-1)} />
        </div>
      ) : null}
    </>
  );
}
