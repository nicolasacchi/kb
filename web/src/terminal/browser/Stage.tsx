// The picture of the page, and what fingers and the mouse do on it.
//
// A finger moves the picture while it is zoomed; what it cannot move, because an edge is there, scrolls the page. Two
// fingers zoom. A tap or a click goes to the page. While the person does not drive, only the zoom and the moving work.

import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type PointerEvent, type ReactElement, type Ref, type RefObject } from "react";
import type { TermBrowserEvent } from "../../api/generated/TermBrowserEvent";
import { WHOLE, ZOOM_STEP, askedSize, boxOf, drag, held, partOf, perPixel, reveal, zoomAt, type Lens, type Point, type Size } from "./geometry";

/** A finger that moved less did not move. */
const SLOP = { touch: 10, mouse: 5 } as const;
const LINE_PX = 40;

export interface StageHandle {
  /** The whole picture, or nearer to where the last tap was. */
  toggleZoom: () => void;
}

export interface StageProps {
  /** The room: measured before there is a session. */
  room: RefObject<HTMLDivElement | null>;
  canvas: RefObject<HTMLCanvasElement | null>;
  page: Size | null;
  driving: boolean;
  /** Whether it is zoomed, for the button. */
  onZoomed: (on: boolean) => void;
  onSize: (size: Size) => void;
  onAct: (e: TermBrowserEvent) => void;
  handle: Ref<StageHandle>;
}

interface Gesture {
  at: Map<number, Point>;
  start: Point;
  moved: boolean;
  /** More than one finger was down: no tap comes of it. */
  many: boolean;
}

const middle = (p: readonly Point[]): Point => ({ x: (p[0]!.x + p[1]!.x) / 2, y: (p[0]!.y + p[1]!.y) / 2 });
const apart = (p: readonly Point[]): number => Math.max(1, Math.hypot(p[0]!.x - p[1]!.x, p[0]!.y - p[1]!.y));

export function Stage({ room, canvas, page, driving, onZoomed, onSize, onAct, handle }: StageProps): ReactElement {
  const [size, setSize] = useState<Size>({ w: 0, h: 0 });
  const [lens, setLens] = useState<Lens>(WHOLE);
  const latest = useRef({ size, lens, page, driving, onAct });
  latest.current = { size, lens, page, driving, onAct };
  const gesture = useRef<Gesture | null>(null);
  /** Where he tapped last, in parts of the picture. */
  const tapped = useRef<Point | null>(null);
  /** What a step of the wheel left below one pixel. */
  const rest = useRef<Point>({ x: 0, y: 0 });

  useLayoutEffect(() => {
    const el = room.current;
    if (el === null) return;
    const read = (): void => setSize((was) => (was.w === el.clientWidth && was.h === el.clientHeight ? was : { w: el.clientWidth, h: el.clientHeight }));
    read();
    if (typeof ResizeObserver !== "function") return;
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => ro.disconnect();
  }, [room]);

  // The keyboard of the phone takes half the room: the field he tapped stays in sight.
  const w = page?.w ?? 0;
  const h = page?.h ?? 0;
  useLayoutEffect(() => {
    if (w === 0) return;
    setLens((l) => (tapped.current === null ? held(size, { w, h }, l) : reveal(size, { w, h }, l, tapped.current)));
  }, [size, w, h]);

  // Sharp for the room and the zoom there is, once both stand still.
  useEffect(() => {
    if (size.w === 0) return;
    const t = setTimeout(() => onSize(askedSize(size, lens.zoom, window.devicePixelRatio || 1)), 250);
    return () => clearTimeout(t);
  }, [size, lens.zoom, onSize]);
  const zoomed = lens.zoom > 1;
  useEffect(() => onZoomed(zoomed), [zoomed, onZoomed]);

  /** The next step of a gesture can come before the page is drawn again: it goes on from here. */
  const look = useCallback((next: Lens): void => {
    latest.current.lens = next;
    setLens(next);
  }, []);
  useImperativeHandle(handle, () => ({
    toggleZoom: () => {
      const { size: room, page: p, lens: l } = latest.current;
      if (p === null) return;
      if (l.zoom > 1) return look(WHOLE);
      const b = boxOf(room, p, l);
      const at = tapped.current;
      look(zoomAt(room, p, l, ZOOM_STEP, at === null ? { x: room.w / 2, y: b.top } : { x: b.left + (at.x / 65_535) * b.w, y: b.top + (at.y / 65_535) * b.h }));
    },
  }));

  /** Scroll the page by so many of kb's pixels, where `at` is. */
  const scroll = useCallback((at: Point, by: Point): void => {
    const { size: room, page: p, lens: l, driving: on, onAct: act } = latest.current;
    if (!on || p === null) return;
    const part = partOf(room, p, l, at);
    if (part === null) return;
    const k = perPixel(room, p, l);
    const x = by.x * k + rest.current.x;
    const y = by.y * k + rest.current.y;
    const dx = Math.trunc(x);
    const dy = Math.trunc(y);
    rest.current = { x: x - dx, y: y - dy };
    if (dx !== 0 || dy !== 0) act({ kind: "wheel", x: part.x, y: part.y, dx, dy });
  }, []);

  const place = (e: { clientX: number; clientY: number }): Point => {
    const r = room.current!.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };

  useEffect(() => {
    const el = room.current;
    if (el === null) return;
    const onWheel = (e: WheelEvent): void => {
      const { size: s, page: p, lens: l, driving: on } = latest.current;
      if (p === null) return;
      e.preventDefault();
      const at = place(e);
      // Two fingers on a touchpad come as a wheel with Ctrl.
      if (e.ctrlKey) return look(zoomAt(s, p, l, l.zoom * Math.exp(-e.deltaY / 200), at));
      const k = e.deltaMode === 1 ? LINE_PX : e.deltaMode === 2 ? s.h : 1;
      const by = { x: e.deltaX * k, y: e.deltaY * k };
      if (on) scroll(at, by);
      else look(drag(s, p, l, { x: -by.x, y: -by.y }).lens);
    };
    // Not passive: the page behind must not scroll, nor the browser zoom.
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [room, scroll, look]);

  const onPointerDown = (e: PointerEvent<HTMLDivElement>): void => {
    if (page === null || (e.pointerType === "mouse" && e.button !== 0)) return;
    const at = place(e);
    const g = gesture.current;
    if (g === null) gesture.current = { at: new Map([[e.pointerId, at]]), start: at, moved: false, many: false };
    else {
      g.at.set(e.pointerId, at);
      g.many = true;
    }
    rest.current = { x: 0, y: 0 };
    e.currentTarget.setPointerCapture?.(e.pointerId);
  };
  const onPointerMove = (e: PointerEvent<HTMLDivElement>): void => {
    const g = gesture.current;
    const was = g?.at.get(e.pointerId);
    if (g === null || was === undefined || page === null) return;
    const at = place(e);
    const { size: s, lens: l } = latest.current;
    if (g.at.size === 1) {
      if (!g.moved && Math.hypot(at.x - g.start.x, at.y - g.start.y) <= (e.pointerType === "mouse" ? SLOP.mouse : SLOP.touch)) return;
      g.moved = true;
      g.at.set(e.pointerId, at);
      const r = drag(s, page, l, { x: at.x - was.x, y: at.y - was.y });
      look(r.lens);
      if (e.pointerType !== "mouse") scroll(at, { x: -r.left.x, y: -r.left.y });
      return;
    }
    const before = [...g.at.values()];
    g.at.set(e.pointerId, at);
    const after = [...g.at.values()];
    const m = middle(before);
    const n = middle(after);
    const next = zoomAt(s, page, l, (l.zoom * apart(after)) / apart(before), m);
    look(drag(s, page, next, { x: n.x - m.x, y: n.y - m.y }).lens);
  };
  const lift = (e: PointerEvent<HTMLDivElement>, tap: boolean): void => {
    const g = gesture.current;
    if (g === null || !g.at.delete(e.pointerId)) return;
    if (g.at.size > 0) return;
    gesture.current = null;
    if (!tap || g.moved || g.many || page === null || !driving) return;
    const part = partOf(latest.current.size, page, latest.current.lens, g.start);
    if (part === null) return;
    tapped.current = part;
    onAct({ kind: "tap", x: part.x, y: part.y });
  };

  const box = page === null ? null : boxOf(size, page, lens);
  return (
    <div
      ref={room}
      className="kb-brws__stage"
      data-testid="browser-stage"
      data-driving={driving ? "1" : "0"}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={(e) => lift(e, true)}
      onPointerCancel={(e) => lift(e, false)}
      // The text field keeps the keyboard.
      onMouseDown={(e) => e.preventDefault()}
    >
      <canvas
        ref={canvas}
        className="kb-brws__picture"
        data-testid="browser-picture"
        role="img"
        aria-label="Picture of the page"
        hidden={box === null}
        style={box === null ? undefined : { width: box.w, height: box.h, transform: `translate(${box.left}px, ${box.top}px)` }}
      />
    </div>
  );
}
