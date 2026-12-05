// CVPHONE - the Conversation view on the phone: it opens by itself when the
// operator drags the terminal down (scrolls the history up) past K lines, over
// the upper part of `.kb-term-phone__watch`, and four paths bring the live
// terminal back (Back to live, the platform Back request, a send, Read mode).
//
// `useConvViewPanel` is desktop-only (`openConv` refuses on mobile, it measures
// `paneRef`/`hostRef` and is wired to the desktop panel), so the phone has its
// own thin wiring over the same trigger, pin, strip and box math. The view is a
// wrapper `div` OUTSIDE `.kb-term-phone__wrap` (it must not pan with the grid);
// the xterm is never resized, refitted or transformed.
//
// Server reads (the conversation, the live row) start only after the first
// scroll gesture, inside `PhoneConvData`, which is mounted lazily.

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { useConversation } from "../../hooks/useConversation";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import type { ConvGates, ConvTerm } from "../convview/convTerm";
import { isStaleCapture } from "../convview/convState";
import { ConvView } from "../convview/ConvView";
import { prefs as convPrefs, useConvViewPrefs } from "../convview/convViewPrefs";
import { overlayBox } from "../convview/overlayBox";
import { findRuleRow, MIN_VIEW_ROWS, stripRowsFor } from "../convview/stripRows";
import { useConvViewPin } from "../convview/useConvViewPin";
import { useConvViewTrigger } from "../convview/useConvViewTrigger";
import { CONV_MIN_VIEW_PX, type ConvCloseWhy } from "../convview/useConvViewPanel";

export type PhoneConvCloseWhy = ConvCloseWhy | "send" | "read";

/** The slice of the phone's Terminal this wiring reads beyond the trigger's. */
export interface PhoneConvTerm extends ConvTerm {
  onCursorMove?(cb: () => void): { dispose(): void };
  onResize?(cb: () => void): { dispose(): void };
}

export interface PhoneConvOpts {
  term: PhoneConvTerm | null;
  /** `.kb-term-phone__watch`: the containing block of the overlay. */
  watch: HTMLElement | null;
  mode: "watch" | "read";
  harness: string;
  termId: string;
  sid: string | undefined;
  presumed: boolean;
}

interface Geo {
  /** px from the watch top to the view top. */
  top: number;
  height: number;
  stripRows: number;
  cellPx: number;
  maxStrip: number;
}

interface ConvData {
  eligible: boolean;
  blocked: boolean;
  stale: boolean;
}

const NO_DATA: ConvData = { eligible: false, blocked: false, stale: false };

/** Renders nothing: reads the conversation and the live row, reports what the gates need. */
function PhoneConvData(p: { sid: string; onData: (d: ConvData) => void }): null {
  const q = useConversation(p.sid);
  const { rows } = useLiveSessions();
  const res = q.data;
  const eligible = res?.kind === "ok";
  const gen = res?.kind === "ok" ? res.conversation.capture_gen : undefined;
  const row = rows.find((r) => r.session_id === p.sid);
  const blocked = !!row?.blocked;
  const stale = isStaleCapture(row, gen);
  const { onData } = p;
  useEffect(() => {
    onData({ eligible, blocked, stale });
  }, [eligible, blocked, stale, onData]);
  return null;
}

/**
 * The view's box inside the watch, or null (raw scrolling). Pure over measured
 * rects: `screen` is the `.xterm-screen` rect, `watch` the watch rect.
 */
export function phoneConvBox(i: {
  watch: { top: number; height: number };
  screen: { top: number; height: number };
  rows: number;
  stripRows: number;
  floorRows: number;
}): { top: number; height: number } | null {
  const box = overlayBox({
    paneRect: i.watch,
    screenRect: i.screen,
    rows: i.rows,
    stripRows: i.stripRows,
    minViewPx: CONV_MIN_VIEW_PX,
    floorRows: i.floorRows,
  });
  if (!box) return null;
  // The grid can be taller than the watch (its top rows are clipped: the screen
  // top is negative) or shorter (it sits at the watch bottom): the view spans
  // the intersection, from the screen top (never above the watch top) down to the strip.
  const top = Math.max(0, i.screen.top - i.watch.top);
  const height = Math.min(box.height, i.watch.height) - top;
  if (!(height >= CONV_MIN_VIEW_PX)) return null;
  return { top, height };
}

export function usePhoneConvView(o: PhoneConvOpts): {
  /** Rendered as the last child of the watch div. */
  view: ReactNode;
  /** A manual drag was seen: start the lazy reads and arm the trigger. */
  arm: () => void;
  close: (why: PhoneConvCloseWhy) => void;
  open: boolean;
} {
  const { term, watch, mode, harness, termId, sid, presumed } = o;
  const saved = useConvViewPrefs();
  const rawOn = saved.raw.has(termId);
  const stripRef = useRef<number | null>(null);
  stripRef.current = saved.strip;
  const termRef = useRef<PhoneConvTerm | null>(null);
  // A partial fake (a test, a half-built Terminal) never reaches the trigger.
  termRef.current =
    term && typeof term.onScroll === "function" && typeof term.scrollToBottom === "function" && term.buffer?.active ? term : null;
  const watchRef = useRef(watch);
  watchRef.current = watch;

  const [probe, setProbe] = useState(false);
  const probeRef = useRef(false);
  const startProbe = useCallback((): void => {
    if (probeRef.current) return;
    probeRef.current = true;
    setProbe(true);
  }, []);
  const [data, setData] = useState<ConvData>(NO_DATA);
  const onData = useCallback(
    (d: ConvData): void => setData((p) => (p.eligible === d.eligible && p.blocked === d.blocked && p.stale === d.stale ? p : d)),
    [],
  );
  const gatesRef = useRef<ConvGates>({ raw: false, ineligible: true, blocked: false, stale: false, harnessOk: false });
  gatesRef.current = { raw: rawOn, ineligible: !data.eligible, blocked: data.blocked, stale: data.stale, harnessOk: harness === "claude" };

  const openRef = useRef(false);
  const [open, setOpen] = useState(false);
  const [geo, setGeo] = useState<Geo | null>(null);

  /** The geometry the view would have right now, or null (raw scrolling then). */
  const measure = (): Geo | null => {
    const t = termRef.current;
    const w = watchRef.current;
    const screen = t?.element?.querySelector<HTMLElement>(".xterm-screen");
    if (!t || !w || !screen) return null;
    const buf = t.buffer.active;
    if (buf.type !== "normal") return null;
    const rows = t.rows;
    const ruleRow = findRuleRow(buf, rows);
    const strip = stripRowsFor({ rows, cursorY: buf.cursorY, ruleRow, dragged: stripRef.current, floorOn: ruleRow !== null });
    if (strip === null) return null;
    const sr = screen.getBoundingClientRect();
    const wr = w.getBoundingClientRect();
    const box = phoneConvBox({
      watch: wr,
      screen: sr,
      rows,
      stripRows: strip,
      floorRows: ruleRow !== null ? rows - ruleRow : 0,
    });
    if (!box) return null;
    const half = Math.floor(rows / 2);
    return {
      top: box.top,
      height: box.height,
      stripRows: strip,
      cellPx: sr.height / rows,
      maxStrip: Math.min(rows - MIN_VIEW_ROWS, Math.max(half, strip)),
    };
  };

  const close = (why: PhoneConvCloseWhy): void => {
    if (!openRef.current) return;
    openRef.current = false;
    setOpen(false);
    setGeo(null);
    trigger.noteClosed();
    // The Raw peek holds auto-open off until the operator scrolls to the bottom themselves; every
    // other close is satisfied at once (the pin left the xterm at the bottom).
    if (why !== "peek") {
      const b = termRef.current?.buffer.active;
      if (b && b.viewportY >= b.baseY) trigger.noteAtBottom();
    }
  };
  const closeRef = useRef(close);
  closeRef.current = close;

  /** Open the view; false = declined (no geometry, no session, already open). */
  const openConv = (): boolean => {
    const t = termRef.current;
    if (!t || !sid || openRef.current) return false;
    const g = measure();
    if (!g) return false;
    openRef.current = true;
    setGeo(g);
    setOpen(true);
    // A scroll issued inside xterm's own onScroll handler is overwritten by the outer one: defer.
    queueMicrotask(() => trigger.noteProgrammatic(() => termRef.current?.scrollToBottom()));
    return true;
  };

  const trigger = useConvViewTrigger({
    termRef,
    scopeEl: watch ? (watch.closest<HTMLElement>("[data-kb-term-root]") ?? watch) : null,
    enabled: mode === "watch" && term !== null && termRef.current !== null,
    onOpen: () => openConv(),
    gates: () => {
      // A gesture that would otherwise open it starts the eligibility read (claude only).
      if (harness === "claude" && !rawOn && sid) startProbe();
      return gatesRef.current;
    },
    bindKey: term,
  });
  useConvViewPin(termRef, open, trigger.noteProgrammatic, term);

  const arm = useCallback((): void => {
    if (harness === "claude" && sid && !rawOn) startProbe();
    trigger.arm();
  }, [harness, sid, rawOn, startProbe, trigger]);

  // Close paths that are state, not events.
  useEffect(() => {
    if (rawOn) closeRef.current("raw");
  }, [rawOn]);
  useEffect(() => {
    if (mode === "read") closeRef.current("read");
  }, [mode]);
  const prevBlocked = useRef(false);
  useEffect(() => {
    if (data.blocked && !prevBlocked.current) closeRef.current("blocked");
    prevBlocked.current = data.blocked;
  }, [data.blocked]);
  // Android Back: registered when the view opens, i.e. AFTER the Sheet's watcher, so it closes first.
  useCloseRequest(open, () => closeRef.current("back"));

  // While open the box follows the watch and the screen resizing (the soft keyboard shrinks the
  // watch through --kb-term-vvh), the visual viewport, the prompt box growing and a grid change.
  useEffect(() => {
    const t = termRef.current;
    if (!open || !t) return;
    const screen = t.element?.querySelector<HTMLElement>(".xterm-screen") ?? null;
    let raf = 0;
    const run = (): void => {
      raf = 0;
      if (!openRef.current) return;
      const g = measure();
      if (!g) {
        closeRef.current("geometry");
        return;
      }
      setGeo((p) =>
        p && p.top === g.top && p.height === g.height && p.stripRows === g.stripRows && p.cellPx === g.cellPx && p.maxStrip === g.maxStrip ? p : g,
      );
    };
    const schedule = (): void => {
      if (raf) return;
      raf = -1;
      const id = window.requestAnimationFrame(run);
      // A synchronous callback already reset `raf`: keep it that way.
      if (raf === -1) raf = id;
    };
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(schedule);
    if (ro) {
      if (watch) ro.observe(watch);
      if (screen) ro.observe(screen);
    }
    const vv = window.visualViewport;
    vv?.addEventListener("resize", schedule);
    const cursor = t.onCursorMove?.(schedule);
    const resize = t.onResize?.(schedule);
    schedule();
    return () => {
      ro?.disconnect();
      vv?.removeEventListener("resize", schedule);
      cursor?.dispose();
      resize?.dispose();
      if (raf > 0) window.cancelAnimationFrame(raf);
    };
    // `measure` reads refs only; `term` re-binds after a re-created Terminal.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, watch, term]);
  useEffect(() => {
    if (!openRef.current) return;
    const g = measure();
    if (!g) closeRef.current("geometry");
    else setGeo(g);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [saved.strip]);

  const view: ReactNode =
    probe && sid ? (
      <>
        <PhoneConvData sid={sid} onData={onData} />
        {open && geo ? (
          <div className="kb-term-phone__conv" data-testid="kb-term-phone-conv" style={{ top: geo.top, height: geo.height }}>
            <ConvView
              sid={sid}
              presumed={presumed}
              harness={harness}
              termId={termId}
              rows={term?.rows ?? 0}
              stripRows={geo.stripRows}
              onStripRows={(n: number): void => convPrefs.setStrip(n)}
              onClose={(): void => closeRef.current("back")}
              height={geo.height}
              cellPx={geo.cellPx}
              maxStripRows={geo.maxStrip}
              onRawScrollback={(): void => closeRef.current("peek")}
              // term.focus() is a no-op on the phone (the proxy owns the keyboard): nothing to give back.
              onFocusTerm={(): void => undefined}
            />
          </div>
        ) : null}
      </>
    ) : null;

  return { view, arm, close, open };
}
