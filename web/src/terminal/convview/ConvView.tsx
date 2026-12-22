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
  memo,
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
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";
import { useConvTail } from "../../hooks/useConvTail";
import { useConvTurns } from "../../hooks/useConvTurns";
import { useConvSubagents } from "../../hooks/useConvSubagents";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useSessionCommits, useSessionFiles } from "../../hooks/useSessionRefs";
import { captureFailureText, freshnessText, LIVE_CAPTURE_HINT } from "../rail/conversationRows";
import { ConvFullContext } from "./ConvToolLine";
import { ConvHighlightContext, keepFocus, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvSubagents } from "./ConvSubagents";
import { ConvViewDivider } from "./ConvViewDivider";
import { ConvViewFind } from "./ConvViewFind";
import { ConvViewList, type ConvListHandle, type ConvPlace } from "./ConvViewList";
import { countByKind, groupTurns, KIND_CHIPS, kindLabel, type ChipKind } from "./convKinds";
import { useDispatchEnabled } from "../../hooks/useDispatch";
import { EMPTY_CTX, type LinkCtx } from "./convLinks";
import { useConvCodeReader } from "./useConvCodeReader";
import { STALLED_LABEL, STALLED_TITLE } from "../../lib/liveSessionLanes";
import {
  blockedFooter,
  chipCount,
  CONV_COMPACT_BELOW_PX,
  footerKind,
  captureFailure,
  isWorkingRow,
  statesFromPrefs,
  STALE_CAPTURE_SECS,
  WORKING_BANNER,
  WORKING_BANNER_PHONE,
  wheelDeltaPx,
} from "./convState";
import { prefs, useConvViewPrefs } from "./convViewPrefs";
import { TERM_FONT_FAMILY } from "../fonts";
import { readTermFontPx, useConvTheme } from "./convTheme";
import { createOverscrollGate } from "./overscrollGate";
import { heldCount } from "./mergeTurns";
import { mergeTail, newestHeldId, reuseTail, type MergedTail } from "./mergeTail";
import { ConvProvisionalContext } from "./tailContext";
import { gapLine, TAIL_BANNER, tailFooterText } from "./tailText";
import "./convview.css";
import "./convphone.css";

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

type ConvBlocks = ReturnType<typeof groupTurns>["blocks"];

/** How many exchanges lie below the turn the reader is at (0 when that turn is no longer in the list). */
function newerBelow(bs: ConvBlocks, turnId: string): number {
  const idx = bs.findIndex((b) => (b.human ?? b.assistants[0])?.id === turnId);
  return idx < 0 ? 0 : bs.length - 1 - idx;
}

/** The kind chips' glyphs: Mine, Claude, Thinking, Shell, Tools (one icon per verb; Spark is Claude). */
const KIND_ICON: Record<ChipKind, "User" | "Spark" | "Brain" | "Terminal" | "Wrench"> = {
  mine: "User",
  claude: "Spark",
  thinking: "Brain",
  shell: "Terminal",
  tools: "Wrench",
};

function useNow(everyMs: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const h = window.setInterval(() => setNow(Date.now()), everyMs);
    return () => window.clearInterval(h);
  }, [everyMs]);
  return now;
}

// Memoised: the hosts hand it props that keep their identity (`useConvViewPanel`'s `view`), so a
// render of the terminal panel around it (a focus change, a caption, a fit) does not render the view.
export const ConvView = memo(forwardRef<ConvViewHandle, ConvViewProps>(function ConvView(props, ref): ReactElement {
  const { sid, termId, onClose } = props;
  const phone = props.phone === true;
  const compact = phone && props.height < CONV_COMPACT_BELOW_PX;
  const lp = useLongPressLabel();
  const footLp = useLongPressLabel();
  const turns = useConvTurns(sid, { enabled: true });
  // CVPERF: the link lists decorate text only; they start once the first window is in hand so the
  // turns request has the connection to itself (a phone on mobile data).
  const refsOn = turns.value !== undefined;
  const files = useSessionFiles(sid, refsOn);
  const commits = useSessionCommits(sid, refsOn);
  // SUBAG: the session's subagents, read after the first window like the link lists.
  const subagents = useConvSubagents(sid, refsOn);
  const { rows: liveRows } = useLiveSessions();
  const live = liveRows.find((r) => r.session_id === sid);
  const stored = useConvViewPrefs();
  const states = useMemo(() => statesFromPrefs(stored.kinds), [stored.kinds]);
  const now = useNow(30_000);
  const listRef = useRef<ConvListHandle | null>(null);
  const [atEnd, setAtEnd] = useState(true);
  const [loadingOlder, setLoadingOlder] = useState(false);
  // PHUICONV: how many exchanges lie below the reading place (the floating Latest's badge); phone only.
  const [newer, setNewer] = useState(0);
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

  const kind = footerKind(live, captureGen);
  const working = isWorkingRow(live) && kind !== "blocked";
  const capFail = captureFailure(live);

  // TAILSPA: the captured turns, then what the live tail adds (see mergeTail). With the tail off or
  // unavailable the merge is empty and everything below is the capture-only view, unchanged.
  const captured = useMemo(() => (turns.value?.windows ?? []).flatMap((w) => w.turns), [turns.value]);
  const heldNewest = useMemo(() => newestHeldId(captured), [captured]);
  const tail = useConvTail(termId, sid, {
    open: true,
    working,
    // A finished turn no capture holds (stale, or a refused capture) is read once, without a poll.
    catchUp: kind === "stale" || kind === "capture-refused",
    ready: turns.value !== undefined,
    after: heldNewest,
  });
  const prevMerge = useRef<MergedTail | undefined>(undefined);
  const merged = useMemo(() => {
    const m = reuseTail(prevMerge.current, mergeTail(captured, tail.result, { sid }));
    prevMerge.current = m;
    return m;
  }, [captured, tail.result, sid]);
  const tailOn = tail.state === "ok" && tail.result !== undefined;
  const liveTurns = useMemo(() => [...merged.replacements.values(), ...merged.turns], [merged]);
  const grouped = useMemo(() => {
    if (merged.turns.length === 0 && merged.replacements.size === 0) return groupTurns(captured);
    return groupTurns([...captured.map((t) => merged.replacements.get(t.id) ?? t), ...merged.turns]);
  }, [captured, merged]);
  const counts = useMemo(() => countByKind(grouped.blocks), [grouped.blocks]);

  const dispatchOn = useDispatchEnabled();
  // CONVREADER: the declared repo map + code_url of this session's corpus; no kb-code request.
  const { reader: codeReader, reason: noReaderReason } = useConvCodeReader(sid, commits.data, refsOn);
  const linkCtx = useMemo<LinkCtx>(() => {
    const f = files.data;
    const c = commits.data;
    // The id kinds (dispatch act, session UUID) need no file or commit list.
    const ids = { sid, dispatch: { enabled: dispatchOn }, codeReader, noReaderReason };
    if (!f?.length && !c?.length) return { ...EMPTY_CTX, ...ids };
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
    return { files: fileMap, commits: shas, commitSubjects: subjects, ...ids };
  }, [files.data, commits.data, sid, dispatchOn, codeReader, noReaderReason]);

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

  const blocksRef = useRef(grouped.blocks);
  blocksRef.current = grouped.blocks;
  // The last reported reading place: new turns arriving must move the Latest badge without a scroll.
  const lastPlaceRef = useRef<string | null>(null);
  const onPlace = useCallback(
    (p: ConvPlace): void => {
      if (listRef.current?.isAtEnd()) places.delete(termId);
      else places.set(termId, { ...p, gen: captureGenRef.current });
      if (phone) {
        lastPlaceRef.current = p.turnId;
        setNewer(newerBelow(blocksRef.current, p.turnId));
      }
    },
    [termId, phone],
  );
  useEffect(() => {
    if (!phone || lastPlaceRef.current === null) return;
    setNewer(newerBelow(grouped.blocks, lastPlaceRef.current));
  }, [phone, grouped.blocks]);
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
  if (kind === "blocked") footerText = blockedFooter(props.harness);
  else if (kind === "working") footerText = live?.last_line ? `In progress: ${live.last_line}` : "In progress";
  else if (kind === "stalled") footerText = `${STALLED_LABEL} ${live?.last_line ?? ""}`.trim();
  else if (kind === "capture-refused") footerText = captureFailureText(capFail ?? { state: "failed" }, captureGen, now);
  else footerText = freshnessText(captureGen, now);
  footerText = tailFooterText(kind, footerText, tailOn && tail.result ? { asOfUnix: tail.result.asOfUnix } : null, working, Date.now());
  // PHUICONV: the phone's footer is ONE line; the long wording (live capture may be off, the stalled
  // explanation) moves to title and aria-label so nothing it said is lost.
  const footerFull =
    kind === "idle" || kind === "stale" ? `${footerText}. ${LIVE_CAPTURE_HINT}` : kind === "stalled" ? `${footerText}. ${STALLED_TITLE}` : footerText;

  const chips = (
    <div className="kb-convview__chips" role="group" aria-label="Show by kind" key="chips">
      {KIND_CHIPS.map((k) => {
        const open = states[k] === "open";
        const KindIcon = Icon[KIND_ICON[k]];
        const name = kindLabel(k, props.harness);
        const label = `${name}, ${counts[k]}, ${open ? "shown" : "folded"}`;
        if (phone) {
          return (
            <button
              key={k}
              type="button"
              className="kb-convview__chip kb-convview__chip--kind"
              data-testid={`convview-kind-${k}`}
              data-kb-chip={k}
              aria-pressed={open}
              aria-label={label}
              title={label}
              onMouseDown={keepFocus}
              onClick={() => toggleKind(k)}
              {...lp.bind}
            >
              <KindIcon width={18} height={18} aria-hidden="true" focusable={false} />
              <span className="kb-convview__count" data-count={chipCount(counts[k])} aria-hidden="true" />
            </button>
          );
        }
        // DK-TERM-B: the desktop chip is the phone's icon plus a count badge. The kind word stays in the
        // DOM, visually hidden (a word that stops being visible is never removed); the badge is aria-hidden.
        return (
          <button
            key={k}
            type="button"
            className="kb-convview__chip kb-convview__chip--kind kb-convview__chip--icon"
            data-testid={`convview-kind-${k}`}
            data-kb-chip={k}
            aria-pressed={open}
            aria-label={label}
            title={`${name}: ${open ? "open" : "folded"}. Click to ${open ? "fold" : "open"} them all.`}
            onMouseDown={keepFocus}
            onClick={() => toggleKind(k)}
          >
            <KindIcon width={16} height={16} aria-hidden="true" focusable={false} />
            <span className="kb-convview__sr">{name}</span>
            <span className="kb-convview__count kb-convview__count--badge" data-count={chipCount(counts[k])} aria-hidden="true" />
          </button>
        );
      })}
    </div>
  );
  // CVRICH1: desktop only. The phone has its own run fold and shows no toggle.
  const foldWork = (
    <button
      key="foldwork"
      type="button"
      className="kb-convview__chip kb-convview__chip--icon kb-convview__chip--work"
      data-testid="convview-foldwork"
      aria-pressed={stored.foldWork}
      aria-label="Fold work"
      title="Group tool calls and thoughts under one line"
      onMouseDown={keepFocus}
      onClick={() => prefs.setFoldWork(!stored.foldWork)}
    >
      <Icon.Layers width={16} height={16} aria-hidden="true" focusable={false} />
      <span className="kb-convview__sr">Fold work</span>
    </button>
  );
  const findSlot = (
    <div className="kb-convview__findslot" key="find">
      <ConvViewFind
        sid={sid}
        onHighlight={setHighlight}
        jumpTo={(id: string) => listRef.current?.jumpTo(id) ?? false}
        {...(liveTurns.length > 0 ? { liveTurns } : {})}
        {...(phone ? { phone: true } : {})}
      />
      {props.toolbarSlot}
    </div>
  );
  const raw = (
    <button
      key="raw"
      type="button"
      className={`kb-convview__btn kb-convview__btn--raw${phone ? " kb-convview__btn--icon" : ""}`}
      data-testid="convview-raw-scrollback"
      aria-label="Raw scrollback"
      title="Close the view and scroll the terminal's own history"
      onMouseDown={keepFocus}
      onClick={props.onRawScrollback}
      {...(phone ? lp.bind : {})}
    >
      <ConvIcon name="raw" phone={phone} />
      {phone ? null : <span className="kb-convview__sr kb-convview__lbl">Raw scrollback</span>}
    </button>
  );
  const back = (
    <button
      key="back"
      type="button"
      className={`kb-convview__btn kb-convview__btn--primary${phone ? " kb-convview__btn--icon" : ""}`}
      data-testid="convview-back"
      onMouseDown={keepFocus}
      onClick={onClose}
      {...(phone ? { "aria-label": "Back to live", title: "Back to live", ...lp.bind } : {})}
    >
      {phone ? (
        <>
          <Icon.ArrowLeft width={20} height={20} aria-hidden="true" focusable={false} />
          {atEnd ? null : <span className="kb-convview__behind" data-testid="convview-back-dot" aria-hidden="true" />}
        </>
      ) : (
        "Back to live"
      )}
    </button>
  );

  const view = (
    <ConvPhoneContext.Provider value={phone}>
      <ConvHighlightContext.Provider value={highlight}>
        <div
          className="kb-convview"
          data-kb-convview=""
          data-kb-wheel-own=""
          data-testid="convview"
          data-harness={props.harness}
          {...(phone ? { "data-phone": "" } : {})}
          {...(compact ? { "data-compact": "" } : {})}
          role="region"
          aria-label="Conversation"
          ref={rootRef}
          style={rootStyle}
          onKeyDown={onKeyDown}
          onMouseDown={onMouseDown}
          onMouseUp={onMouseUp}
        >
          <div className="kb-convview__bar" data-testid="convview-bar">
            {phone ? [back, chips, findSlot, raw] : [chips, foldWork, findSlot, raw, back]}
          </div>
          {working ? (
            phone ? (
              <p className="kb-convview__banner" data-testid="convview-banner" role="status">
                <StateMark state="working" />
                <span>{WORKING_BANNER_PHONE}</span>
              </p>
            ) : (
              <p className="kb-convview__banner" data-testid="convview-banner" role="status">
                {tailOn ? TAIL_BANNER : WORKING_BANNER}{" "}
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
            )
          ) : null}
          {/* SUBAG: session-level chrome above the list; the compact phone view has no room for it. */}
          {compact ? null : (
            <ConvSubagents cards={subagents.cards} reader={subagents.reader} sessionId={sid} linkCtx={linkCtx} harness={props.harness} />
          )}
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
          <ConvProvisionalContext.Provider value={merged.provisionalId ?? null}>
          <ConvViewList
            ref={listRef}
            harness={props.harness}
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
            foldWork={stored.foldWork}
            {...(tailOn ? { followKey: `${tail.result?.asOfUnix ?? 0}:${merged.turns.length}:${merged.provisionalId ?? ""}` } : {})}
          />
          </ConvProvisionalContext.Provider>
          {merged.gap ? (
            <p className="kb-convview__note" data-testid="convview-tail-gap" role="status">
              {gapLine(merged.hidden)}
            </p>
          ) : null}
          {phone ? (
            // PHUICONV: no tail row and no return hint on the phone. Latest floats over the bottom centre
            // of the list only while it is scrolled away from its end, and never in compact mode.
            !atEnd && !compact ? (
              <button
                type="button"
                className="kb-convview__latest kb-convview__latest--float"
                data-testid="convview-latest"
                aria-label={newer > 0 ? `Latest, ${newer} newer` : "Latest"}
                title="Jump to the latest turn"
                onMouseDown={keepFocus}
                onClick={() => listRef.current?.scrollToEnd()}
                {...lp.bind}
              >
                <ConvIcon name="latest" phone />
                {newer > 0 ? <span className="kb-convview__latest-count" data-count={chipCount(newer)} aria-hidden="true" /> : null}
              </button>
            ) : null
          ) : (
            /* CVLOOK2: one in-flow row under the list, the same height in both states: the Latest pill
               while the list is not at its end, the return hint at its end. It never overlays the
               scroller, so it cannot cover a row (the row IS the reserved clearance). */
            <div className="kb-convview__tail" data-testid="convview-tail">
              {!atEnd ? (
                <button
                  type="button"
                  className="kb-convview__latest"
                  data-testid="convview-latest"
                  onMouseDown={keepFocus}
                  onClick={() => listRef.current?.scrollToEnd()}
                >
                  <ConvIcon name="latest" phone={false} />
                  Latest
                </button>
              ) : (
                <p className="kb-convview__hint kb-convview__caption" data-testid="convview-hint" aria-hidden="true">
                  keep scrolling to return to live
                </p>
              )}
            </div>
          )}
          {phone ? (
            <p
              className={`kb-convview__footer kb-convview__footer--phone${kind === "stale" ? " kb-convview__footer--stale" : ""}`}
              data-testid="convview-footer"
              data-state={kind}
              {...(tailOn ? { "data-tail": "on" } : {})}
              title={footerFull}
              aria-label={footerFull}
            >
              <span className="kb-convview__footmark" data-testid="convview-footmark">
                {kind === "working" ? (
                  <StateMark state="working" />
                ) : kind === "stalled" || kind === "blocked" ? (
                  <Icon.Warn width={14} height={14} aria-hidden="true" focusable={false} />
                ) : (
                  <Icon.Clock width={14} height={14} aria-hidden="true" focusable={false} />
                )}
              </span>
              <span className="kb-convview__foottext">{footerText}</span>
              <button
                type="button"
                className="kb-convview__footinfo"
                data-testid="convview-footer-info"
                aria-label={footerFull}
                onMouseDown={keepFocus}
                {...footLp.bind}
              >
                <Icon.Info width={14} height={14} aria-hidden="true" focusable={false} />
              </button>
            </p>
          ) : (
            <p
              className={`kb-convview__footer${kind === "stale" ? " kb-convview__footer--stale" : ""}`}
              data-testid="convview-footer"
              data-state={kind}
              {...(tailOn ? { "data-tail": "on" } : {})}
              title={kind === "stalled" ? STALLED_TITLE : undefined}
            >
              {footerText}
              {kind === "idle" || kind === "stale" ? <span className="kb-convview__hintcap"> {LIVE_CAPTURE_HINT}</span> : null}
            </p>
          )}
          {phone ? null : (
            <ConvViewDivider
              stripRows={props.stripRows}
              cellPx={props.cellPx}
              max={props.maxStripRows}
              onChange={props.onStripRows}
            />
          )}
          <LongPressLabelView label={lp.label} />
          {phone ? (
            <div className="kb-convview__footlabel">
              <LongPressLabelView label={footLp.label} />
            </div>
          ) : null}
        </div>
      </ConvHighlightContext.Provider>
    </ConvPhoneContext.Provider>
  );
  // TURNSLIM: a truncated tool result opens by reading its one turn in the full shape.
  return <ConvFullContext.Provider value={turns.loadFull}>{view}</ConvFullContext.Provider>;
}));
