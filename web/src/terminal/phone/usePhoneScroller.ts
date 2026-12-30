// T17 — DOM wiring for the phone Watch view (port of the phone spike's
// pointer section). xterm 6.0.0 ships no touch handling, so one finger
// scrolls the buffer through `term.scrollLines`, a horizontal drag pans
// the wrapper (the grid is the real session grid, wider than the phone)
// and two fingers pinch through discrete font steps. cols/rows never
// change and nothing here uses a CSS transform (xterm.js issue 6023).

import { useEffect, useRef } from "react";
import {
  LONG_PRESS_MS,
  STOP_V,
  accumulateLines,
  cellAt,
  isStillTap,
  lockAxis,
  momentumStep,
  pinchFont,
  releaseVelocity,
  trimSamples,
  type Axis,
  type VelocitySample,
} from "./scrollerCore";
import { writeFont } from "./fontSteps";
import { linkAtCell, linkSpansRows, openExternal, openInApp, type LinkRange, type RowSource } from "../links";
import { idLinkAtCell, type IdLinkCtx } from "../idLinks";
import { setPressedLine } from "./pressedLine";
import { openPictureAt } from "../gfx/attach";
import { PGDN, PGUP, sgrClick, sgrWheel, wantsWheelReports, type AltState } from "../altState";

/** The slice of xterm's Terminal the scroller touches (a fake in tests). */
export interface ScrollTerm {
  readonly rows: number;
  /** Needed for tap-to-open links (absent in a fake that has no grid). */
  readonly cols?: number | undefined;
  readonly element?: HTMLElement | undefined;
  readonly options: { fontSize?: number };
  readonly buffer: {
    readonly active: {
      readonly viewportY: number;
      readonly length?: number;
      getLine?(y: number): { translateToString(trimRight?: boolean): string; readonly isWrapped: boolean } | undefined;
    };
    readonly normal?: unknown;
  };
  scrollLines(n: number): void;
}

export interface PhoneScrollerArgs {
  term: ScrollTerm | null;
  wrap: HTMLElement | null;
  viewport: HTMLElement | null;
  onLongPress: () => void;
  /**
   * TERMLINKS - the gates for dispatch act ids and session ids, read at tap time (verified binding
   * only). Absent = URLs only, byte for byte.
   */
  idLinks?: () => IdLinkCtx;
  /** Called after any scroll, pan or font change (attribute refresh). */
  onActivity?: () => void;
  /** Called with the new size when a pinch changes the font step. */
  onFont?: (px: number) => void;
  /**
   * PHIN0 — a still tap that is not on a URL asks for the input to be focused.
   * Absent = today's behaviour, byte for byte (touch events are fully swallowed).
   * Present = the touch handler no longer cancels the touch sequence, so the
   * browser still synthesizes the `click` the soft keyboard needs.
   */
  onTapFocus?: () => void;
  /**
   * PHIN1 — the operator is moving the view by hand: called when a drag locks an
   * axis (and on each move after), on every pinch move and while a fling coasts.
   * Never for a still tap or a long press. Absent = today's behaviour, byte for byte.
   */
  onManual?: () => void;
  /** Which event calls `onTapFocus`: the synthesized `click` (default) or the pointerup itself. */
  focusOn?: "click" | "pointerup";
  /**
   * ALTSCREEN1 - bytes for the PROGRAM while a full-screen program is up. With
   * `altState` also given, a drag (and its momentum) on the alternate screen
   * becomes SGR wheel reports at the touch cell when mouse tracking is on, else
   * PgUp/PgDn; a still tap becomes a click report. Absent = the normal-screen
   * path for every touch, byte for byte.
   */
  onAltInput?: (bytes: string) => void;
  /** ALTSCREEN1 - read at event time: which screen is up and what mouse the program asked for. */
  altState?: () => AltState;
  /**
   * The alternate screen is the agent's own (a full-screen omp), which does nothing with a click on an address:
   * a tap there looks for a link first, and is the program's click only where there is none. Absent or false: the
   * program on it gets every tap.
   */
  agentOnAlt?: boolean;
}

/** A still tap arms the click for this long. */
export const TAP_FOCUS_WINDOW_MS = 400;

/** `.xterm-screen` height over rows, 0 when not measurable. */
export function measureCellHeight(term: ScrollTerm): number {
  const screen = term.element?.querySelector(".xterm-screen");
  if (!screen || term.rows <= 0) return 0;
  return screen.getBoundingClientRect().height / term.rows;
}

/** Wrapper height follows the rendered screen (the grid never changes). */
export function relayoutWrap(term: ScrollTerm, wrap: HTMLElement): void {
  const screen = term.element?.querySelector(".xterm-screen");
  if (!screen) return;
  const h = Math.ceil(screen.getBoundingClientRect().height);
  if (h > 0) wrap.style.height = `${h}px`;
}

/** Set a font step: assign only on change, re-measure now and next frame, persist. */
export function applyFont(term: ScrollTerm, wrap: HTMLElement | null, px: number): boolean {
  if (term.options.fontSize === px) return false;
  (term.options as { fontSize?: number }).fontSize = px;
  writeFont(px);
  if (wrap) {
    relayoutWrap(term, wrap);
    if (typeof requestAnimationFrame === "function") {
      requestAnimationFrame(() => relayoutWrap(term, wrap));
    }
  }
  return true;
}

interface Drag {
  x0: number;
  y0: number;
  lx: number;
  ly: number;
  t0: number;
  /** The long press fired, or this touch stopped a coasting fling: the release is not a tap. */
  noTap: boolean;
  axis: Axis | null;
  samples: VelocitySample[];
}

/**
 * The link under a screen point, from the live buffer: the point maps to a cell
 * through the rendered `.xterm-screen`, the cell to a buffer line, and the line
 * (with its soft-wrapped neighbours) to a URL. Null off any URL.
 */
function pointSource(term: ScrollTerm, x: number, y: number): { src: RowSource; cols: number; cx: number; y0: number } | null {
  const cols = term.cols ?? 0;
  const buf = term.buffer.active;
  const screen = term.element?.querySelector(".xterm-screen");
  if (!screen || cols <= 0 || !buf.getLine) return null;
  const cell = cellAt(x, y, screen.getBoundingClientRect(), cols, term.rows);
  if (!cell) return null;
  const getLine = buf.getLine.bind(buf);
  const src: RowSource = {
    length: buf.length ?? buf.viewportY + term.rows,
    row: (i) => {
      const l = getLine(i);
      return l ? { text: l.translateToString(true), wrapped: l.isWrapped } : null;
    },
  };
  return { src, cols, cx: cell.x, y0: buf.viewportY + cell.row };
}

export function linkAtPoint(term: ScrollTerm, x: number, y: number): LinkRange | null {
  const p = pointSource(term, x, y);
  return p ? linkAtCell(p.src, p.cols, p.cx, p.y0) : null;
}

/** TERMLINKS: the dispatch/session id token under a point as a site-relative path, or null. */
export function idLinkAtPoint(term: ScrollTerm, x: number, y: number, ctx: IdLinkCtx): (LinkRange & { go: string; label: string }) | null {
  const p = pointSource(term, x, y);
  const l = p ? idLinkAtCell(p.src, p.cols, p.cx, p.y0, ctx) : null;
  return l ? { url: l.target.go, go: l.target.go, label: l.target.text, start: l.start, end: l.end } : null;
}

/** The inline confirm row for a URL that spans rows: the whole address, Open and Cancel (not window.confirm). */
function showLinkConfirm(host: HTMLElement, url: string, onOpen: () => void): () => void {
  const row = document.createElement("div");
  row.className = "kb-term-phone__linkrow";
  row.setAttribute("data-testid", "kb-term-link-confirm");
  const label = document.createElement("span");
  label.className = "kb-term-phone__linkurl";
  label.textContent = url;
  const mk = (text: string, id: string, fn: () => void): HTMLButtonElement => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "kb-term-phone__btn";
    b.setAttribute("data-testid", id);
    b.textContent = text;
    b.addEventListener("click", fn);
    return b;
  };
  const close = (): void => row.remove();
  row.append(
    label,
    mk("Open", "kb-term-link-open", () => {
      close();
      onOpen();
    }),
    mk("Cancel", "kb-term-link-cancel", close),
  );
  host.appendChild(row);
  return close;
}

/** The buffer line under a point, only on the normal screen (Read walks `buffer.normal`). */
function pressedBufferLine(term: ScrollTerm, x: number, y: number): number | null {
  const screen = term.element?.querySelector(".xterm-screen");
  const cols = term.cols ?? 0;
  if (!screen || cols <= 0 || term.buffer.normal !== term.buffer.active) return null;
  const cell = cellAt(x, y, screen.getBoundingClientRect(), cols, term.rows);
  return cell ? term.buffer.active.viewportY + cell.row : null;
}

export function usePhoneScroller(args: PhoneScrollerArgs): void {
  const { term, wrap, viewport } = args;
  const longPressRef = useRef(args.onLongPress);
  const activityRef = useRef(args.onActivity);
  const fontRef = useRef(args.onFont);
  fontRef.current = args.onFont;
  const idLinksRef = useRef(args.idLinks);
  idLinksRef.current = args.idLinks;
  const tapFocusRef = useRef(args.onTapFocus);
  tapFocusRef.current = args.onTapFocus;
  const manualRef = useRef(args.onManual);
  manualRef.current = args.onManual;
  const altInputRef = useRef(args.onAltInput);
  altInputRef.current = args.onAltInput;
  const altStateRef = useRef(args.altState);
  altStateRef.current = args.altState;
  const agentOnAltRef = useRef(args.agentOnAlt);
  agentOnAltRef.current = args.agentOnAlt;
  const tapFocusOn = args.onTapFocus !== undefined;
  const focusOn = args.focusOn ?? "click";
  longPressRef.current = args.onLongPress;
  activityRef.current = args.onActivity;

  useEffect(() => {
    if (!term || !wrap || !viewport) return;
    const ptrs = new Map<number, { x: number; y: number }>();
    let drag: Drag | null = null;
    let pinch: { d0: number; startFont: number } | null = null;
    let acc = 0;
    let altKeyAcc = 0;
    /** ALTSCREEN1: the last touch point, where a wheel report lands. */
    let lastPt = { x: 0, y: 0 };
    let raf = 0;
    let pressTimer: ReturnType<typeof setTimeout> | null = null;
    let closeConfirm: (() => void) | null = null;
    /** When a still tap off any URL armed the click (null = not armed). */
    let tapArmedAt: number | null = null;
    /** This touch opened a picture: the click that would follow it must not land on the viewer. */
    let openedPicture = false;
    const dismissConfirm = (): void => {
      closeConfirm?.();
      closeConfirm = null;
    };

    const clearPress = (): void => {
      if (pressTimer !== null) {
        clearTimeout(pressTimer);
        pressTimer = null;
      }
    };
    const stopMomentum = (): void => {
      if (raf) {
        cancelAnimationFrame(raf);
        raf = 0;
      }
    };
    const activity = (): void => activityRef.current?.();

    /** The alternate-screen state when the scroller is wired to hand bytes to the program, else null. */
    const altNow = (): AltState | null => {
      if (!altInputRef.current) return null;
      const st = altStateRef.current?.();
      return st && st.alt ? st : null;
    };
    const screenCell = (x: number, y: number): { col: number; row: number } => {
      const screen = term.element?.querySelector(".xterm-screen");
      const cols = term.cols ?? 80;
      const hit = screen ? cellAt(x, y, screen.getBoundingClientRect(), cols, term.rows) : null;
      return hit ? { col: hit.x, row: hit.row + 1 } : { col: Math.ceil(cols / 2), row: Math.ceil(term.rows / 2) };
    };
    /** ALTSCREEN1: finger travel dy on the alternate screen goes to the program, never to scrollLines. */
    const applyAltDy = (dy: number, st: AltState): boolean => {
      const send = altInputRef.current;
      if (!send) return false;
      const step = accumulateLines(acc, dy, measureCellHeight(term));
      acc = step.acc;
      if (step.lines === 0) return true;
      // Finger down (lines > 0) reveals earlier content: wheel up / PgUp.
      const up = step.lines > 0;
      if (wantsWheelReports(st) && st.sgr) {
        const { col, row } = screenCell(lastPt.x, lastPt.y);
        const n = Math.min(Math.abs(step.lines), 8);
        for (let i = 0; i < n; i += 1) send(sgrWheel(up, col, row, term.cols ?? 80, term.rows));
      } else {
        // No mouse: a page key per half screen of travel (the lines stay carried).
        const page = Math.max(1, Math.floor(term.rows / 2));
        altKeyAcc += step.lines;
        while (Math.abs(altKeyAcc) >= page) {
          send(altKeyAcc > 0 ? PGUP : PGDN);
          altKeyAcc += altKeyAcc > 0 ? -page : page;
        }
      }
      activity();
      return true;
    };

    /** Scroll by finger travel dy; false when the view did not move. */
    const applyDy = (dy: number): boolean => {
      const alt = altNow();
      if (alt) return applyAltDy(dy, alt);
      const step = accumulateLines(acc, dy, measureCellHeight(term));
      acc = step.acc;
      if (step.lines === 0) return true;
      const before = term.buffer.active.viewportY;
      term.scrollLines(-step.lines);
      activity();
      return term.buffer.active.viewportY !== before;
    };

    const startMomentum = (v0: number): void => {
      manualRef.current?.();
      let v = v0;
      let last = performance.now();
      const tick = (): void => {
        const now = performance.now();
        const dt = now - last;
        last = now;
        v = momentumStep(v, dt);
        const moved = applyDy(v * dt);
        if (moved) manualRef.current?.();
        raf = Math.abs(v) > STOP_V && moved ? requestAnimationFrame(tick) : 0;
      };
      raf = requestAnimationFrame(tick);
    };

    const dist = (): number => {
      const [a, b] = [...ptrs.values()];
      return a && b ? Math.hypot(a.x - b.x, a.y - b.y) : 0;
    };

    const onDown = (e: PointerEvent): void => {
      ptrs.set(e.pointerId, { x: e.clientX, y: e.clientY });
      lastPt = { x: e.clientX, y: e.clientY };
      try {
        viewport.setPointerCapture(e.pointerId);
      } catch {
        // synthetic pointers have no active pointer to capture
      }
      const coasting = raf !== 0;
      stopMomentum();
      clearPress();
      dismissConfirm();
      tapArmedAt = null;
      openedPicture = false;
      if (ptrs.size === 1) {
        drag = {
          x0: e.clientX,
          y0: e.clientY,
          lx: e.clientX,
          ly: e.clientY,
          t0: performance.now(),
          noTap: coasting,
          axis: null,
          samples: [{ t: performance.now(), y: e.clientY }],
        };
        acc = 0;
        altKeyAcc = 0;
        pressTimer = setTimeout(() => {
          pressTimer = null;
          if (drag && drag.axis === null && ptrs.size === 1) {
            drag.noTap = true;
            // Read opens centred on this row (only meaningful on the normal screen).
            const hit = pressedBufferLine(term, drag.x0, drag.y0);
            setPressedLine(hit);
            longPressRef.current();
          }
        }, LONG_PRESS_MS);
      } else if (ptrs.size === 2) {
        drag = null;
        pinch = { d0: dist(), startFont: term.options.fontSize ?? 0 };
      }
    };

    const onMove = (e: PointerEvent): void => {
      if (!ptrs.has(e.pointerId)) return;
      ptrs.set(e.pointerId, { x: e.clientX, y: e.clientY });
      lastPt = { x: e.clientX, y: e.clientY };
      if (pinch && ptrs.size === 2) {
        if (pinch.d0 > 0) {
          manualRef.current?.();
          const px = pinchFont(pinch.startFont, dist() / pinch.d0);
          if (applyFont(term, wrap, px)) {
            fontRef.current?.(px);
            activity();
          }
        }
        return;
      }
      if (!drag) return;
      const now = performance.now();
      if (drag.axis === null) {
        const axis = lockAxis(e.clientX - drag.x0, e.clientY - drag.y0);
        if (axis === null) return;
        drag.axis = axis;
        // Re-base to the START so the lock distance itself is scrolled too.
        drag.lx = drag.x0;
        drag.ly = drag.y0;
        clearPress();
      }
      manualRef.current?.();
      if (drag.axis === "v") {
        applyDy(e.clientY - drag.ly);
        drag.samples.push({ t: now, y: e.clientY });
        trimSamples(drag.samples, now);
      } else {
        wrap.scrollLeft -= e.clientX - drag.lx;
        activity();
      }
      drag.lx = e.clientX;
      drag.ly = e.clientY;
    };

    const onUp = (e: PointerEvent): void => {
      if (!ptrs.has(e.pointerId)) return;
      ptrs.delete(e.pointerId);
      try {
        viewport.releasePointerCapture(e.pointerId);
      } catch {
        // already released
      }
      clearPress();
      if (pinch) {
        if (ptrs.size < 2) pinch = null;
        return;
      }
      if (drag && ptrs.size === 0) {
        const d = drag;
        drag = null;
        // A browser-cancelled gesture is not a tap and never flings.
        if (e.type === "pointercancel") return;
        if (!d.noTap && d.axis === null && isStillTap(e.clientX - d.x0, e.clientY - d.y0, performance.now() - d.t0)) {
          // A tap on a picture opens it and asks for no keyboard. The program still gets its click,
          // as it does from a mouse.
          openedPicture = openPictureAt(term.element, e.clientX, e.clientY);
          // ALTSCREEN1: with the mouse on, a tap on the alternate screen is the program's click,
          // not a link open (the long-press timer did not fire, so this is not a Read press), unless the
          // program is the agent.
          const alt = altNow();
          if (alt && alt.mouse !== "none" && alt.sgr) {
            if (agentOnAltRef.current === true && !openedPicture && tapAt(e.clientX, e.clientY)) return;
            const { col, row } = screenCell(e.clientX, e.clientY);
            altInputRef.current?.(sgrClick(col, row, term.cols ?? 80, term.rows));
            if (tapFocusOn && !openedPicture) {
              if (focusOn === "pointerup") tapFocusRef.current?.();
              else tapArmedAt = performance.now();
            }
            return;
          }
          if (!openedPicture && !tapAt(e.clientX, e.clientY) && tapFocusOn) {
            if (focusOn === "pointerup") tapFocusRef.current?.();
            else tapArmedAt = performance.now();
          }
          return;
        }
        if (d.axis === "v") {
          const r = releaseVelocity(d.samples, performance.now());
          if (r.fling) startMomentum(r.v);
        }
      }
    };

    /** A still tap: open the URL under it (a wrapped one is confirmed whole first). Never sent to the pty. */
    const tapAt = (x: number, y: number): boolean => {
      // A URL first; else (TERMLINKS) an id token, opened in a new tab.
      const url = linkAtPoint(term, x, y);
      const idCtx = idLinksRef.current?.();
      const id = url || !idCtx ? null : idLinkAtPoint(term, x, y, idCtx);
      const link = url ?? id;
      if (!link) return false;
      const go = (): void => (id ? openInApp(id.go, window) : openExternal(link.url, window));
      if (!linkSpansRows(link)) {
        go();
        return true;
      }
      closeConfirm = showLinkConfirm(wrap.parentElement ?? wrap, id ? id.label : link.url, go);
      return true;
    };

    // PHIN0: the click that follows a still tap raises the keyboard (Firefox on
    // Android only grants the IME from a click, not from pointerup).
    const onClick = (): void => {
      const at = tapArmedAt;
      tapArmedAt = null;
      if (at !== null && performance.now() - at <= TAP_FOCUS_WINDOW_MS) tapFocusRef.current?.();
    };

    // xterm 6.0.0 has its own touch path; a real touch must not scroll twice.
    // With tap-to-focus on, preventDefault is NOT called: it cancels the
    // synthesized click, and `touch-action:none` already stops browser scrolling.
    // A touch that opened a picture is cancelled for that very reason: its mouse
    // events would move the focus first and then press what the viewer shows there.
    const swallow = (e: Event): void => {
      e.stopPropagation();
      if ((!tapFocusOn || openedPicture) && e.cancelable) e.preventDefault();
    };

    viewport.addEventListener("pointerdown", onDown, true);
    viewport.addEventListener("pointermove", onMove, true);
    viewport.addEventListener("pointerup", onUp, true);
    viewport.addEventListener("pointercancel", onUp, true);
    if (tapFocusOn) viewport.addEventListener("click", onClick, true);
    const touchOpts = { capture: true, passive: false } as const;
    for (const t of ["touchstart", "touchmove", "touchend"]) {
      viewport.addEventListener(t, swallow, touchOpts);
    }
    return () => {
      viewport.removeEventListener("pointerdown", onDown, true);
      viewport.removeEventListener("pointermove", onMove, true);
      viewport.removeEventListener("pointerup", onUp, true);
      viewport.removeEventListener("pointercancel", onUp, true);
      viewport.removeEventListener("click", onClick, true);
      for (const t of ["touchstart", "touchmove", "touchend"]) {
        viewport.removeEventListener(t, swallow, touchOpts);
      }
      stopMomentum();
      clearPress();
      dismissConfirm();
    };
  }, [term, wrap, viewport, tapFocusOn, focusOn]);
}
