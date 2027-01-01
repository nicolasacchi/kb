// CVVIEW - the Conversation view: the session as a readable conversation, opened and
// closed by the operator only (the title bar's icon, the Close button here, Esc while
// the keyboard is inside it). A presentation layer over `GET /api/sessions/{sid}/view`
// windows, `/files` and `/commits`; it adds no route, no stream and no persisted
// conversation text. Positioned by the panel (`position: absolute` over the upper
// part of `.kb-term__pane`, a sibling of `.kb-term__view`), never inside xterm.
//
// It is a region, not a dialog: the live prompt under it is part of the same task, so
// nothing here traps the keyboard and a printable key pressed over a selection goes to
// that prompt. With no room above the prompt it is COLLAPSED: the bar with one sentence;
// everything under the bar stays mounted at its last height, out of sight, so it comes
// back where it was.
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
} from "react";
import { Icon } from "@kb/ui/icons";
import { StateCard } from "@kb/ui/StateCard";
import { StateMark } from "@kb/ui/StateMark";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";
import type { Turn } from "../../api/generated/Turn";
import { useConvTail } from "../../hooks/useConvTail";
import { useConvTurns } from "../../hooks/useConvTurns";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { captureFailureText, freshnessText, LIVE_CAPTURE_HINT } from "../rail/conversationRows";
import { ConvFullContext } from "./ConvToolLine";
import { ConvHighlightContext, copyTextOk, keepFocus, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvViewDivider } from "./ConvViewDivider";
import { ConvViewFind } from "./ConvViewFind";
import { ConvViewList, type ConvListHandle, type ConvPlace } from "./ConvViewList";
import { ConvWidthEdges } from "./ConvWidthEdges";
import { otherWidth, widthCss } from "./convWidth";
import { ConvWriting, LiveNowClock } from "./ConvWriting";
import { ReaderHead } from "./ReaderHead";
import { conversationMarkdown, copiedConversationText } from "./convCopy";
import { countByKind, groupTurns, KIND_CHIPS, kindLabel, type ChipKind } from "./convKinds";
import { readerFont, stepReaderFont } from "./readerFont";
import { promptKey, readerMove, type ReaderMove } from "./readerKeys";
import { toast } from "../../lib/toast";
import { AgentsFeed } from "../agents/AgentsFeed";
import { ConvAgentsLine } from "../agents/ConvAgentsLine";
import { useLargeAgent } from "../agents/agentLarge";
import { useConvLinkCtx } from "./useConvLinkCtx";
import { useWentBack } from "./useWentBack";
import { STALLED_LABEL, STALLED_TITLE } from "../../lib/liveSessionLanes";
import {
  askingFooter,
  blockedFooter,
  chipCount,
  CONV_COMPACT_BELOW_PX,
  footerKind,
  answerText,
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
import { useConvTheme } from "./convTheme";
import { heldCount } from "./mergeTurns";
import { SaveAnswerSheet, type AnswerToSave } from "./save/SaveAnswerSheet";
import { ConvSaveContext } from "./save/saveContext";
import { UNSURE_WORDS, askFacts } from "../needs/askFacts";
import { turnText } from "../quote/domText";
import { quoteOnPrompt } from "../quote/quote";
import { QuoteButton } from "../quote/QuoteButton";
import { ConvQuoteContext } from "../quote/quoteContext";
import { useQuoteKey } from "../quote/quoteKey";
import { tidyQuote } from "../quote/quoteText";
import { useSelectionOffer } from "../quote/useSelectionOffer";
import { sameWayLines, wayLines, type WayLines } from "../../lib/sessionWays";
import { blockTurns } from "./convRows";
import { isRunOpen, leftIds, leftLines, leftRuns, sameLeft, type LeftLine, type ListLeft } from "./leftBehind";
import { DriveError, paste } from "../phone/driveApi";
import { useKeepPoints } from "../ideas/useIdeas";
import { AnswerPoints } from "../points/AnswerPoints";
import { lastAnswerOf, pointsOf } from "../points/points";
import { goToNewText, newSince, newText, reportReader, sinceText, useVisit } from "../looked";
import { mergeTail, newestHeldId, reuseTail, type MergedTail } from "./mergeTail";
import { ConvProvisionalContext } from "./tailContext";
import { FIRST_ANSWER, gapLine, liveNow, TAIL_BANNER, tailFooterText } from "./tailText";
import "./convview.css";
import "./convphone.css";

export { ConvHighlightContext, STALE_CAPTURE_SECS };
export type { ConvHighlight };

export interface ConvViewHandle {
  /** Scroll the turn into view; false when it is not loaded. */
  jumpTo(turnId: string): boolean;
  /** The strip forwards its wheel here (CSS px): the list scrolls. */
  forwardWheel(deltaYPx: number): void;
  /** A scroll chord pressed in the terminal under the view. */
  move(to: ReaderMove): void;
  scrollToEnd(): void;
  /** Open this view's own find and put the keyboard in it. */
  openFind(): void;
}

export interface ConvViewProps {
  sid: string;
  presumed: boolean;
  harness: string;
  termId: string;
  onClose(): void;
  /** The view's height in px (`overlayBox`); the last one while collapsed. */
  height: number;
  /** One sentence saying why only the bar shows now; null or absent = the whole view shows. */
  collapsed?: string | null;
  /** The terminal's text size in px: the one chosen for it on the desktop, the live font on the phone; null while it is not known. */
  termFontPx: number | null;
  /** Give the keyboard back to the terminal (after a click that selected nothing). */
  onFocusTerm(): void;
  /** Give the keyboard to the terminal and type this there (desktop). */
  onType?: (text: string) => void;
  /**
   * The phone's view: the compact mode below CONV_COMPACT_BELOW_PX, the no-blur mousedown guard, the 44 px bar
   * with its "Text size and copy" row, no divider (the phone's strip is always the prompt box floor).
   */
  phone?: boolean;
  /**
   * The view is the whole pane and no terminal is under it (`convfirst/ConvPanel.tsx`): there is nothing to close
   * it for, so it has no Close, no full-screen switch and no Esc, and a click keeps the keyboard in it.
   */
  alone?: boolean;
  /** Desktop: what the divider sets (the strip in rows, one row in px, the tallest strip). */
  stripRows?: number;
  cellPx?: number;
  maxStripRows?: number;
  onStripRows?(rows: number): void;
  /** Desktop: the view covers the whole window; the switch between that and the pane. */
  full?: boolean;
  onFull?(full: boolean): void;
  /** Desktop: the page's full screen, its switch and that one's key: in the bar while the view fills the window. */
  pageFull?: boolean;
  onPageFull?(): void;
  pageKeys?: string | undefined;
  /** Desktop: what the bar says of the terminal while the panel's title bar is out of sight. */
  phase?: string;
  needsYou?: boolean;
  working?: boolean;
}

// The remembered place per terminal, in memory only.
const places = new Map<string, ConvPlace>();
/** The query cache tells its observers one task after a window lands: a place waits that long for its turn. */
const PLACE_SETTLE_MS = 100;
export function clearConvPlaces(): void {
  places.clear();
}

const readPicked = (range: Range): string => tidyQuote(turnText(range));

/** The turn the operator has text selected in. */
function selectedTurn(): string | undefined {
  const sel = document.getSelection();
  const at = sel && !sel.isCollapsed ? sel.anchorNode : null;
  return (at instanceof Element ? at : at?.parentElement)?.closest<HTMLElement>("[data-turn]")?.dataset.turn;
}

type ConvBlocks = ReturnType<typeof groupTurns>["blocks"];

/** How many exchanges lie below the turn the reader is at (0 when that turn is no longer in the list). */
function newerBelow(bs: ConvBlocks, turnId: string): number {
  const idx = bs.findIndex((b) => (b.human ?? b.assistants[0])?.id === turnId);
  return idx < 0 ? 0 : bs.length - 1 - idx;
}

/** The line before the turn `id` is above what shows at `at`, the place at the list's top edge. One that is not loaded always is. */
function lineAbove(turns: readonly Turn[], id: string | null, at: ConvPlace | null): boolean {
  if (id === null) return true;
  if (at === null) return false;
  const top = turns.findIndex((t) => t.id === (at.at ?? at.turnId));
  const line = turns.findIndex((t) => t.id === id);
  return top < 0 || top > line || (top === line && at.gap <= 0);
}

/** The kind chips' glyphs: Mine, Claude, Thinking, Shell, Tools (one icon per verb; Spark is Claude). */
const KIND_ICON: Record<ChipKind, "User" | "Spark" | "Brain" | "Terminal" | "Wrench"> = {
  mine: "User",
  claude: "Spark",
  thinking: "Brain",
  shell: "Terminal",
  tools: "Wrench",
};

/** A compact view under this height keeps its room for the text: the Agents line is a 44 px target. */
const AGENTS_LINE_MIN_PX = 140;

/** The parts of the view that scroll by themselves: a wheel anywhere else over it scrolls the list. */
const OWN_SCROLLERS = ".kb-convview__scroll, .kb-convfind__panel";

/** One icon button of the bar. `aria-disabled`, not `disabled`: a disabled button would let a press take the keyboard. */
function BarButton(p: {
  id: string;
  label: string;
  title?: string;
  glyph: keyof typeof Icon;
  phone: boolean;
  disabled?: boolean;
  bind?: object;
  onClick(): void;
}): ReactElement {
  const Glyph = Icon[p.glyph];
  const px = p.phone ? 20 : 16;
  return (
    <button
      type="button"
      className="kb-convview__btn kb-convview__btn--icon"
      data-testid={p.id}
      aria-label={p.label}
      title={p.title ?? p.label}
      {...(p.disabled ? { "aria-disabled": true } : {})}
      onMouseDown={keepFocus}
      onClick={() => {
        if (!p.disabled) p.onClick();
      }}
      {...p.bind}
    >
      <Glyph width={px} height={px} aria-hidden="true" focusable={false} />
    </button>
  );
}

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
  const { sid, termId, onClose, onFocusTerm } = props;
  const phone = props.phone === true;
  const alone = props.alone === true;
  const full = props.full === true;
  const collapsed = props.collapsed ?? null;
  const compact = phone && collapsed === null && props.height < CONV_COMPACT_BELOW_PX;
  const lp = useLongPressLabel();
  const footLp = useLongPressLabel();
  // WAYS-BUTTON: after going back the turns both have stay on the page, until the copy has a capture of its own.
  const { turns, went } = useWentBack(sid, props.harness, useConvTurns(sid, { enabled: true }));
  // CVPERF: the link lists decorate text only; they start once the first window is in hand so the
  // turns request has the connection to itself (a phone on mobile data).
  const refsOn = turns.value !== undefined;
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
  /** The phone's "Text size and copy" row is open over its bar. */
  const [options, setOptions] = useState(false);

  // CVLOOK: the view wears the terminal's colours, and its font size unless the reader chose one.
  const rootRef = useRef<HTMLDivElement | null>(null);
  const themeVars = useConvTheme(rootRef, { termId, alone });
  const font = readerFont(stored.font, props.termFontPx);
  const fontPx = font.px;
  // The width of the text (desktop). A drag of its edges writes this same property until it is stored.
  const col = phone ? null : widthCss(stored.width);
  const [room, setRoom] = useState(0);
  const onRewrap = useCallback((): void => listRef.current?.rewrapped(), []);
  const rootStyle = useMemo<CSSProperties>(
    () => ({
      ...themeVars,
      fontFamily: TERM_FONT_FAMILY,
      ...(fontPx !== null ? ({ "--kbcv-font-size": `${fontPx}px` } as CSSProperties) : {}),
      ...(col !== null ? ({ "--kbcv-col": col } as CSSProperties) : {}),
      ...(collapsed === null ? { height: props.height } : {}),
    }),
    [themeVars, fontPx, col, props.height, collapsed],
  );
  // Collapsed, the body keeps the height it had: the list under it is laid out, placed and following as before.
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const bodyPx = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (collapsed === null) bodyPx.current = bodyRef.current?.offsetHeight ?? null;
    // What held the keyboard may be out of sight now: it goes to the terminal, never to the page.
    else if (rootRef.current?.contains(document.activeElement)) onFocusTerm();
  }, [collapsed, props.height, onFocusTerm]);

  const captureGen = turns.value?.captureGen ?? "";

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
    // A finished turn no capture holds (stale, a refused capture, or none so far) is read once, without a poll.
    catchUp: kind === "stale" || kind === "capture-refused" || captureGen === "",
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
  // LIVEWORDS: the message being written, which no transcript holds yet, and what a working agent does now.
  const { writing } = tail;
  const doing = useMemo(
    () => (kind === "working" ? liveNow(tail.result, writing, live?.since_unix, tail.receivedAt) : null),
    [kind, tail.result, writing, live?.since_unix, tail.receivedAt],
  );
  const liveTurns = useMemo(() => [...merged.replacements.values(), ...merged.turns], [merged]);
  const allTurns = useMemo(
    () =>
      merged.turns.length === 0 && merged.replacements.size === 0
        ? captured
        : [...captured.map((t) => merged.replacements.get(t.id) ?? t), ...merged.turns],
    [captured, merged],
  );
  // WAYS-LEFT: what the conversation went back from is one line at its place, until the reader opens it there.
  const heldLeft = turns.value?.left;
  const older = turns.loadedFrom !== undefined && turns.loadedFrom > 0 && heldCount(turns.value) < turns.total;
  const left = useMemo(() => leftIds(allTurns, captured, heldLeft, tail.result, sid), [allTurns, captured, heldLeft, tail.result, sid]);
  const runs = useMemo(() => leftRuns(allTurns, left, heldLeft, older), [allTurns, left, heldLeft, older]);
  const [openLeft, setOpenLeft] = useState<ReadonlySet<string>>(() => new Set());
  // What is being read is not folded away under the reader: a run that is new here and holds that place starts open.
  const edgeRef = useRef<ConvPlace | null>(null);
  const atEndRef = useRef(atEnd);
  atEndRef.current = atEnd;
  const knownLeft = useRef<ReadonlySet<string>>(new Set());
  const keptOpen = useRef<Set<string>>(new Set());
  const open = useMemo(() => {
    const reading = [atEndRef.current ? undefined : (edgeRef.current?.at ?? edgeRef.current?.turnId), selectedTurn()];
    for (const run of runs) {
      if (run.ids.some((id) => knownLeft.current.has(id))) continue;
      const at = reading.find((id) => id !== undefined && run.ids.includes(id));
      if (at !== undefined) keptOpen.current.add(at);
    }
    knownLeft.current = left;
    return keptOpen.current.size === 0 ? openLeft : new Set([...openLeft, ...keptOpen.current]);
  }, [runs, left, openLeft]);
  const prevLeft = useRef<ListLeft | null>(null);
  const listLeft = useMemo(() => {
    const next = leftLines(runs, left, open);
    if (!sameLeft(prevLeft.current, next)) prevLeft.current = next;
    return prevLeft.current;
  }, [runs, left, open]);
  const folded = useMemo(() => runs.filter((r) => !isRunOpen(r, open)), [runs, open]);
  const grouped = useMemo(() => {
    if (folded.length === 0) return groupTurns(allTurns);
    const hidden = new Set(folded.flatMap((r) => r.ids));
    return groupTurns(allTurns.filter((t) => !hidden.has(t.id)));
  }, [allTurns, folded]);
  // WAYS-SEEN: where another session parts from this one stands one line, with the way to it.
  const points = turns.value?.ways;
  const prevWays = useRef<WayLines | null>(null);
  const listWays = useMemo(() => {
    const own = allTurns.filter((t) => !t.sidechain).map((t) => t.id);
    const next = points === undefined ? null : wayLines(points, own, new Set(grouped.blocks.flatMap((b) => blockTurns(b).map((t) => t.id))));
    if (!sameWayLines(prevWays.current, next)) prevWays.current = next;
    return prevWays.current;
  }, [points, allTurns, grouped]);
  const runsRef = useRef(runs);
  runsRef.current = runs;
  const onLeft = useCallback((line: LeftLine): void => {
    const ids = runsRef.current.find((r) => `left:${r.ids[r.ids.length - 1]}` === line.key)?.ids ?? [];
    for (const id of ids) keptOpen.current.delete(id);
    setOpenLeft((s) => {
      const n = new Set(s);
      for (const id of ids) {
        if (line.open) n.delete(id);
        else n.add(id);
      }
      return n;
    });
  }, []);
  /** Go to a turn. One that is folded away as left behind is opened first, and gone to once it is drawn. */
  const foldedRef = useRef(folded);
  foldedRef.current = folded;
  const goingTo = useRef<{ id: string; toMark: boolean } | null>(null);
  const goToTurn = useCallback((id: string, toMark = false): boolean => {
    const run = foldedRef.current.find((r) => r.ids.includes(id));
    if (run === undefined) return listRef.current?.jumpTo(id, toMark) ?? false;
    goingTo.current = { id, toMark };
    setOpenLeft((s) => new Set([...s, ...run.ids]));
    return true;
  }, []);
  useLayoutEffect(() => {
    const to = goingTo.current;
    goingTo.current = null;
    if (to !== null) listRef.current?.jumpTo(to.id, to.toMark);
  }, [grouped]);
  // Moves when the end of the conversation changed: the tail's turns (the one being written grows in
  // place) or the newest captured one. An older window loaded above moves nothing, nor does an idle poll.
  const endRev = useRef(0);
  const newestCaptured = captured[captured.length - 1];
  const words = writing?.blocks;
  const followRev = useMemo(() => (endRev.current += 1), [merged, newestCaptured, words]);
  const counts = useMemo(() => countByKind(grouped.blocks), [grouped.blocks]);

  const linkCtx = useConvLinkCtx(termId, sid, refsOn);

  useImperativeHandle(
    ref,
    () => ({
      jumpTo: (id) => goToTurn(id),
      forwardWheel: (dy) => listRef.current?.scrollByPx(dy),
      move: (to) => listRef.current?.move(to),
      scrollToEnd: () => listRef.current?.scrollToEnd(),
      openFind: () => rootRef.current?.querySelector<HTMLElement>('[data-testid="convview-find-input"]')?.focus(),
    }),
    [goToTurn],
  );

  // A wheel over the list scrolls it natively; over the bar and the footer it scrolls the list too.
  useEffect(() => {
    const el = rootRef.current;
    if (!el || phone) return;
    const onWheel = (e: WheelEvent): void => {
      if (e.ctrlKey || (e.target instanceof Element && e.target.closest(OWN_SCROLLERS))) return;
      listRef.current?.scrollByPx(wheelDeltaPx(e, el.clientHeight));
    };
    el.addEventListener("wheel", onWheel, { passive: true });
    return () => el.removeEventListener("wheel", onWheel);
  }, [phone]);

  // The place this terminal was left at. Its turn may have left the query cache meanwhile: it is read
  // again before the list is placed.
  const [place] = useState(() => places.get(termId) ?? null);
  // It may be in messages that were left behind meanwhile: the line that stands for them is the place then.
  const shownPlace = useMemo((): ConvPlace | null => {
    const run = place === null ? undefined : folded.find((r) => r.ids.includes(place.at ?? place.turnId));
    if (place === null || run === undefined) return place;
    const next = allTurns.find((t) => t.id === run.next);
    return next === undefined ? null : { turnId: next.id, ordinal: next.ordinal, at: next.id, path: [], above: 0, gap: 0 };
  }, [place, folded, allTurns]);
  const placeHeld = place === null || captured.some((t) => t.id === place.turnId);
  const [placeGivenUp, setPlaceGivenUp] = useState(false);
  const placePending = !placeHeld && !placeGivenUp;
  const opened = turns.value !== undefined;
  useEffect(() => {
    if (!placePending || !opened || place === null) return;
    let live = true;
    let timer: number | null = null;
    void turns
      .loadThrough(place.ordinal)
      .catch(() => undefined)
      .finally(() => {
        if (live) timer = window.setTimeout(() => setPlaceGivenUp(true), PLACE_SETTLE_MS);
      });
    return () => {
      live = false;
      if (timer !== null) window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [placePending, opened]);
  const placePendingRef = useRef(placePending);
  placePendingRef.current = placePending;

  const blocksRef = useRef(grouped.blocks);
  blocksRef.current = grouped.blocks;
  // The last reported reading place: new turns arriving must move the Latest badge without a scroll.
  const lastPlaceRef = useRef<string | null>(null);
  /** Look again whether the line "New since you looked" is above what shows. */
  const lineRef = useRef<() => void>(() => undefined);
  const onPlace = useCallback(
    (p: ConvPlace): void => {
      edgeRef.current = p;
      lineRef.current();
      if (placePendingRef.current) return;
      if (listRef.current?.isAtEnd()) places.delete(termId);
      else places.set(termId, p);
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
    const t = e.target as HTMLElement;
    // A small terminal and its buttons have their own keys (RunBox.tsx).
    if (t.closest("[data-runbox]") !== null) return;
    // Keys in the find input are the find's own (its Esc closes find first).
    if (t.tagName === "INPUT" || t.tagName === "TEXTAREA") return;
    if (e.key === "Escape") {
      if (alone) return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }
    if (phone) return;
    const to = readerMove(e);
    if (to !== null) {
      e.preventDefault();
      listRef.current?.move(to);
      return;
    }
    const selection = document.getSelection()?.isCollapsed === false;
    const forPrompt = promptKey(e, { onControl: t.closest("button, a, [role=separator]") !== null, selection });
    if (forPrompt === null) return;
    // Text for the prompt is not one of the page's own one-key shortcuts.
    e.stopPropagation();
    if (forPrompt === "type") {
      e.preventDefault();
      props.onType?.(e.key);
      return;
    }
    // The browser hands the paste (or the composition) to whatever has the keyboard once this handler returns.
    onFocusTerm();
  };

  // CVPHONE2: a tap on plain text must not move focus off the typing proxy (the soft keyboard would drop and
  // the box re-measure). Inputs, buttons and links keep their default; a long press still selects (touch
  // selection is not a mousedown default).
  const onMouseDown = props.phone
    ? (e: MouseEvent<HTMLDivElement>): void => {
        const t = e.target;
        if (t instanceof Element && t.closest("input, textarea, [contenteditable], button, a, [data-runbox]")) return;
        e.preventDefault();
      }
    : undefined;

  const onMouseUp = (e: MouseEvent<HTMLDivElement>): void => {
    if (alone) return;
    // A press there keeps the keyboard where it put it.
    if (e.target instanceof Element && e.target.closest("[data-runbox]")) return;
    const sel = window.getSelection();
    if (sel && !sel.isCollapsed) return;
    const a = document.activeElement;
    if (a && (a.tagName === "INPUT" || a.tagName === "TEXTAREA")) return;
    onFocusTerm();
  };

  const copyAll = (): void => {
    const all = conversationMarkdown(left.size === 0 ? grouped.blocks : groupTurns(shownTurns).blocks, props.harness, merged.provisionalId);
    if (all.turns === 0) {
      toast.info("No turns to copy yet");
      return;
    }
    void copyTextOk(all.text).then((ok) => {
      const unfinished = merged.provisionalId !== undefined || writing !== undefined;
      if (ok) toast.ok(copiedConversationText(all.turns, { older: canLoadOlder, newer: merged.gap, unfinished }));
    });
  };

  const total = turns.total;
  const canLoadOlder = older;

  // What is new since the operator last looked at this session (`looked.ts`), and whether they see the end of it
  // now. A guessed session has neither.
  // What was left behind is not part of the conversation, also while it is open.
  const shownTurns = useMemo(() => grouped.blocks.flatMap(blockTurns).filter((t) => !left.has(t.id)), [grouped.blocks, left]);
  const visit = useVisit(props.presumed ? undefined : sid);
  const since = useMemo(() => newSince(shownTurns, visit, canLoadOlder, "turn"), [shownTurns, visit, canLoadOlder]);
  const sinceId = since?.id ?? null;
  const sinceCount = since?.count ?? 0;
  const line = useMemo(() => (sinceId === null ? null : { id: sinceId, text: sinceText(sinceCount, "turn") }), [sinceId, sinceCount]);
  // The line takes a row of the list, as another text size or width does: what is read stays where it is.
  const layoutKey = `${fontPx} ${col} ${sinceId ?? ""}`;
  const [lineIsAbove, setLineIsAbove] = useState(false);
  lineRef.current = () => {
    if (since !== null) setLineIsAbove(lineAbove(shownTurns, sinceId, edgeRef.current));
  };
  useEffect(() => lineRef.current(), [since, shownTurns]);
  // The first new turn may not be loaded: older turns are loaded until it is, or until nothing more comes.
  const [seeking, setSeeking] = useState(false);
  const soughtFrom = useRef<number | undefined>(undefined);
  const { loadedFrom } = turns;
  useEffect(() => {
    if (!seeking || loadingOlder) return;
    // Another visit began meanwhile and has nothing new: there is nothing to go to.
    if (since === null) {
      setSeeking(false);
      return;
    }
    if (sinceId !== null) {
      setSeeking(false);
      listRef.current?.jumpToLine();
      return;
    }
    if (soughtFrom.current === loadedFrom) {
      const timer = window.setTimeout(() => setSeeking(false), PLACE_SETTLE_MS);
      return () => window.clearTimeout(timer);
    }
    soughtFrom.current = loadedFrom;
    onLoadOlder();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seeking, loadingOlder, since === null, sinceId, loadedFrom]);
  // The operator scrolls on their own meanwhile: the list stays where they go.
  const stopSeeking = useCallback((): void => setSeeking(false), []);
  const goToEnd = (): void => {
    stopSeeking();
    listRef.current?.scrollToEnd();
  };
  const goToLine = (e: MouseEvent<HTMLButtonElement>): void => {
    if (sinceId !== null) listRef.current?.jumpToLine();
    else {
      soughtFrom.current = undefined;
      setSeeking(true);
    }
    // The button goes once the line shows: a keyboard on it goes on in the list.
    if (e.detail === 0) listRef.current?.focus();
  };
  // The turn still being written is not seen yet: the one before it is the newest that is. The turn id of a tail
  // turn that has none of its own would name another turn later.
  const last = shownTurns.length - 1;
  const newest = last < 0 ? undefined : shownTurns[last];
  const seen = newest !== undefined && newest.id === merged.provisionalId ? shownTurns[last - 1] : newest;
  const ownId = (turn: Turn): string | null =>
    !captured.includes(turn) && tail.result?.turns.some((t) => t.id === turn.id && !t.stable) === true ? null : turn.id;
  const newestId = seen === undefined ? null : ownId(seen);
  // "Save to kb": the answer as it was when it was pressed. The callback keeps its identity, so no row renders for it.
  const [saving, setSaving] = useState<AnswerToSave | null>(null);
  const ownIdRef = useRef(ownId);
  ownIdRef.current = ownId;
  const onSave = useCallback(
    (turn: Turn): void => setSaving({ text: answerText(turn), turnId: ownIdRef.current(turn), ts: turn.ts }),
    [],
  );
  // QUOTE: a selection in the turns, a whole answer or a code block goes on this terminal's prompt.
  const [picked, dropPicked] = useSelectionOffer(rootRef, readPicked, phone);
  const quote = useCallback((text: string): void => void quoteOnPrompt(termId, props.harness, text), [termId, props.harness]);
  const quotePicked = (): void => {
    if (picked === null) return;
    quoteOnPrompt(termId, props.harness, picked.text, () => {
      document.getSelection()?.removeAllRanges();
      dropPicked();
    });
  };
  const offered = picked !== null && collapsed === null;
  useQuoteKey(offered && !phone ? quotePicked : null, () => rootRef.current);
  const endSaving = useCallback((): void => setSaving(null), []);
  // The points the last answer ends with, while the agent waits for the next message. A guessed session has none: the
  // sentence would go to another one.
  const waits = kind === "idle" || kind === "stale" || kind === "capture-refused";
  const free = live !== undefined && !props.presumed && writing === undefined && !working && waits;
  const said = useMemo(() => (free ? lastAnswerOf(shownTurns) : null), [free, shownTurns]);
  const hasPoints = useMemo(() => said !== null && pointsOf(said).length > 0, [said]);
  const writeNext = useCallback(
    (text: string): void => {
      // Under a conversation without its terminal this is the message being written, else the agent's own prompt.
      void paste({ termId, harness: props.harness, viewer: null, confirm: async () => false }, text).then(
        () => {
          onFocusTerm();
          if (!alone) toast.ok("Written in the prompt. Press Enter there to send it.");
        },
        (e: unknown) => toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal"),
      );
    },
    [termId, props.harness, onFocusTerm, alone],
  );
  const keepPoints = useKeepPoints(live?.cwd, live?.project, props.harness, sid);
  // An agent that is open larger stands over the conversation.
  const covered = useLargeAgent(termId) !== null;
  const reads = collapsed === null && !covered;
  useEffect(() => (reads ? () => reportReader(termId, null) : undefined), [reads, termId]);
  useEffect(() => {
    if (!reads) return;
    // Measured: a new turn is on the page a moment before a list that does not follow says it left its end, and a
    // long list that follows is at its end only a few frames later.
    const say = (): void =>
      reportReader(termId, { atEnd: newest !== undefined && !placePending && atEnd && listRef.current?.isAtEnd() === true, turn: newestId });
    say();
    const timer = window.setTimeout(say, PLACE_SETTLE_MS);
    return () => window.clearTimeout(timer);
  }, [reads, termId, newest, newestId, placePending, atEnd]);

  const failed = turns.query.isError;
  // A reader that comes back open may have nothing to draw yet: that is said, not left blank.
  const loading = !!sid && turns.query.isPending && grouped.blocks.length === 0 && writing === undefined;
  const retry = (): void => {
    // The card goes away with this: a keyboard that was on its button stays in the view, where Esc closes it.
    if (document.activeElement?.closest('[data-testid="convview-error"]')) rootRef.current?.focus({ preventScroll: true });
    void turns.query.refetch();
  };
  const empty = !failed && !turns.query.isPending && grouped.blocks.length === 0 && writing === undefined;

  let footerText: string;
  if (kind === "blocked") footerText = live !== undefined && askFacts(live).unsure ? UNSURE_WORDS : alone ? askingFooter(props.harness) : blockedFooter(props.harness);
  else if (kind === "working") footerText = live?.last_line ? `In progress: ${live.last_line}` : "In progress";
  else if (kind === "stalled") footerText = `${STALLED_LABEL} ${live?.last_line ?? ""}`.trim();
  else if (kind === "capture-refused") footerText = captureFailureText(capFail ?? { state: "failed" }, captureGen, now);
  else footerText = freshnessText(captureGen, now);
  footerText = tailFooterText(kind, footerText, tailOn && tail.result ? { asOfUnix: tail.result.asOfUnix } : null, working, Date.now());
  // PHUICONV: the phone's footer is ONE line; the long wording (live capture may be off, the stalled
  // explanation) moves to title and aria-label so nothing it said is lost.
  // An age that counts is text on the page only: a name that changed every second would be read out.
  const footerFull =
    doing !== null
      ? doing.what
      : kind === "idle" || kind === "stale"
        ? `${footerText}. ${LIVE_CAPTURE_HINT}`
        : kind === "stalled"
          ? `${footerText}. ${STALLED_TITLE}`
          : footerText;
  const footerLine = doing === null ? footerText : <LiveNowClock now={doing} receivedAt={tail.receivedAt} />;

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
        jumpTo={(id: string) => goToTurn(id, true)}
        {...(left.size > 0 ? { left } : {})}
        {...(liveTurns.length > 0 ? { liveTurns } : {})}
        {...(phone ? { phone: true } : {})}
      />
    </div>
  );
  const bind = phone ? lp.bind : undefined;
  const own = props.termFontPx === null ? "the terminal's own size" : `the terminal's own size, ${Math.round(props.termFontPx)} px`;
  const sizeTitle = font.auto ? `Text size ${font.shown} px, ${own}` : `Text size ${font.shown} px. Press for ${own}`;
  const textTools = (
    <>
      <BarButton
        id="convview-font-down"
        label="Smaller conversation text"
        title={`Smaller conversation text, now ${font.shown} px`}
        glyph="TextSmaller"
        phone={phone}
        disabled={!font.canSmaller}
        bind={bind}
        onClick={() => prefs.setFont(stepReaderFont(font.shown, -1))}
      />
      <button
        type="button"
        className="kb-convview__btn kb-convview__size"
        data-testid="convview-font-size"
        aria-label={sizeTitle}
        title={sizeTitle}
        onMouseDown={keepFocus}
        onClick={() => prefs.setFont(null)}
        {...bind}
      >
        {`${font.shown} px`}
      </button>
      <BarButton
        id="convview-font-up"
        label="Larger conversation text"
        title={`Larger conversation text, now ${font.shown} px`}
        glyph="TextLarger"
        phone={phone}
        disabled={!font.canLarger}
        bind={bind}
        onClick={() => prefs.setFont(stepReaderFont(font.shown, 1))}
      />
    </>
  );
  const copyConversation = (
    <BarButton
      id="convview-copy-all"
      label="Copy conversation"
      title="Copy every loaded turn as Markdown. Tool output is not included."
      glyph="Copy"
      phone={phone}
      bind={bind}
      onClick={copyAll}
    />
  );
  // Only where it changes something: a room no wider than the reading width has one width.
  const other = otherWidth(stored.width, room);
  const wideOrNot =
    other !== null ? (
      <div className="kb-convview__group kb-convview__group--width">
        <BarButton
          id="convview-width"
          label={other.full ? "Full width" : "Reading width"}
          title={other.full ? "Full width: the text uses all the room" : "Reading width: shorter lines"}
          glyph="FitWindow"
          phone={false}
          onClick={() => prefs.setWidth(other)}
        />
      </div>
    ) : null;
  const close = (
    <BarButton
      id="convview-close"
      label="Close conversation"
      title={phone ? "Close conversation" : "Close conversation (Esc while the keyboard is in it)"}
      glyph="X"
      phone={phone}
      bind={bind}
      onClick={onClose}
    />
  );
  const why =
    collapsed === null ? null : (
      <p className="kb-convview__why" data-testid="convview-collapsed" role="status" title={collapsed}>
        {collapsed}
      </p>
    );
  // Collapsed, the tools are out of sight but mounted: an open find keeps its query.
  const bar = phone ? (
    <>
      {alone ? null : close}
      {why}
      <div className="kb-convview__tools" hidden={collapsed !== null}>
        {chips}
        {findSlot}
        <BarButton
          id="convview-options"
          label="Text size and copy"
          glyph="Type"
          phone
          bind={bind}
          onClick={() => setOptions(true)}
        />
        {options ? (
          <div className="kb-convview__options" role="group" aria-label="Text size and copy" data-testid="convview-options-row">
            {textTools}
            {copyConversation}
            <BarButton id="convview-options-close" label="Close text size and copy" glyph="X" phone bind={bind} onClick={() => setOptions(false)} />
          </div>
        ) : null}
      </div>
    </>
  ) : (
    <>
      {full ? (
        <ReaderHead
          termId={termId}
          harness={props.harness}
          phase={props.phase ?? "live"}
          needsYou={props.needsYou === true}
          working={props.working === true}
        />
      ) : null}
      {why}
      <div className="kb-convview__tools" hidden={collapsed !== null}>
        {chips}
        {foldWork}
        {findSlot}
        <div className="kb-convview__group" role="group" aria-label="Text size">
          {textTools}
        </div>
        {wideOrNot}
        {copyConversation}
      </div>
      {alone ? null : (
        <div className="kb-convview__group kb-convview__group--window" role="group" aria-label="Window">
          {full && props.onPageFull ? (
            <BarButton
              id="convview-page-full"
              label={props.pageFull ? "Exit full screen" : "Full screen"}
              title={`${props.pageFull ? "Exit full screen" : "Full screen"}${props.pageKeys ? ` (${props.pageKeys})` : ""}`}
              glyph={props.pageFull ? "Collapse" : "Expand"}
              phone={false}
              onClick={() => props.onPageFull?.()}
            />
          ) : null}
          <BarButton
            id="convview-full"
            label={full ? "Show in the pane" : "Fill the window"}
            title={full ? "Show the conversation in the pane, under the title bar" : "Show the conversation over the whole window"}
            glyph="Frame"
            phone={false}
            onClick={() => props.onFull?.(!full)}
          />
          {close}
        </div>
      )}
    </>
  );

  const toLine =
    since !== null && lineIsAbove && !compact ? (
      <button
        type="button"
        className={phone ? "kb-convview__latest kb-convview__latest--float kb-convview__latest--since" : "kb-convview__latest"}
        data-testid="convview-since-go"
        aria-label={goToNewText(since, "turn")}
        title="Go to the first turn that is new since you looked"
        onMouseDown={keepFocus}
        onClick={goToLine}
        {...bind}
      >
        <Icon.ArrowUp width={phone ? 20 : 12} height={phone ? 20 : 12} aria-hidden="true" focusable={false} />
        {phone ? <span className="kb-convview__latest-count" data-count={chipCount(since.count)} aria-hidden="true" /> : newText(since)}
      </button>
    ) : null;

  const view = (
    <ConvPhoneContext.Provider value={phone}>
      <ConvHighlightContext.Provider value={highlight}>
        <div
          className="kb-convview"
          data-kb-convview=""
          data-kb-wheel-own=""
          data-testid="convview"
          data-harness={props.harness}
          {...(phone ? { "data-phone": "" } : { tabIndex: -1 })}
          {...(compact ? { "data-compact": "" } : {})}
          {...(full ? { "data-full": "" } : {})}
          {...(collapsed !== null ? { "data-collapsed": "" } : {})}
          role="region"
          aria-label="Conversation"
          ref={rootRef}
          style={rootStyle}
          onKeyDown={onKeyDown}
          onMouseDown={onMouseDown}
          onMouseUp={onMouseUp}
        >
          <div className="kb-convview__bar" data-testid="convview-bar">
            {bar}
          </div>
          <div className="kb-convview__body" ref={bodyRef} style={collapsed === null ? undefined : { height: bodyPx.current ?? props.height }}>
          {working ? (
            phone ? (
              <p className="kb-convview__banner" data-testid="convview-banner" role="status">
                <StateMark state="working" />
                <span>{WORKING_BANNER_PHONE}</span>
              </p>
            ) : (
              <p className="kb-convview__banner" data-testid="convview-banner" role="status">
                {tailOn ? TAIL_BANNER : WORKING_BANNER}
              </p>
            )
          ) : null}
          {failed ? (
            // The press on Retry leaves the keyboard where it is.
            // eslint-disable-next-line jsx-a11y/no-static-element-interactions
            <div className="kb-convview__card" data-testid="convview-error" onMouseDown={keepFocus}>
              <StateCard
                kind="degraded"
                size="inline"
                title="Could not load the conversation"
                actions={[{ label: "Retry", key: "retry", testId: "convview-retry", onClick: retry }]}
              />
            </div>
          ) : null}
          {loading ? (
            <div className="kb-convview__loading" data-testid="convview-loading">
              <StateCard kind="loading" size="inline" title="Loading conversation" />
            </div>
          ) : null}
          {empty ? (
            <p className="kb-convview__note kb-convview__empty" data-testid="convview-empty">
              {working ? FIRST_ANSWER : "No turns captured yet."}
            </p>
          ) : null}
          <ConvProvisionalContext.Provider value={merged.provisionalId ?? null}>
          <ConvSaveContext.Provider value={onSave}>
          <ConvQuoteContext.Provider value={quote}>
          <ConvViewList
            ref={listRef}
            harness={props.harness}
            blocks={grouped.blocks}
            hiddenSubagent={grouped.hiddenSubagentTurns}
            visibleCount={grouped.visibleTurns}
            // Before the first capture every turn is the tail's.
            total={total === 0 ? grouped.visibleTurns : total}
            canLoadOlder={canLoadOlder}
            loadingOlder={loadingOlder}
            onLoadOlder={onLoadOlder}
            states={states}
            linkCtx={linkCtx}
            presumed={props.presumed}
            place={shownPlace}
            placePending={placePending}
            textKey={layoutKey}
            edges={phone ? null : <ConvWidthEdges rootRef={rootRef} width={stored.width} room={room} onRoom={setRoom} onRewrap={onRewrap} />}
            line={line}
            left={listLeft}
            onLeft={onLeft}
            ways={listWays}
            went={went}
            onPlace={onPlace}
            onAtEnd={setAtEnd}
            onOwnScroll={stopSeeking}
            foldWork={stored.foldWork}
            {...(tailOn || writing || hasPoints ? { followKey: `${followRev}${hasPoints ? " points" : ""}` } : {})}
            writing={
              writing ? (
                <ConvWriting blocks={writing.blocks} cut={writing.cut} states={states} linkCtx={linkCtx} />
              ) : hasPoints && said !== null ? (
                <AnswerPoints key={said} answer={said} onWrite={writeNext} onKeep={keepPoints} />
              ) : null
            }
          />
          </ConvQuoteContext.Provider>
          </ConvSaveContext.Provider>
          </ConvProvisionalContext.Provider>
          {merged.gap ? (
            <p className="kb-convview__note" data-testid="convview-tail-gap" role="status">
              {gapLine(merged.hidden)}
            </p>
          ) : null}
          {compact && props.height < AGENTS_LINE_MIN_PX ? null : (
            <ConvAgentsLine phone={phone} background={live?.background?.agent ?? 0} />
          )}
          {phone ? toLine : null}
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
                onClick={goToEnd}
                {...lp.bind}
              >
                <ConvIcon name="latest" phone />
                {newer > 0 ? <span className="kb-convview__latest-count" data-count={chipCount(newer)} aria-hidden="true" /> : null}
              </button>
            ) : null
          ) : null}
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
              <span className="kb-convview__foottext">{footerLine}</span>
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
            /* One row under the list, the same height with and without Latest, so the list never moves for
               it; Latest is beside the footer's text, never over a line of the conversation. */
            <div className="kb-convview__foot" data-testid="convview-foot">
              <p
                className={`kb-convview__footer${kind === "stale" ? " kb-convview__footer--stale" : ""}`}
                data-testid="convview-footer"
                data-state={kind}
                {...(tailOn ? { "data-tail": "on" } : {})}
                title={kind === "stalled" ? STALLED_TITLE : undefined}
              >
                {footerLine}
                {kind === "idle" || kind === "stale" ? <span className="kb-convview__hintcap">. {LIVE_CAPTURE_HINT}</span> : null}
              </p>
              {toLine}
              {!atEnd ? (
                <button
                  type="button"
                  className="kb-convview__latest"
                  data-testid="convview-latest"
                  title="Go to the latest turn"
                  onMouseDown={keepFocus}
                  onClick={goToEnd}
                >
                  <ConvIcon name="latest" phone={false} />
                  Latest
                </button>
              ) : null}
            </div>
          )}
          {props.stripRows !== undefined && props.cellPx !== undefined && props.maxStripRows !== undefined && props.onStripRows ? (
            <ConvViewDivider stripRows={props.stripRows} cellPx={props.cellPx} max={props.maxStripRows} onChange={props.onStripRows} />
          ) : null}
          </div>
          {offered && (phone || picked.at !== null) ? <QuoteButton at={picked.at} phone={phone} onQuote={quotePicked} /> : null}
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
  return (
    <>
      <ConvFullContext.Provider value={turns.loadFull}>
        <AgentsFeed termId={termId} sid={sid} presumed={props.presumed} working={working} background={live?.background?.agent ?? 0}>
          {view}
        </AgentsFeed>
      </ConvFullContext.Provider>
      {saving !== null ? (
        <SaveAnswerSheet
          answer={saving}
          sid={sid}
          liveName={live?.name ?? live?.title}
          liveProject={live?.project}
          phone={phone}
          onClose={endSaving}
        />
      ) : null}
    </>
  );
}));
