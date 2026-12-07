// CVVIEW - the Conversation view: what the operator reads when they scroll the
// terminal up. A presentation layer over `GET /api/sessions/{sid}/view` windows,
// `/files` and `/commits`; it adds no route, no stream and no persisted
// conversation text. Positioned by the panel (`position: absolute` over the upper
// part of `.kb-term__pane`, a sibling of `.kb-term__view`), never inside xterm.
//
// Mounted only while open: the turns observer, the files/commits queries and the
// live-row read all start with the first open.

import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type MouseEvent,
  type ReactElement,
  type ReactNode,
} from "react";
import { useConvTurns } from "../../hooks/useConvTurns";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useSessionCommits, useSessionFiles } from "../../hooks/useSessionRefs";
import { freshnessText, LIVE_CAPTURE_HINT } from "../rail/conversationRows";
import { ConvHighlightContext, keepFocus, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewDivider } from "./ConvViewDivider";
import { ConvViewFind } from "./ConvViewFind";
import { ConvViewList, type ConvListHandle, type ConvPlace } from "./ConvViewList";
import { countByKind, groupTurns, KIND_CHIPS, KIND_LABELS, type ChipKind } from "./convKinds";
import { EMPTY_CTX, type LinkCtx } from "./convLinks";
import { STALLED_LABEL, STALLED_TITLE } from "../../lib/liveSessionLanes";
import { BLOCKED_FOOTER, CONV_COMPACT_BELOW_PX, footerKind, statesFromPrefs, STALE_CAPTURE_SECS, WORKING_BANNER, wheelDeltaPx } from "./convState";
import { prefs, useConvViewPrefs } from "./convViewPrefs";
import { TERM_FONT_FAMILY } from "../fonts";
import { readTermFontPx, useConvTheme } from "./convTheme";
import { createOverscrollGate } from "./overscrollGate";
import { heldCount } from "./mergeTurns";
import "./convview.css";

export { ConvHighlightContext, STALE_CAPTURE_SECS };
export type { ConvHighlight };

export interface ConvViewHandle {
  /** Scroll the turn into view; false when it is not loaded. */
  jumpTo(turnId: string): boolean;
  /** The strip forwards its wheel here (CSS px): the list scrolls and the over-scroll gate hears it. */
  forwardWheel(deltaYPx: number): void;
  scrollToEnd(): void;
}

export interface ConvViewProps {
  sid: string;
  presumed: boolean;
  harness: string;
  termId: string;
  /** The xterm grid rows (the strip is counted in them). */
  rows: number;
  stripRows: number;
  onStripRows(rows: number): void;
  onClose(): void;
  toolbarSlot?: ReactNode;
  /** The view's height in px (`overlayBox`). */
  height: number;
  /** One grid row in px, for the divider. */
  cellPx: number;
  /** The divider's maximum strip, in rows. */
  maxStripRows: number;
  /** One-shot peek at the raw scrollback: the panel closes the view and holds auto-open off. */
  onRawScrollback(): void;
  /** Give the keyboard back to the terminal (after a click that selected nothing). */
  onFocusTerm(): void;
  /**
   * CVPHONE2: the phone's view. Adds the compact mode below CONV_COMPACT_BELOW_PX, the no-blur mousedown guard
   * and hides the strip divider (the phone's strip is always the prompt box floor). Absent = the desktop view,
   * unchanged.
   */
  phone?: boolean;
}

// The remembered place per terminal: a turn id plus an offset, in memory only,
// kept until a new capture lands (the gen differs).
const places = new Map<string, ConvPlace & { gen: string }>();
export function clearConvPlaces(): void {
  places.clear();
}

function useNow(everyMs: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const h = window.setInterval(() => setNow(Date.now()), everyMs);
    return () => window.clearInterval(h);
  }, [everyMs]);
  return now;
}

export const ConvView = forwardRef<ConvViewHandle, ConvViewProps>(function ConvView(props, ref): ReactElement {
  const { sid, termId, onClose } = props;
  const turns = useConvTurns(sid, { enabled: true });
  // CVPERF: the link lists decorate text only; they start once the first window is in hand so the
  // turns request has the connection to itself (a phone on mobile data).
  const refsOn = turns.value !== undefined;
  const files = useSessionFiles(sid, refsOn);
  const commits = useSessionCommits(sid, refsOn);
  const { rows: liveRows } = useLiveSessions();
  const live = liveRows.find((r) => r.session_id === sid);
  const stored = useConvViewPrefs();
  const states = useMemo(() => statesFromPrefs(stored.kinds), [stored.kinds]);
  const now = useNow(30_000);
  const listRef = useRef<ConvListHandle | null>(null);
  const [atEnd, setAtEnd] = useState(true);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [highlight, setHighlight] = useState<ConvHighlight>(NO_HIGHLIGHT);
  const gate = useMemo(() => createOverscrollGate(), []);

  // CVLOOK: the view wears the terminal's colours and its font size (the xterm underneath).
  const rootRef = useRef<HTMLDivElement | null>(null);
  const themeVars = useConvTheme(rootRef);
  const [fontPx, setFontPx] = useState<number | null>(null);
  useLayoutEffect(() => {
    setFontPx(readTermFontPx(rootRef.current));
  }, [props.cellPx, props.height]);
  const rootStyle = useMemo<CSSProperties>(
    () => ({
      ...themeVars,
      fontFamily: TERM_FONT_FAMILY,
      ...(fontPx !== null ? ({ "--kbcv-font-size": `${fontPx}px` } as CSSProperties) : {}),
      height: props.height,
    }),
    [themeVars, fontPx, props.height],
  );

  const captureGen = turns.value?.captureGen ?? "";
  const captureGenRef = useRef(captureGen);
  captureGenRef.current = captureGen;

  const grouped = useMemo(() => {
    const all = (turns.value?.windows ?? []).flatMap((w) => w.turns);
    return groupTurns(all);
  }, [turns.value]);
  const counts = useMemo(() => countByKind(grouped.blocks), [grouped.blocks]);

  const linkCtx = useMemo<LinkCtx>(() => {
    const f = files.data;
    const c = commits.data;
    if (!f?.length && !c?.length) return EMPTY_CTX;
    const fileMap: LinkCtx["files"] = new Map();
    for (const x of f ?? []) fileMap.set(x.path, x);
    const shas = new Set<string>();
    const subjects = new Map<string, string>();
    for (const x of c ?? []) {
      const sha = x.sha_full ?? x.sha;
      if (!sha) continue;
      shas.add(sha);
      if (x.subject) subjects.set(sha, x.subject);
    }
    return { files: fileMap, commits: shas, commitSubjects: subjects };
  }, [files.data, commits.data]);

  const kind = footerKind(live, captureGen);
  const working = kind === "working";

  const feedWheel = useCallback(
    (dy: number): void => {
      if (listRef.current?.isAtEnd()) gate.atEnd();
      else gate.reset();
      if (gate.wheel(dy)) onClose();
    },
    [gate, onClose],
  );

  useImperativeHandle(
    ref,
    () => ({
      jumpTo: (id: string) => listRef.current?.jumpTo(id) ?? false,
      forwardWheel: (dy: number) => {
        listRef.current?.scrollByPx(dy);
        feedWheel(dy);
      },
      scrollToEnd: () => listRef.current?.scrollToEnd(),
    }),
    [feedWheel],
  );

  // A wheel over the view itself scrolls natively; the gate only listens.
  useEffect(() => {
    const el = listRef.current?.scroller();
    if (!el) return;
    const onWheel = (e: WheelEvent): void => {
      feedWheel(wheelDeltaPx(e, el.clientHeight || 400));
    };
    el.addEventListener("wheel", onWheel, { passive: true });
    return () => el.removeEventListener("wheel", onWheel);
  }, [feedWheel]);

  useEffect(() => {
    if (atEnd) gate.atEnd();
    else gate.reset();
  }, [atEnd, gate]);

  const onPlace = useCallback(
    (p: ConvPlace): void => {
      if (listRef.current?.isAtEnd()) places.delete(termId);
      else places.set(termId, { ...p, gen: captureGenRef.current });
    },
    [termId],
  );
  const saved = places.get(termId);
  const place = saved && saved.gen === captureGen ? { turnId: saved.turnId, offset: saved.offset } : null;

  const toggleKind = (k: ChipKind): void => {
    prefs.setKinds({ ...stored.kinds, [k]: states[k] === "open" ? "folded" : "open" });
  };

  const onLoadOlder = (): void => {
    setLoadingOlder(true);
    void turns
      .loadOlder()
      .catch(() => undefined)
      .finally(() => setLoadingOlder(false));
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.key !== "Escape") return;
    const t = e.target as HTMLElement;
    // Esc in the find input is the find's own (it closes find first).
    if (t.tagName === "INPUT" || t.tagName === "TEXTAREA") return;
    onClose();
  };

  // CVPHONE2: a tap on plain text must not move focus off the typing proxy (the soft keyboard would drop and
  // the box re-measure). Inputs, buttons and links keep their default; a long press still selects (touch
  // selection is not a mousedown default).
  const onMouseDown = props.phone
    ? (e: MouseEvent<HTMLDivElement>): void => {
        const t = e.target;
        if (t instanceof Element && t.closest("input, textarea, [contenteditable], button, a")) return;
        e.preventDefault();
      }
    : undefined;

  const onMouseUp = (): void => {
    const sel = window.getSelection();
    if (sel && !sel.isCollapsed) return;
    const a = document.activeElement;
    if (a && (a.tagName === "INPUT" || a.tagName === "TEXTAREA")) return;
    props.onFocusTerm();
  };

  const total = turns.total;
  const canLoadOlder = turns.loadedFrom !== undefined && turns.loadedFrom > 0 && heldCount(turns.value) < total;
  const failed = turns.query.isError;
  const empty = !failed && !turns.query.isPending && grouped.blocks.length === 0;

  let footerText: string;
  if (kind === "blocked") footerText = BLOCKED_FOOTER;
  else if (kind === "working") footerText = live?.last_line ? `In progress: ${live.last_line}` : "In progress";
  else if (kind === "stalled") footerText = `${STALLED_LABEL} ${live?.last_line ?? ""}`.trim();
  else footerText = freshnessText(captureGen, now);

  return (
    <ConvHighlightContext.Provider value={highlight}>
      <div
        className="kb-convview"
        data-kb-convview=""
        data-kb-wheel-own=""
        data-testid="convview"
        data-harness={props.harness}
        {...(props.phone ? { "data-phone": "" } : {})}
        {...(props.phone && props.height < CONV_COMPACT_BELOW_PX ? { "data-compact": "" } : {})}
        role="region"
        aria-label="Conversation"
        ref={rootRef}
        style={rootStyle}
        onKeyDown={onKeyDown}
        onMouseDown={onMouseDown}
        onMouseUp={onMouseUp}
      >
        <div className="kb-convview__bar" data-testid="convview-bar">
          <div className="kb-convview__chips" role="group" aria-label="Show by kind">
            {KIND_CHIPS.map((k) => (
              <button
                key={k}
                type="button"
                className="kb-convview__chip kb-convview__chip--kind"
                data-testid={`convview-kind-${k}`}
                data-kb-chip={k}
                aria-pressed={states[k] === "open"}
                title={`${KIND_LABELS[k]}: ${states[k] === "open" ? "open" : "folded"}. Click to ${states[k] === "open" ? "fold" : "open"} them all.`}
                onMouseDown={keepFocus}
                onClick={() => toggleKind(k)}
              >
                {KIND_LABELS[k]} <span className="kb-convview__count">{counts[k]}</span>
              </button>
            ))}
          </div>
          <div className="kb-convview__findslot">
            <ConvViewFind sid={sid} onHighlight={setHighlight} jumpTo={(id: string) => listRef.current?.jumpTo(id) ?? false} />
            {props.toolbarSlot}
          </div>
          <button
            type="button"
            className="kb-convview__btn kb-convview__btn--raw"
            data-testid="convview-raw-scrollback"
            aria-label="Raw scrollback"
            title="Close the view and scroll the terminal's own history"
            onMouseDown={keepFocus}
            onClick={props.onRawScrollback}
          >
            <svg className="kb-convview__ico" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" focusable="false">
              <rect x="2.5" y="2.5" width="11" height="11" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
              <path d="M5 6l2 2-2 2M8.5 10.5H11" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            <span className="kb-convview__lbl">Raw scrollback</span>
          </button>
          <button
            type="button"
            className="kb-convview__btn kb-convview__btn--primary"
            data-testid="convview-back"
            onMouseDown={keepFocus}
            onClick={onClose}
          >
            Back to live
          </button>
        </div>
        {working ? (
          <p className="kb-convview__banner" data-testid="convview-banner" role="status">
            {WORKING_BANNER}{" "}
            <button
              type="button"
              className="kb-convview__linkbtn"
              data-testid="convview-banner-raw"
              onMouseDown={keepFocus}
              onClick={props.onRawScrollback}
            >
              Show raw scrollback.
            </button>
          </p>
        ) : null}
        {failed ? (
          <div className="kb-convview__card" data-testid="convview-error">
            <p>Could not load the conversation.</p>
            <button
              type="button"
              className="kb-convview__btn"
              data-testid="convview-retry"
              onMouseDown={keepFocus}
              onClick={() => void turns.query.refetch()}
            >
              Retry
            </button>
          </div>
        ) : null}
        {empty ? (
          <p className="kb-convview__note kb-convview__empty" data-testid="convview-empty">
            No turns captured yet.
          </p>
        ) : null}
        <ConvViewList
          ref={listRef}
          blocks={grouped.blocks}
          hiddenSubagent={grouped.hiddenSubagentTurns}
          visibleCount={grouped.visibleTurns}
          total={total}
          canLoadOlder={canLoadOlder}
          loadingOlder={loadingOlder}
          onLoadOlder={onLoadOlder}
          states={states}
          linkCtx={linkCtx}
          presumed={props.presumed}
          place={place}
          onPlace={onPlace}
          onAtEnd={setAtEnd}
        />
        {/* CVLOOK2: one in-flow row under the list, the same height in both states: the Latest pill
            while the list is not at its end, the return hint at its end. It never overlays the
            scroller, so it cannot cover a row (the row IS the reserved clearance). */}
        <div className="kb-convview__tail" data-testid="convview-tail">
          {!atEnd ? (
            <button
              type="button"
              className="kb-convview__latest"
              data-testid="convview-latest"
              onMouseDown={keepFocus}
              onClick={() => listRef.current?.scrollToEnd()}
            >
              <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
                <path d="M3.5 6L8 10.5 12.5 6" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              Latest
            </button>
          ) : (
            <p className="kb-convview__hint kb-convview__caption" data-testid="convview-hint" aria-hidden="true">
              keep scrolling to return to live
            </p>
          )}
        </div>
        <p
          className={`kb-convview__footer${kind === "stale" ? " kb-convview__footer--stale" : ""}`}
          data-testid="convview-footer"
          data-state={kind}
          title={kind === "stalled" ? STALLED_TITLE : undefined}
        >
          {footerText}
          {kind === "idle" || kind === "stale" ? <span className="kb-convview__hintcap"> {LIVE_CAPTURE_HINT}</span> : null}
        </p>
        {props.phone ? null : (
          <ConvViewDivider
            stripRows={props.stripRows}
            cellPx={props.cellPx}
            max={props.maxStripRows}
            onChange={props.onStripRows}
          />
        )}
      </div>
    </ConvHighlightContext.Provider>
  );
});
