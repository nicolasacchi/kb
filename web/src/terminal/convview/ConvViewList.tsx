// CVVIEW - the scrolling turn list of the Conversation view. Text nodes only.
//
// One scroller. A short list renders plain, one row per human-turn block. Above WINDOW_BLOCKS blocks
// or WINDOW_TURNS turns it is windowed with @tanstack/react-virtual, and a long block is cut into
// rows of a few turns (`convRows.ts`), so an agent's run of hundreds of turns under one prompt
// mounts only the turns near the screen. The rows' keys survive a prepend, and with them every
// measured height. Whatever a row must not lose while it is unmounted (folds, opened runs, opened
// results, the reading place) lives here or in the view, by turn id.
//
// The place is always held by a TURN (`placeRef`, `aim`), never by a pixel offset: a windowed list
// knows the heights of its unmounted rows only as guesses. Going to a turn takes two steps: scroll to
// its row, then, once the row is mounted, put the turn itself where it belongs (`putBack`, run after
// every commit and for a few frames while the rows measure themselves). A "Load earlier" prepend is
// the same move: the turn at the edge is put back where it was.
//
// What is being read never moves by itself. A new layout (another text size, another
// width) puts the element at the top edge back there (`readingPlace.ts`); a list at its
// end stays at its end. While text is selected in the list, the blocks that hold the
// selection keep the content they had (replacing a text node would drop the highlight)
// and the list does not follow new turns. Nor does it while a Run button waits
// for its confirm: the button stays under the pointer.
//
// CONVFOLD - folding is per block and reversible. Each item has an optional override
// ("open" | "folded") keyed `${turn.id}:${index}:${kind}`; the effective state is the override,
// else the kind default (`effectiveOpen`). A fold line opens its block, a chevron on an open
// tool block (or on a non-tool block that was opened from its fold line) folds it again.
// Precedence, in order:
//   1. The find's ACTIVE hit forces its own block open whatever the override says (the chevron is
//      then aria-disabled "Held open by find"); when the hit moves on or find closes, the stored
//      override (or the kind default) applies again. A match that is not the active hit never
//      opens anything.
//   2. A per-block override beats the kind default...
//   3. ...except that flipping a kind chip clears every override of that kind, so the chip still
//      means "all of this kind now". Overrides of other kinds survive.
//
// CVRICH1 - work runs (desktop with `foldWork`; the phone keeps its own run fold, PHUICONV). Inside
// one human-turn block, consecutive tool calls, shell commands and thoughts that rules 2 and 3 leave
// folded show as ONE "Worked N steps" row at the first of them, across assistant turns. Hidden items
// and time gaps do not end a run and fold away with it; a turn that lies wholly inside a run that
// began in an earlier turn renders nothing, not even its head. A run of one is not grouped: it is
// its ordinary fold line. Relative to the three rules above (the layout is `workLayout`, convKinds):
//   a. Rule 1 still wins: the active hit shows its own row and splits the folded run around itself.
//   b. Rules 2 and 3 decide membership: an item that is open (by its override or its kind chip) is
//      not a member. It stands as its own row and ends the run on both sides, as prose does.
//   c. The run row opens its run: it stays as a header and every step renders as it does with
//      foldWork off (its own fold line, turn heads and time gaps back). The open state is keyed by
//      the run's first member, so a run that grows at its end keeps it. An OPENED run reaches the
//      end of its stretch of work items whatever is opened or folded inside it: opening one step
//      never folds the steps after it. A kind chip flip clears overrides (rule 3), never run states.
// State is browser-local and per list instance: not persisted, nothing on the server.

import {
  Fragment,
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  useContext,
  type ReactElement,
} from "react";
import { elementScroll, useVirtualizer, type Range } from "@tanstack/react-virtual";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { Icon } from "@kb/ui/icons";
import { PresumedCaption } from "../BindingChip";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvMarkdown } from "./ConvMarkdown";
import { ConvBlockHostContext, type ConvBlockHost } from "./confirmGuard";
import { ConvRunContext } from "./ConvRun";
import { ConvOpenedContext, ConvToolLine } from "./ConvToolLine";
import { ConvLeftBehind } from "./ConvLeftBehind";
import { ConvWayLine } from "./ConvWayLine";
import { ConvHighlightContext, ConvText, copyText, keepFocus } from "./ConvText";
import {
  decisionKinds,
  effectiveOpen,
  foldKey,
  foldLine,
  isActiveHit,
  isOpen,
  KIND_CHIPS,
  kindOf,
  pictureCount,
  sameTurnWork,
  type FoldOverride,
  type ItemKind,
  type KindStates,
  type TurnBlock,
  type TurnWork,
  type WorkRun,
  type WorkSpan,
} from "./convKinds";
import {
  blockKey,
  blockRows,
  blockTurns,
  drawnTurn,
  estimateRowPx,
  indexRows,
  keptPlace,
  layoutBlocks,
  mountedRows,
  openingPlace,
  rowIndexOf,
  rowLabel,
  sameOverridesFor,
  splitRows,
  withHeld,
  type BlockLayout,
  type Drawn,
  type EdgeTurn,
  type HeldSelection,
  type ListRow,
} from "./convRows";
import type { LinkCtx } from "./convLinks";
import { sameLeftLine, type LeftLine, type ListLeft } from "./leftBehind";
import { edgeTurns, placeDelta, readPlace, type ConvPlace, type ReadingPlace } from "./readingPlace";
import type { ReaderMove } from "./readerKeys";
import type { WentBack } from "./useWentBack";
import { roomStill, roomUnder } from "./roomUnder";
import type { WayLines } from "../../lib/sessionWays";
import { peerLabel } from "../../lib/peerMessage";
import { OtherSessionLink } from "../../components/sessions/OtherSessionLink";
import { agentName } from "../harnessCaps";
import { answerText, promptText } from "./convState";
import { WorkflowAgents, WorkflowEnd } from "../agents/WorkflowTable";
import { ConvSaveContext } from "./save/saveContext";
import { FromHereContext } from "../ways/context";
import { FROM_HERE, isMine } from "../ways/waysModel";
import { ConvQuoteContext } from "../quote/quoteContext";
import { ConvProvisionalContext } from "./tailContext";
import { IN_PROGRESS, IN_PROGRESS_COPY_TITLE, IN_PROGRESS_FROM_TITLE } from "./tailText";

export type { ConvPlace } from "./readingPlace";

/** A list with more blocks than this, or more turns than WINDOW_TURNS, is windowed. */
export const WINDOW_BLOCKS = 40;
export const WINDOW_TURNS = 60;
const AT_END_SLOP_PX = 4;

/** The list's own size, where it starts under the chrome, and how far it is scrolled. */
interface ScrollerBox {
  w: number;
  h: number;
  top: number;
  at: number;
}
const scrollerBox = (el: HTMLElement): ScrollerBox => ({ w: el.clientWidth, h: el.clientHeight, top: el.offsetTop, at: el.scrollTop });
/** CVPERF: a scroll that leaves the top within this many client heights loads the older window. */
export const NEAR_TOP_SCREENS = 1.5;
/** CVPERF: a list shorter than this many client heights asks for older turns by itself... */
const FILL_SCREENS = 2;
/**
 * A scroll event loads older turns only within this long after the operator's own input on the
 * list (wheel, touch, pointer): the scroll the list makes itself (opening at the newest turn, a
 * restored place, a jump) never fires a load. Long enough for a touch fling to finish.
 */
const INTENT_MS = 2500;
const SETTLE_MS = 1000;
/** Going to the line leaves it this far (px) under the list's top edge, with the end of what came before it. */
const LINE_GAP_PX = 56;
const SCROLL_KEYS = new Set(["Home", "PageUp", "PageDown", "ArrowUp", "ArrowDown", "End", " "]);
/** ...at most this many times per mount (a window that adds nothing visible must not loop). */
const MAX_AUTO_FILLS = 2;
/** After a new layout the place is put back for this many frames: rows measure themselves over a few. */
const HOLD_FRAMES = 4;
/** Within one frame, putting the place back mounts rows, which measure themselves and move it again: this often at most. */
const MAX_PASSES = 10;
/** A jump to a find hit holds its mark longer: the highlight and the rows around it are drawn after the jump. */
const MARK_HOLD_FRAMES = 30;
/** The share of the list's height a page key moves, so a line or two stays in sight. */
const PAGE_SHARE = 0.9;

/**
 * Test seam: called with the turn id every time a `TurnView` body renders, so a test can
 * count which rows a capture re-rendered. Null (a no-op) in production.
 */
export const convRenderProbe: { current: ((turnId: string) => void) | null } = { current: null };

export interface ConvListHandle {
  /**
   * Scroll this turn (or the run it is folded into) to the top, mounted or not; false when it is not loaded.
   * `toMark`: then keep the find's active mark in that turn a quarter of the list below its top until the rows
   * are measured.
   */
  jumpTo(turnId: string, toMark?: boolean): boolean;
  /** Scroll the line before a turn into view; false without one. */
  jumpToLine(): boolean;
  scrollToEnd(): void;
  scrollByPx(dy: number): void;
  /** One of the reader's scroll keys. */
  move(to: ReaderMove): void;
  /** Whether the list is at its end right now (measured). */
  isAtEnd(): boolean;
  /** Put the keyboard on the list. */
  focus(): void;
  /** The text was wrapped again without the list knowing (a drag of its edges): the reader's place is put back. */
  rewrapped(): void;
}

/** A line of text drawn before the turn `id`. */
export interface ListLine {
  id: string;
  text: string;
}

interface Props {
  blocks: readonly TurnBlock[];
  hiddenSubagent: number;
  visibleCount: number;
  total: number;
  canLoadOlder: boolean;
  loadingOlder: boolean;
  onLoadOlder(): void;
  states: KindStates;
  linkCtx: LinkCtx;
  presumed: boolean;
  /** Restored once, when the first blocks arrive; null = open at the newest turn. */
  place: ConvPlace | null;
  /** The turns the place needs are still being read: placing waits for them. */
  placePending?: boolean;
  /** Changes with the text size and the column's width: the place holds across the change. */
  textKey?: string;
  onPlace(p: ConvPlace): void;
  onAtEnd(atEnd: boolean): void;
  /** Names the agent in the copy tooltip; defaults to claude. */
  harness?: string;
  /**
   * TAILSPA: changes whenever the live tail grew the list. A reader pinned to the end follows it; a
   * reader who scrolled up is never moved. Absent = no live tail (nothing follows).
   */
  followKey?: string;
  /**
   * LIVEWORDS: the message being written (`ConvWriting`), after the last turn. It is no turn: it has no id, no
   * place to remember and nothing to fold, and the finished message takes its place as a turn or a part of one.
   * While nothing is written it may hold the points of the last answer (`AnswerPoints`), which are no turn either.
   */
  writing?: ReactElement | null;
  /**
   * CVRICH1: group runs of folded tool calls and thoughts under one row. Desktop only (the phone
   * view ignores it and keeps its own run fold). Absent = on, the preference's own default.
   */
  foldWork?: boolean;
  /** The operator scrolls the list: wheel, touch, scroll key or scrollbar. */
  onOwnScroll?: () => void;
  /** "New since you looked", before the first new turn. Must keep its identity while it says the same. */
  line?: ListLine | null;
  /** WAYS-LEFT: where the conversation went back. Must keep its identity while it says the same. Absent = nowhere. */
  left?: ListLeft | null;
  /** Show the messages of such a line there, or fold them again. */
  onLeft?(line: LeftLine): void;
  /** WAYS-SEEN: where other sessions part from this one. Must keep its identity while it says the same. */
  ways?: WayLines | null;
  /** WAYS-BUTTON: the terminal went back, and the turns from one on are gone. What is on the screen stays where it is. */
  went?: WentBack | null;
  /**
   * The test id of the scroller. The view finds ITS OWN list by the default one (the keyboard's way back
   * from Find, the phone's touch rule, the e2e suite), so a list drawn inside another part of the view
   * must name a different one. Absent = `convview-scroll`.
   */
  scrollTestId?: string;
  /** Desktop: the edges that set the column's width (`ConvWidthEdges`), first in the scroller. */
  edges?: ReactElement | null;
}

/** The find's active mark in this turn. Right after a jump the active mark can still be the previous hit's. */
function activeMarkIn(list: HTMLElement, turnId: string): HTMLElement | undefined {
  return Array.from(list.querySelectorAll<HTMLElement>('mark[data-active="true"]')).find(
    (m) => m.closest<HTMLElement>("[data-turn]")?.dataset.turn === turnId,
  );
}

function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function timeOf(ts: string | null): string | null {
  if (!ts) return null;
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return null;
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

const copy = copyText;

/** A quiet "N min later" for a TimeGap item; null under a minute (not worth a line). */
export function gapText(secs: number): string | null {
  if (!Number.isFinite(secs) || secs < 60) return null;
  const m = Math.round(secs / 60);
  if (m < 60) return `${m} min later`;
  const h = Math.round(m / 60);
  if (h < 48) return `${h} h later`;
  return `${Math.round(h / 24)} days later`;
}

interface ItemProps {
  turn: Turn;
  item: Item;
  index: number;
  kind: ItemKind;
  states: KindStates;
  /** The fold key of this item face (`data-fold-key` on its toggle). */
  itemKey: string;
  /** Effective open state before the find's force. */
  open: boolean;
  override: FoldOverride | undefined;
  /** `from` is the clicked toggle (the scroll anchor and the focus handoff read it). */
  onToggle(next: boolean, from: HTMLElement | null): void;
  linkCtx: LinkCtx;
}

function ItemRow({ turn, item, index, kind, states, itemKey, open, override, onToggle, linkCtx }: ItemProps): ReactElement | null {
  const hl = useContext(ConvHighlightContext);
  const phone = useContext(ConvPhoneContext);
  if (kind === "system") return null;
  const hitKey = `${turn.id}:${index}`;
  // The find's active hit shows its own line open (that hit only; the fold state is untouched).
  const forced = isActiveHit(hl.activeKey, hitKey);
  if (!open && !forced) {
    const fl = foldLine(kind, item);
    return (
      <button
        type="button"
        className="kb-convview__fold"
        data-kb-kind={kind}
        data-testid="convview-fold"
        data-fold-key={itemKey}
        aria-expanded="false"
        title="Show this line"
        onMouseDown={keepFocus}
        onClick={(e) => onToggle(true, e.currentTarget)}
      >
        <span className="kb-convview__fold-text">{fl.text || kind}</span>
        {item.item === "WorkflowCard" ? <WorkflowEnd taskId={item.task_id} /> : null}
        <span className="kb-convview__fold-chars">{fl.chars} chars</span>
      </button>
    );
  }
  let body: ReactElement;
  switch (item.item) {
    case "Prose":
      body =
        kind === "claude" ? (
          <ConvMarkdown text={item.text} ctx={linkCtx} hitKey={hitKey} />
        ) : (
          <ConvText text={item.text} ctx={linkCtx} hitKey={hitKey} />
        );
      break;
    case "Command":
      body = <ConvText text={item.args ? `${item.name} ${item.args}` : item.name} ctx={linkCtx} hitKey={hitKey} />;
      break;
    case "Decision":
      body = <ConvText text={kind === "mine" ? (item.answer ?? "") : item.prompt} ctx={linkCtx} hitKey={hitKey} />;
      break;
    case "ToolCall":
      body = (
        <ConvToolLine
          item={item}
          ctx={linkCtx}
          hitKey={hitKey}
          ordinal={turn.ordinal}
          fold={{ foldKey: itemKey, held: forced, onFold: (from) => onToggle(false, from) }}
        />
      );
      break;
    case "KbCommand":
      body = <ConvText text={`kb ${item.verb} ${item.args}`} ctx={linkCtx} hitKey={hitKey} />;
      break;
    case "Thinking":
      // CVRICH1: only a thinking item with text reaches here (an empty one is `system`).
      // RUN: a command in the agent's reasoning is not one it handed to the operator; Run is off here.
      body = (
        <ConvRunContext.Provider value={null}>
          <ConvMarkdown text={item.text ?? ""} ctx={linkCtx} hitKey={hitKey} />
        </ConvRunContext.Provider>
      );
      break;
    case "TaskEvent":
      body = <ConvText text={`${item.subject} (${item.transition})`} ctx={linkCtx} hitKey={hitKey} />;
      break;
    case "PeerMessage":
      // PEERMSG: shown as text, never as the agent's Markdown, and with nothing in it to run.
      body = (
        <>
          <div className="kb-convview__peerhead">
            <b dir="auto">{peerLabel(item.sent, item.name)}</b>
            <OtherSessionLink item={item} className="kb-convview__leftbtn" />
          </div>
          <ConvText text={item.text} ctx={linkCtx} hitKey={hitKey} />
        </>
      );
      break;
    case "WorkflowCard":
      body = (
        <>
          <ConvText text={[item.name, item.description].filter(Boolean).join(": ")} ctx={linkCtx} hitKey={hitKey} />
          <WorkflowAgents taskId={item.task_id} />
        </>
      );
      break;
    default:
      return null;
  }
  // A non-tool block gets a chevron only when it is open because of its own override (opened from
  // its fold line). Default-open prose gets none, so it can never be folded by a user override: the
  // only fold of such a block is its kind chip. A folded block that the find holds open shows the same
  // chevron, disabled like a tool block's ("Held open by find"), so the hold reads the same everywhere.
  const itemChevron = item.item !== "ToolCall" && ((override === "open" && !isOpen(kind, states)) || (forced && !open));
  const md = kind === "thinking" || (item.item === "Prose" && kind === "claude");
  return (
    <div
      className={`kb-convview__item${md ? " kb-convview__item--md" : ""}${kind === "thinking" ? " kb-convview__item--thinking" : ""}${item.item === "ToolCall" ? " kb-convview__item--tool" : ""}${itemChevron ? " kb-convview__item--fold" : ""}`}
      data-kb-kind={kind}
      data-testid="convview-item"
    >
      {itemChevron ? (
        <button
          type="button"
          className="kb-convview__itemfold"
          data-testid="convview-itemfold"
          data-fold-key={itemKey}
          aria-expanded="true"
          aria-label="Fold this line"
          title={forced ? "Held open by find" : "Fold this line"}
          {...(forced ? { "aria-disabled": true } : {})}
          onMouseDown={keepFocus}
          onClick={(e) => {
            if (!forced) onToggle(false, e.currentTarget);
          }}
        >
          <ConvIcon name="chevron" phone={phone} />
        </button>
      ) : null}
      {body}
    </div>
  );
}

/** One folded item of a phone fold run. */
interface RunMember {
  key: string;
  item: Item;
  index: number;
  kind: ItemKind;
  override: FoldOverride | undefined;
}

const RUN_NOUN: Record<ItemKind, [string, string]> = {
  tools: ["tool call", "tool calls"],
  shell: ["shell command", "shell commands"],
  thinking: ["thought", "thoughts"],
  mine: ["prompt", "prompts"],
  claude: ["answer", "answers"],
  peer: ["message", "messages"],
  system: ["item", "items"],
};

/** "6 tool calls" for a run of one kind, "6 items" for a mixed one. */
export function runLabel(kinds: readonly ItemKind[]): string {
  const n = kinds.length;
  const first = kinds[0];
  if (first === undefined || !kinds.every((k) => k === first)) return plural(n, "item");
  return `${n} ${RUN_NOUN[first][n === 1 ? 0 : 1]}`;
}

interface RunProps {
  turn: Turn;
  members: readonly RunMember[];
  states: KindStates;
  linkCtx: LinkCtx;
  onToggle(key: string, next: boolean, from?: HTMLElement | null): void;
}

/**
 * PHUICONV: the phone folds a RUN of consecutive folded items into ONE summary row (Layers, the
 * count, a chevron) instead of a dashed row each. A tap opens every item of the run. The find's
 * active hit still shows its own line open: it splits the run around itself.
 */
function PhoneRun({ turn, members, states, linkCtx, onToggle }: RunProps): ReactElement {
  const hl = useContext(ConvHighlightContext);
  const segments: Array<{ forced: RunMember } | { run: RunMember[] }> = [];
  for (const m of members) {
    const forced = isActiveHit(hl.activeKey, `${turn.id}:${m.index}`);
    const last = segments[segments.length - 1];
    if (forced) segments.push({ forced: m });
    else if (last && "run" in last) last.run.push(m);
    else segments.push({ run: [m] });
  }
  return (
    <>
      {segments.map((seg) => {
        if ("forced" in seg) {
          const m = seg.forced;
          return (
            <ItemRow
              key={m.key}
              turn={turn}
              item={m.item}
              index={m.index}
              kind={m.kind}
              states={states}
              itemKey={m.key}
              open={false}
              override={m.override}
              onToggle={(next, from) => onToggle(m.key, next, from)}
              linkCtx={linkCtx}
            />
          );
        }
        const kinds = seg.run.map((m) => m.kind);
        const label = runLabel(kinds);
        const only = kinds.every((k) => k === kinds[0]) ? kinds[0] : "mixed";
        return (
          <button
            key={`${seg.run[0].key}:run`}
            type="button"
            className="kb-convview__fold kb-convview__fold--run"
            data-kb-kind={only}
            data-testid="convview-fold"
            data-run={seg.run.length}
            data-fold-key={seg.run[0].key}
            data-fold-members={seg.run.map((m) => m.key).join(" ")}
            aria-expanded="false"
            aria-label={`Show ${label}`}
            title={`Show ${label}`}
            onMouseDown={keepFocus}
            onClick={(e) => {
              const from = e.currentTarget;
              seg.run.forEach((m, i) => onToggle(m.key, true, i === 0 ? from : null));
            }}
          >
            <Icon.Layers width={16} height={16} aria-hidden="true" focusable={false} />
            <span className="kb-convview__fold-text">{label}</span>
            <Icon.ChevDown width={16} height={16} aria-hidden="true" focusable={false} />
          </button>
        );
      })}
    </>
  );
}

/** The `data-fold-key` of a work run's row: never an item's own key, so both can be in the DOM at once. */
const workRowKey = (runKey: string): string => `${runKey}:run`;

const WORK_KINDS = ["tools", "shell", "thinking"] as const;

/**
 * CVRICH1: the one row of a work run. Folded it stands for every step; opened it stays as the
 * header of the steps below it. The same button either way, so the keyboard stays on it.
 */
function WorkRow({ run, onRun }: { run: WorkRun; onRun: RowProps["onRun"] }): ReactElement {
  const parts: string[] = [];
  for (const k of WORK_KINDS) if (run[k] > 0) parts.push(`${run[k]} ${RUN_NOUN[k][run[k] === 1 ? 0 : 1]}`);
  return (
    <button
      type="button"
      className="kb-convview__work"
      data-testid="convview-work"
      data-fold-key={workRowKey(run.key)}
      {...(run.open ? {} : { "data-fold-members": run.members.join(" ") })}
      aria-expanded={run.open}
      title={run.open ? "Fold these steps" : "Show these steps"}
      onMouseDown={keepFocus}
      onClick={(e) => onRun(run.key, !run.open, e.currentTarget)}
    >
      <ConvIcon name="chevron" phone={false} />
      <span className="kb-convview__work-label">Worked</span>{" "}
      <span className="kb-convview__work-steps">{plural(run.tools + run.shell + run.thinking, "step")}</span>{" "}
      <span className="kb-convview__work-parts">{parts.join(", ")}</span>
      {run.failed > 0 ? (
        <>
          {" "}
          <span className="kb-convview__work-failed">{`${run.failed} failed`}</span>
        </>
      ) : null}
    </button>
  );
}

interface RowProps {
  states: KindStates;
  linkCtx: LinkCtx;
  overrides: ReadonlyMap<string, FoldOverride>;
  onToggle(key: string, next: boolean, from?: HTMLElement | null): void;
  /** CVRICH1: open or fold the work run keyed by its first member. */
  onRun(key: string, next: boolean, from: HTMLElement | null): void;
  harness: string;
}

interface TurnProps extends RowProps {
  turn: Turn;
  /** CVRICH1: what the block's work runs do to this turn; undefined when none touches it. */
  work: TurnWork | undefined;
  /** The conversation left this turn behind. */
  left: boolean;
}

interface RowViewProps extends RowProps {
  row: ListRow;
  /** The line, for the row that holds its turn. */
  line: ListLine | null;
  /** The lines where the conversation went back, and which turns were left. */
  left: ListLeft | null;
  onLeft(line: LeftLine, from: HTMLElement): void;
  /** The lines where other sessions part, and those that show each of theirs. */
  ways: WayLines | null;
  openWays: ReadonlySet<string>;
  onWay(key: string, from: HTMLElement): void;
}

const NO_SPANS: readonly WorkSpan[] = [];

const turnPropsEqual = (p: TurnProps, n: TurnProps): boolean =>
  p.turn === n.turn &&
  p.states === n.states &&
  p.linkCtx === n.linkCtx &&
  p.onToggle === n.onToggle &&
  p.onRun === n.onRun &&
  p.harness === n.harness &&
  p.left === n.left &&
  sameTurnWork(p.work, n.work) &&
  sameOverridesFor([p.turn.id], p.overrides, n.overrides);

const rowPropsEqual = (p: RowViewProps, n: RowViewProps): boolean =>
  p.line === n.line &&
  p.onLeft === n.onLeft &&
  (p.left === n.left ||
    n.row.turns.every((t) => sameLeftLine(p.left?.before.get(t.id), n.left?.before.get(t.id)) && p.left?.ids.has(t.id) === n.left?.ids.has(t.id))) &&
  p.onWay === n.onWay &&
  ((p.ways === n.ways && p.openWays === n.openWays) || n.row.turns.every((t) => !p.ways?.before.has(t.id) && !n.ways?.before.has(t.id))) &&
  p.row.end === n.row.end &&
  blockKey(p.row.block) === blockKey(n.row.block) &&
  p.states === n.states &&
  p.linkCtx === n.linkCtx &&
  p.onToggle === n.onToggle &&
  p.onRun === n.onRun &&
  p.harness === n.harness &&
  p.row.turns.length === n.row.turns.length &&
  p.row.turns.every((t, i) => t === n.row.turns[i] && sameTurnWork(p.row.work.get(t.id), n.row.work.get(t.id))) &&
  sameOverridesFor(
    n.row.turns.map((t) => t.id),
    p.overrides,
    n.overrides,
  );

const TurnView = memo(function TurnView(props: TurnProps): ReactElement {
  const { turn, states, linkCtx, overrides, onToggle, onRun, harness, work } = props;
  convRenderProbe.current?.(turn.id);
  const phone = useContext(ConvPhoneContext);
  const inProgress = useContext(ConvProvisionalContext) === turn.id;
  const human = turn.role === "human";
  // "Save to kb" is for a written answer: not for a prompt, nor for a turn that only ran tools.
  const save = useContext(ConvSaveContext);
  const quote = useContext(ConvQuoteContext);
  const written = !human && turn.items.some((it) => it.item === "Prose" && it.text.trim() !== "");
  const onSave = save !== null && written ? () => save(turn) : null;
  // WAYS-BUTTON: on what the person wrote, also on what the conversation left behind.
  const ask = useContext(FromHereContext);
  const fromHere = ask !== null && human && isMine(turn) ? () => ask(turn) : null;
  const time = timeOf(turn.ts);
  const rows: ReactElement[] = [];
  // PHUICONV: on the phone, consecutive folded items collect here and flush as ONE summary row.
  let run: RunMember[] = [];
  const flushRun = (): void => {
    if (run.length === 0) return;
    rows.push(<PhoneRun key={`${run[0].key}:run`} turn={turn} members={run} states={states} linkCtx={linkCtx} onToggle={onToggle} />);
    run = [];
  };
  // CVRICH1: a work run's row stands at its first member; the items the run folds away render nothing.
  const spans = work?.spans ?? NO_SPANS;
  let si = 0;
  turn.items.forEach((item, i) => {
    while (si < spans.length && i > Math.max(spans[si].from, spans[si].to)) si += 1;
    const span = si < spans.length ? spans[si] : null;
    if (span && i >= span.from) {
      if (i === span.from && span.run) rows.push(<WorkRow key={workRowKey(span.run.key)} run={span.run} onRun={onRun} />);
      if (i <= span.to) return;
    }
    if (item.item === "TimeGap") {
      const g = gapText(item.secs);
      if (g) {
        flushRun();
        rows.push(
          <div key={`${turn.id}:${i}:gap`} className="kb-convview__gap" data-testid="convview-gap">
            {g}
          </div>,
        );
      }
      return;
    }
    const faces: ItemKind[] = [];
    if (item.item === "Decision") {
      const f = decisionKinds(item);
      faces.push(f.prompt);
      if (f.answer) faces.push(f.answer);
    } else {
      faces.push(kindOf(turn, item));
    }
    for (const kind of faces) {
      const key = foldKey(turn.id, i, kind);
      const override = overrides.get(key);
      const open = effectiveOpen(kind, states, override);
      // A message of another session keeps its own line: it says who wrote.
      if (phone && kind !== "system" && kind !== "peer" && !open) {
        run.push({ key, item, index: i, kind, override });
        continue;
      }
      flushRun();
      rows.push(
        <ItemRow
          key={key}
          turn={turn}
          item={item}
          index={i}
          kind={kind}
          states={states}
          itemKey={key}
          open={open}
          override={override}
          onToggle={(next, from) => onToggle(key, next, from)}
          linkCtx={linkCtx}
        />,
      );
    }
  });
  flushRun();
  const pictures = pictureCount(turn);
  const copyAnswer = human ? null : (
    <button
      type="button"
      className="kb-convview__copy"
      data-testid="convview-copy-answer"
      aria-label="Copy answer"
      title={inProgress ? IN_PROGRESS_COPY_TITLE : `Copies ${agentName(harness)}'s written answer for this turn. Tool output is not included.`}
      {...(inProgress ? { "aria-disabled": true } : {})}
      onMouseDown={keepFocus}
      onClick={() => (inProgress ? undefined : copy(answerText(turn)))}
    >
      <ConvIcon name="copy" phone={phone} />
    </button>
  );
  return (
    <div
      className={`kb-convview__turn kb-convview__turn--${human ? "human" : "assistant"}${onSave !== null ? " kb-convview__turn--acts" : ""}${fromHere !== null ? " kb-convview__turn--from" : ""}${props.left ? " kb-convview__turn--left" : ""}`}
      data-turn={turn.id}
      data-testid="convview-turn"
    >
      <div className={`kb-convview__turnhead${inProgress ? " kb-convview__turnhead--prov" : ""}`}>
        {time ? <span className="kb-convview__time">{time}</span> : null}
        {inProgress ? (
          <span className="kb-convview__prov" data-testid="convview-provisional" aria-label={IN_PROGRESS}>
            {IN_PROGRESS}
          </span>
        ) : null}
        {fromHere === null ? null : (
          <button
            type="button"
            className="kb-convview__from"
            data-testid="convview-from-here"
            title={inProgress ? IN_PROGRESS_FROM_TITLE : "Try another way from this message, or go back to it"}
            {...(inProgress ? { "aria-disabled": true } : {})}
            onMouseDown={keepFocus}
            onClick={() => (inProgress ? undefined : fromHere())}
          >
            {FROM_HERE}
          </button>
        )}
        {human ? (
          <button
            type="button"
            className="kb-convview__copy"
            data-testid="convview-copy-prompt"
            aria-label="Copy prompt"
            title={inProgress ? IN_PROGRESS_COPY_TITLE : "Copy prompt"}
            {...(inProgress ? { "aria-disabled": true } : {})}
            onMouseDown={keepFocus}
            onClick={() => (inProgress ? undefined : copy(promptText(turn)))}
          >
            <ConvIcon name="copy" phone={phone} />
          </button>
        ) : onSave !== null && !inProgress ? (
          <span className="kb-convview__acts">
            <button
              type="button"
              className="kb-convview__copy"
              data-testid="convview-save-answer"
              aria-label="Save to kb"
              title="Save this answer to kb as a note"
              onMouseDown={keepFocus}
              onClick={onSave}
            >
              <Icon.Note width={phone ? 20 : 14} height={phone ? 20 : 14} aria-hidden="true" focusable={false} />
            </button>
            {quote !== null ? (
              <button
                type="button"
                className="kb-convview__copy"
                data-testid="convview-quote-answer"
                aria-label="Quote answer"
                title="Put this answer on the prompt, quoted"
                onMouseDown={keepFocus}
                onClick={() => quote(answerText(turn))}
              >
                <Icon.Quote width={phone ? 20 : 14} height={phone ? 20 : 14} aria-hidden="true" focusable={false} />
              </button>
            ) : null}
            {copyAnswer}
          </span>
        ) : (
          copyAnswer
        )}
      </div>
      {rows}
      {pictures > 0 ? (
        <div className="kb-convview__picrow">
          <span className="kb-convview__pics" data-testid="convview-pictures">
            {plural(pictures, "picture")}
          </span>
        </div>
      ) : null}
    </div>
  );
}, turnPropsEqual);

// Each turn is handed only its own part of its block's work runs (compared by value in turnPropsEqual,
// so an untouched turn stays put).
const RowView = memo(function RowView({ row, line, left, onLeft, ways, openWays, onWay, ...rest }: RowViewProps): ReactElement {
  const back = (id: string): ReactElement | null => {
    const at = left?.before.get(id);
    return at === undefined ? null : <ConvLeftBehind line={at} onShow={onLeft} />;
  };
  const other = (id: string): ReactElement | null => {
    const at = ways?.before.get(id);
    return at === undefined ? null : <ConvWayLine line={at} open={openWays.has(at.key)} onShow={onWay} />;
  };
  return (
    <section
      className={`kb-convview__block${row.end ? "" : " kb-convview__block--part"}`}
      data-testid="convview-block"
      data-block={blockKey(row.block)}
    >
      {row.turns.map((t) => (
        <Fragment key={t.id}>
          {other(t.id)}
          {back(t.id)}
          {line !== null && line.id === t.id ? (
            <p className="kb-convview__since" data-testid="convview-since">
              {line.text}
            </p>
          ) : null}
          <TurnView turn={t} work={row.work.get(t.id)} left={left?.ids.has(t.id) === true} {...rest} />
        </Fragment>
      ))}
    </section>
  );
}, rowPropsEqual);

const drawnTurns = (list: HTMLElement): HTMLElement[] => Array.from(list.querySelectorAll<HTMLElement>("[data-turn]"));

/** Where an element begins, from the top of the list. */
const startOf = (list: HTMLElement, el: HTMLElement): number => el.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop;

/** The height of the list without the room under it. Not `scrollHeight`: a short list says the height that shows. */
const heightWithout = (list: HTMLElement, room: HTMLElement): number => startOf(list, room) + Number.parseFloat(getComputedStyle(list).paddingBottom || "0");

/** Where the last drawn turn ends, from the top of the list. */
function turnsEnd(list: HTMLElement): number {
  const rows = list.querySelector<HTMLElement>(".kb-convview__virt") ?? Array.from(list.querySelectorAll<HTMLElement>("[data-block]")).at(-1);
  return rows ? rows.getBoundingClientRect().bottom - list.getBoundingClientRect().top + list.scrollTop : 0;
}

/** The id of the turn a node is in. A node between two turns (a range can end there) counts as in the first turn of its row. */
function turnIdAt(n: Node | null): string | undefined {
  const el = n instanceof Element ? n : n?.parentElement;
  const turn = el?.closest<HTMLElement>("[data-turn]") ?? el?.closest("[data-block]")?.querySelector<HTMLElement>("[data-turn]");
  return turn?.dataset.turn;
}

/** What the document's selection holds of this list; null when it holds nothing. */
function heldIn(list: HTMLElement, shown: readonly TurnBlock[], prev: HeldSelection | null): HeldSelection | null {
  const sel = document.getSelection();
  if (!sel || sel.isCollapsed) return null;
  const ends = new Set<string>();
  for (const n of [sel.anchorNode, sel.focusNode]) {
    const id = n && list.contains(n) ? turnIdAt(n) : undefined;
    if (id !== undefined) ends.add(id);
  }
  if (ends.size === 0) return null;
  const hits: Array<{ id: string; block: number }> = [];
  shown.forEach((b, block) => {
    for (const t of blockTurns(b)) if (ends.has(t.id)) hits.push({ id: t.id, block });
  });
  if (hits.length === 0) return null;
  const a = hits[0];
  const z = hits[hits.length - 1];
  if (prev && prev.from === a.id && prev.to === z.id) return prev;
  return { from: a.id, to: z.id, blocks: shown.slice(a.block, z.block + 1) };
}

export const ConvViewList = forwardRef<ConvListHandle, Props>(function ConvViewList(props, ref): ReactElement {
  const { states, linkCtx, place, onPlace, onAtEnd } = props;
  const harness = props.harness ?? "claude";
  const phone = useContext(ConvPhoneContext);
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const [held, setHeld] = useState<HeldSelection | null>(null);
  // How many Run buttons are armed (one, or none).
  const [armed, setArmed] = useState(0);
  // While text is selected, or a button waits for its confirm, new turns do not move the list.
  const holding = held !== null || armed > 0;
  // The turn whose control has the keyboard. In a windowed list its row stays mounted, or the keyboard would
  // fall to the page; a plain list only needs to know at the moment it becomes windowed.
  const focusedRef = useRef<string | undefined>(undefined);
  const [focused, setFocused] = useState<string | undefined>(undefined);
  const blocks = useMemo(() => (held ? withHeld(props.blocks, held.blocks) : props.blocks), [props.blocks, held]);
  const lastIntent = useRef(Number.NEGATIVE_INFINITY);
  const [overrides, setOverrides] = useState<ReadonlyMap<string, FoldOverride>>(() => new Map());
  // CVRICH1: the opened work runs, by first member key. Like the overrides: per list instance, never stored.
  const [openRuns, setOpenRuns] = useState<ReadonlySet<string>>(() => new Set());
  // The results and diffs the reader opened or closed: the tool lines write it, a row that mounts again reads it.
  const [opened] = useState(() => new Map<string, boolean>());
  const hl = useContext(ConvHighlightContext);
  const workOn = !phone && props.foldWork !== false;
  // What a toggle must keep still across its commit: the toggle's own place in the scroller, whether the
  // list was pinned at its end, and whether the keyboard was on the toggle. `alt` is where to look when
  // the toggle itself is gone (a run row whose run no longer exists: its first member's own toggle).
  const pendingFold = useRef<{ key: string; alt?: string; top: number; pinned: boolean; focus: boolean } | null>(null);
  const statesRef = useRef(states);
  statesRef.current = states;
  // How many more frames the place is put back for (see `holdAt`).
  const holdFrames = useRef(0);
  const hold = useCallback((key: string, from: HTMLElement | null | undefined, alt?: string, still = false): void => {
    const el = scrollerRef.current;
    if (!from || !el) return;
    // The toggle is what stays still now.
    holdFrames.current = 0;
    // The last message may be another one after this press: that is not one to follow.
    if (still) wasAtEnd.current = false;
    pendingFold.current = {
      key,
      alt,
      top: from.getBoundingClientRect().top - el.getBoundingClientRect().top,
      pinned: !still && el.scrollHeight - el.scrollTop - el.clientHeight <= AT_END_SLOP_PX,
      focus: document.activeElement === from,
    };
  }, []);
  const onRun = useCallback(
    (key: string, next: boolean, from: HTMLElement | null): void => {
      hold(workRowKey(key), from, key);
      setOpenRuns((s) => {
        // Always a new set, for the same reason as the overrides map below.
        const n = new Set(s);
        if (next) n.add(key);
        else n.delete(key);
        return n;
      });
    },
    [hold],
  );
  // Opened at the end of the list the messages go below the line: following the end would take the line away.
  const showLeft = props.onLeft;
  const onLeft = useCallback(
    (at: LeftLine, from: HTMLElement): void => {
      hold(at.key, from, undefined, true);
      showLeft?.(at);
    },
    [hold, showLeft],
  );
  const [openWays, setOpenWays] = useState<ReadonlySet<string>>(() => new Set());
  const onWay = useCallback(
    (key: string, from: HTMLElement): void => {
      hold(key, from, undefined, true);
      setOpenWays((s) => {
        const n = new Set(s);
        if (!n.delete(key)) n.add(key);
        return n;
      });
    },
    [hold],
  );
  const onToggle = useCallback((key: string, next: boolean, from?: HTMLElement | null): void => {
    hold(key, from);
    setOverrides((m) => {
      // Always a new map: the commit effect below must run once per toggle, even for a no-op.
      const n = new Map(m);
      const kind = key.slice(key.lastIndexOf(":") + 1) as ItemKind;
      // An override equal to the kind default carries no information.
      if (next === isOpen(kind, statesRef.current)) n.delete(key);
      else n.set(key, next ? "open" : "folded");
      return n;
    });
  }, [hold]);
  // A kind chip flip means "all of this kind now": drop that kind's overrides, keep every other kind's.
  const prevStates = useRef(states);
  useLayoutEffect(() => {
    const prev = prevStates.current;
    prevStates.current = states;
    if (prev === states) return;
    const flipped = KIND_CHIPS.filter((k) => prev[k] !== states[k]);
    if (flipped.length === 0) return;
    setOverrides((m) => {
      const n = new Map(m);
      for (const k of m.keys()) if (flipped.some((f) => k.endsWith(`:${f}`))) n.delete(k);
      return n.size === m.size ? m : n;
    });
  }, [states]);
  // CVRICH1: the runs cross turns, so they are laid out per block, once, and every row reads its turns' part.
  const activeKey = workOn ? hl.activeKey : null;
  const line = props.line ?? null;
  const breakAt = line === null ? null : line.id;
  // No run of work goes from what was left into what goes on, or back.
  const left = props.left ?? null;
  const ways = props.ways ?? null;
  const breaks = useMemo(() => {
    if (left === null) return ways === null ? undefined : new Set(ways.before.keys());
    const at = new Set([...left.before.keys(), ...(ways?.before.keys() ?? [])]);
    let was = false;
    for (const b of blocks) {
      for (const t of blockTurns(b)) {
        const now = left.ids.has(t.id);
        if (now !== was) at.add(t.id);
        was = now;
      }
    }
    return at;
  }, [left, ways, blocks]);
  const laidOut = useRef<readonly BlockLayout[]>([]);
  const layouts = useMemo(() => {
    laidOut.current = layoutBlocks(laidOut.current, blocks, { on: workOn, states, overrides, openRuns, activeKey, breakAt, breaks });
    return laidOut.current;
  }, [blocks, workOn, states, overrides, openRuns, activeKey, breakAt, breaks]);
  const turnCount = useMemo(() => blocks.reduce((n, b) => n + (b.human ? 1 : 0) + b.assistants.length, 0), [blocks]);
  // Once windowed, always windowed: going back and forth would mount every row again each time. It does not
  // begin while text is selected or a button waits for its confirm either: the rows are new elements then,
  // which would drop the highlight and disarm the button.
  const windowedRef = useRef(false);
  windowedRef.current ||= !holding && (blocks.length > WINDOW_BLOCKS || turnCount > WINDOW_TURNS);
  const windowed = windowedRef.current;
  const rows = useMemo(() => (windowed ? splitRows(layouts) : blockRows(layouts)), [windowed, layouts]);
  const rowOf = useMemo(() => indexRows(rows), [rows]);
  // What the last commit drew: for the handlers and frames below, and to compare the next render with.
  const drawn = useRef<Drawn>({ blocks, rows, rowOf });
  useLayoutEffect(() => {
    drawn.current = { blocks, rows, rowOf };
  });

  // A windowed list keeps every selected row mounted: a copy takes what is in the DOM.
  const rangeExtractor = useCallback(
    (r: Range): number[] => {
      const d: Drawn = { blocks, rows, rowOf };
      const keep: Array<readonly [number, number]> = [];
      const a = held ? rowIndexOf(d, held.from) : undefined;
      const z = held ? rowIndexOf(d, held.to) : undefined;
      if (a !== undefined && z !== undefined) keep.push([a, z]);
      const f = focused === undefined ? undefined : rowIndexOf(d, focused);
      if (f !== undefined) keep.push([f, f]);
      return mountedRows(rows, r.startIndex, r.endIndex, keep);
    },
    [held, focused, blocks, rows, rowOf],
  );
  // Where the scroller stood after the last write of the list or of the virtualizer (`strayed`).
  const wroteTop = useRef<number | null>(null);
  const getItemKey = useCallback((i: number): string | number => rows[i]?.key ?? i, [rows]);
  const virt = useVirtualizer({
    count: windowed ? rows.length : 0,
    getScrollElement: () => scrollerRef.current,
    estimateSize: (i) => estimateRowPx(rows[i]),
    getItemKey,
    rangeExtractor,
    // The virtualizer corrects the offset when a row above turns out taller or shorter than guessed.
    scrollToFn: (offset, options, instance) => {
      elementScroll(offset, options, instance);
      wroteTop.current = scrollerRef.current?.scrollTop ?? null;
    },
  });
  const [, redraw] = useReducer((n: number) => n + 1, 0);

  const atEndNow = (): boolean => {
    const el = scrollerRef.current;
    return !el || el.scrollHeight - el.scrollTop - el.clientHeight <= AT_END_SLOP_PX;
  };

  // Where the list itself last moved the scroller, until the scroll event of that move. A write that moves
  // nothing fires no event, so it leaves no mark.
  const ownTop = useRef<number | null>(null);
  /** The scroller's box, and the offset it last had in that box (the ResizeObserver below). */
  const box = useRef<ScrollerBox | null>(null);
  const noteOffset = useCallback((el: HTMLElement): void => {
    const b = box.current;
    // In another box the browser may have moved the scroller already.
    if (b !== null && b.h === el.clientHeight && b.top === el.offsetTop) b.at = el.scrollTop;
  }, []);
  const setTop = useCallback(
    (el: HTMLElement, to: number): void => {
      const before = el.scrollTop;
      el.scrollTop = to;
      if (el.scrollTop !== before) ownTop.current = el.scrollTop;
      wroteTop.current = el.scrollTop;
      noteOffset(el);
    },
    [noteOffset],
  );
  /** How far the virtualizer's rows are ahead of the scroller: a correction it holds back while a wheel or a finger moves the list. */
  const ahead = useCallback((): number => {
    const total = virt.getTotalSize(); // lays the rows out again if one was measured since the last render
    const laid = virt.measurementsCache;
    return laid.length === 0 ? 0 : laid[laid.length - 1].end - total;
  }, [virt]);
  /**
   * A write whose rows must be there at once: a windowed list mounts them now, not at the scroll event of the
   * next frame. The virtualizer is told where the scroller stands, not how far it was moved: the scroller may
   * have moved without an event so far (the content got shorter, something else scrolled it).
   */
  const goTo = useCallback(
    (el: HTMLElement, to: number): void => {
      setTop(el, to);
      if (!windowedRef.current) return;
      const at = el.scrollTop + ahead();
      if (virt.scrollOffset === at) return;
      virt.scrollOffset = at;
      redraw();
    },
    [virt, setTop, ahead],
  );

  // The last place the reader was seen at.
  const placeRef = useRef<ReadingPlace | null>(null);
  /** What `putBack` puts back: a place, or the end of the list. */
  const aim = useRef<ReadingPlace | "end" | null>(null);
  /** The turn whose active find mark goes before that, once it is drawn; null = none. */
  const markTurn = useRef<string | null>(null);
  /**
   * WAYS-BUTTON: what the room under the list is for: that the list can stand `off` px from where this turn begins, the
   * last one that is left. `held`: it stands there until the reader goes elsewhere. null = no room.
   */
  const roomFor = useRef<{ turn: string; off: number; held: boolean } | null>(null);
  const leaveRoom = useCallback((): void => {
    if (roomFor.current !== null) roomFor.current = { ...roomFor.current, held: false };
  }, []);
  const endHold = useCallback((): void => {
    holdFrames.current = 0;
    markTurn.current = null;
  }, []);
  const putBack = useCallback((): void => {
    const el = scrollerRef.current;
    const to = aim.current;
    if (!el || to === null) return;
    const mark = markTurn.current === null ? undefined : activeMarkIn(el, markTurn.current);
    if (mark) {
      const off = mark.getBoundingClientRect().top - el.getBoundingClientRect().top - el.clientHeight / 4;
      if (Math.abs(off) >= 1) goTo(el, el.scrollTop + off);
      return;
    }
    if (to === "end") {
      goTo(el, el.scrollHeight);
      return;
    }
    // Looked up each time: a turn folded into a run is drawn once the find's hit opens it.
    const key = drawnTurn(drawn.current, to.key);
    if (key === null) return;
    const delta = placeDelta(el, key === to.key ? to : { key, path: [], above: 0, gap: 0 });
    if (delta !== null) {
      if (Math.abs(delta) >= 1) goTo(el, el.scrollTop + delta);
      return;
    }
    // Its row is not mounted: go where the row is thought to be, which mounts it.
    const row = drawn.current.rowOf.get(key);
    if (row === undefined || !windowedRef.current) return;
    const lead = ahead(); // first: it brings the layout read below up to date
    goTo(el, virt.measurementsCache[row].start - lead);
  }, [goTo, ahead, virt]);

  // Scroll bookkeeping: at-end flag and the remembered place, once per frame.
  const frame = useRef<number | null>(null);
  const reportRef = useRef({ onPlace, onAtEnd });
  reportRef.current = { onPlace, onAtEnd };
  const lastAtEnd = useRef<boolean | null>(null);
  const wasAtEnd = useRef(true);
  const holdingRef = useRef(holding);
  holdingRef.current = holding;
  const armedRef = useRef(false);
  armedRef.current = armed > 0;
  const report = useCallback((): void => {
    frame.current = null;
    const el = scrollerRef.current;
    // The place on record is being put back: what the list shows meanwhile is not one the reader chose.
    // A held find hit is one: it goes on record like any other scroll.
    if (!el || (holdFrames.current > 0 && markTurn.current === null)) return;
    const at = atEndNow();
    // The line an armed button adds is gone in a moment: it does not stop the following (see `onScroll`).
    if (!armedRef.current) wasAtEnd.current = at;
    if (lastAtEnd.current !== at) {
      lastAtEnd.current = at;
      reportRef.current.onAtEnd(at);
    }
    const p = readPlace(el);
    placeRef.current = p;
    const row = p ? drawn.current.rowOf.get(p.key) : undefined;
    if (!p || row === undefined) return;
    const { block } = drawn.current.rows[row];
    const first = block.human ?? block.assistants[0];
    reportRef.current.onPlace({ turnId: first.id, ordinal: first.ordinal, at: p.key, path: p.path, above: p.above, gap: p.gap });
  }, []);
  const scheduleReport = useCallback((): void => {
    if (frame.current === null) frame.current = window.requestAnimationFrame(report);
  }, [report]);

  // The place is put back now and in each of the next frames, over which the rows measure themselves. The
  // reader's own scroll ends that at once, and so does any other write to the scroller.
  const holdRaf = useRef<number | null>(null);
  const passes = useRef(0);
  const strayed = useCallback((): boolean => {
    const el = scrollerRef.current;
    // Not when the browser itself took the offset back because the content got shorter: it stands at the end then.
    return windowedRef.current && el !== null && wroteTop.current !== null && Math.abs(el.scrollTop - wroteTop.current) > 1 && !atEndNow();
  }, []);
  const holdAt = useCallback(
    (to: ReadingPlace | "end" | null, frames = HOLD_FRAMES): void => {
      aim.current = to;
      passes.current = 0;
      putBack();
      wroteTop.current = scrollerRef.current?.scrollTop ?? null;
      holdFrames.current = Math.max(holdFrames.current, frames);
      if (holdRaf.current !== null) return;
      const step = (): void => {
        holdRaf.current = null;
        passes.current = 0;
        if (holdFrames.current > 0 && strayed()) endHold();
        if (holdFrames.current > 0) {
          putBack();
          holdFrames.current -= 1;
        }
        if (holdFrames.current > 0) holdRaf.current = window.requestAnimationFrame(step);
        else {
          endHold();
          report();
        }
      };
      holdRaf.current = window.requestAnimationFrame(step);
    },
    [putBack, strayed, report, endHold],
  );
  // The text was laid out again (its size, the list's width): the end stays the end, and anything else
  // keeps the element at the top edge there.
  const holdLayout = useCallback((): void => {
    holdAt(wasAtEnd.current && !holdingRef.current ? "end" : placeRef.current);
  }, [holdAt]);

  const scrollToEnd = useCallback((): void => {
    const el = scrollerRef.current;
    if (!el) return;
    if (windowed) {
      wasAtEnd.current = true;
      holdAt("end");
      return;
    }
    aim.current = "end";
    setTop(el, el.scrollHeight);
    window.requestAnimationFrame(() => {
      const e = scrollerRef.current;
      // Not when a jump took the list elsewhere meanwhile.
      if (e && aim.current === "end") setTop(e, e.scrollHeight);
    });
  }, [windowed, setTop, holdAt]);

  const jumpTo = useCallback(
    (turnId: string, toMark = false, gap = 0): boolean => {
      endHold();
      if (drawnTurn(drawn.current, turnId) === null) return false;
      leaveRoom();
      const to: ReadingPlace = { key: turnId, path: [], above: 0, gap };
      if (toMark) markTurn.current = turnId;
      if (windowed) {
        wasAtEnd.current = false;
        placeRef.current = to;
      }
      if (windowed || toMark) {
        holdAt(to, toMark ? MARK_HOLD_FRAMES : HOLD_FRAMES);
      } else {
        aim.current = to;
        putBack();
      }
      return true;
    },
    [windowed, holdAt, putBack, endHold, leaveRoom],
  );

  useImperativeHandle(
    ref,
    () => ({
      jumpTo: (turnId, toMark) => jumpTo(turnId, toMark),
      jumpToLine: () => breakAt !== null && jumpTo(breakAt, false, LINE_GAP_PX),
      scrollToEnd: () => {
        endHold();
        scrollToEnd();
      },
      scrollByPx: (dy) => {
        // The strip forwards the operator's wheel here: that is their input on the list.
        noteIntent();
        if (scrollerRef.current) scrollerRef.current.scrollTop += dy;
      },
      move: (to) => {
        const el = scrollerRef.current;
        if (!el) return;
        noteIntent();
        if (to === "end") scrollToEnd();
        else if (to === "start") el.scrollTop = 0;
        else el.scrollTop += (to === "pageUp" ? -1 : 1) * el.clientHeight * PAGE_SHARE;
      },
      isAtEnd: atEndNow,
      focus: () => scrollerRef.current?.focus({ preventScroll: true }),
      rewrapped: () => {
        if (placedRef.current) holdLayout();
      },
    }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [jumpTo, scrollToEnd, breakAt, holdLayout],
  );

  // First blocks: restore the remembered place, else open at the newest turn. A first answer that is only
  // being written is content too, and is followed.
  const placedRef = useRef(false);
  const nothing = blocks.length === 0 && !props.writing;
  useLayoutEffect(() => {
    if (placedRef.current || nothing || props.placePending) return;
    placedRef.current = true;
    const at = place === null ? null : openingPlace(place, drawn.current);
    if (at) {
      placeRef.current = at;
      wasAtEnd.current = false;
      holdAt(at);
    } else {
      scrollToEnd();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nothing, props.placePending]);

  // Follow the end while the operator is there; a prepend keeps the turn being read in place.
  const lastBlock = blocks.length > 0 ? blocks[blocks.length - 1] : undefined;
  const lastKey = (lastBlock?.assistants[lastBlock.assistants.length - 1] ?? lastBlock?.human)?.id;
  const firstKey = blocks.length > 0 ? blockKey(blocks[0]) : undefined;
  const prevFirst = useRef<string | undefined>(firstKey);
  const prevWindowed = useRef(windowed);
  const stickEnd = useRef(false);
  // Older turns are about to be drawn above, or the list becomes windowed and stands on guessed heights. What
  // is in view is read here, while the DOM still shows the list as it was: a reader may have scrolled on since
  // a load began.
  let edge: { atEnd: boolean; turns: EdgeTurn[] } | null = null;
  const moves = firstKey !== prevFirst.current || windowed !== prevWindowed.current;
  if (moves && placedRef.current && prevFirst.current !== undefined && scrollerRef.current) {
    const el = scrollerRef.current;
    const was = drawn.current;
    const at = readPlace(el);
    edge = {
      atEnd: atEndNow(),
      turns: edgeTurns(el).map(({ key, top }) => {
        const row = was.rowOf.get(key);
        return {
          key,
          top,
          work: row === undefined ? undefined : was.rows[row].work.get(key),
          ...(at?.key === key ? { place: at } : {}),
        };
      }),
    };
  }
  useLayoutEffect(() => {
    prevFirst.current = firstKey;
    prevWindowed.current = windowed;
    // A toggle keeps its own place (below).
    if (edge === null || pendingFold.current !== null) return;
    // Stays set until loadingOlder settles, so every window of a chained load re-pins to the end.
    if (stickEnd.current || (edge.atEnd && !holding)) {
      scrollToEnd();
      return;
    }
    const kept = keptPlace(edge.turns, drawn.current);
    if (kept === null) return;
    placeRef.current = kept;
    if (windowed) {
      holdAt(kept);
    } else {
      aim.current = kept;
      putBack();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [firstKey, windowed]);
  // Letting a selection go, or a button disarmed, shows what was missed: a list still at its end follows it then.
  useLayoutEffect(() => {
    if (placedRef.current && wasAtEnd.current && !holding) scrollToEnd();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [lastKey, holding]);

  // WAYS-BUTTON: the terminal went back. Where the first turn that went stood on the screen, the end of what is left
  // stands now: room under it holds it there, and what is written next takes that room. Read before the commit, while
  // the DOM still has that turn.
  const went = props.went ?? null;
  const wentKey = went?.key ?? null;
  const prevWent = useRef(wentKey);
  const room = useRef<HTMLDivElement | null>(null);
  /** `over`: the turn above it, and how far under its beginning the one that went began. */
  let stood: { top: number | null; over: { id: string; by: number } | null; place: ReadingPlace | null } | null = null;
  if (went !== null && wentKey !== prevWent.current && placedRef.current && scrollerRef.current) {
    const el = scrollerRef.current;
    const turns = drawnTurns(el);
    const at = turns.findIndex((t) => t.dataset.turn === went.turnId);
    const above = turns[at - 1];
    stood = {
      top: at === -1 ? null : startOf(el, turns[at]) - el.scrollTop,
      over: above?.dataset.turn === undefined ? null : { id: above.dataset.turn, by: startOf(el, turns[at]) - startOf(el, above) },
      place: readPlace(el),
    };
  }

  useLayoutEffect(() => {
    if (props.followKey !== undefined && placedRef.current && wasAtEnd.current && !holding) scrollToEnd();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.followKey, holding]);

  // After the other effects of the same commit: this is where the list stands then.
  useLayoutEffect(() => {
    prevWent.current = wentKey;
    if (wentKey === null) roomFor.current = null;
    const el = scrollerRef.current;
    if (stood === null || el === null || went === null) return;
    const { top, over, place: was } = stood;
    const full = room.current === null ? el.scrollHeight : heightWithout(el, room.current);
    // Counted from the turn above: the end of the rows has no gap after it, and may have a line about the other way.
    const above = over === null ? undefined : drawnTurns(el).find((t) => t.dataset.turn === went.renamed(over.id));
    const end = over === null || above === undefined ? turnsEnd(el) : startOf(el, above) + over.by;
    const to = roomUnder(top, { end, full, height: el.clientHeight });
    if (to === null) {
      // The turn that went was not on the screen: above it, the text that is read stays; below it, the end shows.
      const kept = was === null ? null : drawnTurn(drawn.current, went.renamed(was.key));
      if (kept === null || was === null) scrollToEnd();
      else holdAt({ ...was, key: went.renamed(was.key) });
      return;
    }
    endHold();
    aim.current = null;
    const last = drawnTurns(el).at(-1);
    roomFor.current = to.room > 0 && last?.dataset.turn !== undefined ? { turn: last.dataset.turn, off: to.top - startOf(el, last), held: true } : null;
    if (room.current) room.current.style.height = `${to.room}px`;
    goTo(el, to.top);
    wasAtEnd.current = atEndNow();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wentKey]);
  // What is written after that takes the room, so the list does not grow until it is used up. Older turns that come
  // above take none of it: they are not under the text. The place is written again each time: a line that comes or goes
  // under the text changes the height before the room does, and the browser takes the offset back in between.
  useLayoutEffect(() => {
    const box = room.current;
    const el = scrollerRef.current;
    const kept = roomFor.current;
    if (box === null || el === null || kept === null) return;
    const from = drawnTurns(el).find((t) => t.dataset.turn === kept.turn);
    if (from === undefined) return;
    const at = startOf(el, from) + kept.off;
    const rest = roomStill(at, { full: heightWithout(el, box), height: el.clientHeight });
    if (Math.abs(rest - box.offsetHeight) >= 1) box.style.height = `${rest}px`;
    if (rest > 0 && kept.held && Math.abs(el.scrollTop - at) >= 1) goTo(el, at);
    if (rest === 0) roomFor.current = null;
  });

  // Every commit while the place is held: the rows it mounted may have moved it, or it is only drawn now.
  useLayoutEffect(() => {
    if (!windowed || holdFrames.current === 0 || passes.current >= MAX_PASSES) return;
    passes.current += 1;
    if (strayed()) endHold();
    else putBack();
  });
  // The list just became windowed, so its rows are new elements: the keyboard was on a control of an old one.
  useLayoutEffect(() => {
    if (!windowed || focusedRef.current === undefined || document.activeElement !== document.body) return;
    focusedRef.current = undefined;
    scrollerRef.current?.focus({ preventScroll: true });
  }, [windowed]);

  // Only a block's own command asks for a measure. The log is not observed: a figure that loads late
  // would stop the following.
  const blockHost = useMemo<ConvBlockHost>(
    () => ({ resized: scheduleReport, hold: (on) => setArmed((n) => n + (on ? 1 : -1)) }),
    [scheduleReport],
  );

  const textKey = props.textKey;
  const lastTextKey = useRef(textKey);
  useLayoutEffect(() => {
    if (lastTextKey.current === textKey) return;
    lastTextKey.current = textKey;
    if (placedRef.current) holdLayout();
  }, [textKey, holdLayout]);
  // A line about another session comes later than the turns around it: what is being read stays where it is.
  const lastWays = useRef(ways);
  useLayoutEffect(() => {
    if (lastWays.current === ways) return;
    lastWays.current = ways;
    // With the commit that took turns away the place is set already.
    if (stood === null && placedRef.current && pendingFold.current === null && roomFor.current?.held !== true) holdLayout();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ways, holdLayout]);
  useEffect(() => {
    const el = scrollerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let was = scrollerBox(el);
    box.current = was;
    const ro = new ResizeObserver(() => {
      const now = scrollerBox(el);
      const moved = now.top - was.top;
      const rewrapped = now.w !== was.w;
      if (!rewrapped && moved === 0 && now.h === was.h) return;
      // A list that got taller at its end was taken back by the browser before this runs.
      const took = el.scrollHeight - now.at - now.h <= 1 ? Math.max(0, was.at - now.at) : 0;
      was = now;
      box.current = now;
      if (!placedRef.current) return;
      // After going back the room under the text gives way, not the text: the line above the prompt comes then.
      const under = room.current;
      const kept = roomFor.current;
      const last = kept === null ? undefined : drawnTurns(el).find((t) => t.dataset.turn === kept.turn);
      if (kept !== null && under !== null && last !== undefined && !rewrapped) {
        const off = kept.off + moved;
        const at = startOf(el, last) + off;
        const rest = roomStill(at, { full: heightWithout(el, under), height: now.h });
        roomFor.current = rest > 0 ? { ...kept, off } : null;
        under.style.height = `${rest}px`;
        if (rest > 0 && kept.held) {
          setTop(el, at);
          wasAtEnd.current = atEndNow();
          scheduleReport();
          return;
        }
      }
      if (rewrapped || (wasAtEnd.current && !holdingRef.current)) {
        holdLayout();
        return;
      }
      // A line of chrome came or went above the list: the text stays where it is on the screen.
      if (moved !== 0) setTop(el, now.at + took + moved);
      scheduleReport();
    });
    ro.observe(el);
    return () => {
      ro.disconnect();
      box.current = null;
    };
  }, [holdLayout, scheduleReport, setTop]);

  useEffect(() => {
    const onSelection = (): void => {
      const el = scrollerRef.current;
      if (el) setHeld((prev) => heldIn(el, drawn.current.blocks, prev));
    };
    document.addEventListener("selectionchange", onSelection);
    return () => document.removeEventListener("selectionchange", onSelection);
  }, []);
  // CVPERF: a scroll that leaves the top within ~1.5 screens asks for the older window (the
  // same path as the button, so the turn being read keeps its place). Only a scroll event
  // triggers it; mounting alone never does.
  const liveProps = useRef(props);
  liveProps.current = props;
  const noteFocus = (id: string | undefined): void => {
    focusedRef.current = id;
    if (windowed) setFocused(id);
  };
  const loadEarlierRef = useRef<(keepEnd?: boolean) => void>(() => undefined);
  const autoPending = useRef(false);
  const settleTimer = useRef<number | null>(null);
  const noteIntent = useCallback((): void => {
    lastIntent.current = Date.now();
    endHold();
    leaveRoom();
    liveProps.current.onOwnScroll?.();
  }, [endHold, leaveRoom]);
  const onScroll = useCallback((): void => {
    const el = scrollerRef.current;
    // While a button is armed only the reader leaves the end or comes back to it. A line of chrome that goes,
    // or a new width, still makes the list move the scroller to keep the text in place: that is not the reader.
    const own = el !== null && ownTop.current === el.scrollTop;
    ownTop.current = null;
    if (el) noteOffset(el);
    if (armedRef.current && !own) wasAtEnd.current = atEndNow();
    scheduleReport();
    const lp = liveProps.current;
    if (!el || el.clientHeight <= 0 || autoPending.current || !lp.canLoadOlder || lp.loadingOlder) return;
    if (Date.now() - lastIntent.current > INTENT_MS) return;
    if (el.scrollTop <= NEAR_TOP_SCREENS * el.clientHeight) {
      autoPending.current = true;
      loadEarlierRef.current(false);
    }
  }, [scheduleReport, noteOffset]);
  // These effects can stop and start again over the same refs (a list that is hidden and shown). What is
  // cancelled is also forgotten, or the next frame or load would wait for it for ever; and the list
  // that is back puts its place back.
  const stopped = useRef(false);
  useEffect(() => {
    if (stopped.current) {
      stopped.current = false;
      if (placedRef.current) holdLayout();
    }
    return () => {
      stopped.current = true;
      if (frame.current !== null) window.cancelAnimationFrame(frame.current);
      if (holdRaf.current !== null) window.cancelAnimationFrame(holdRaf.current);
      if (settleTimer.current !== null) window.clearTimeout(settleTimer.current);
      frame.current = null;
      holdRaf.current = null;
      settleTimer.current = null;
      endHold();
      autoPending.current = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    report();
  }, [report, turnCount]);

  const loadEarlier = (keepEnd = false): void => {
    // An auto-fill of a short list keeps the operator at the newest turn; anything else holds the turn being read.
    stickEnd.current = keepEnd;
    props.onLoadOlder();
    // A load that settles without ever rendering loadingOlder (an early return) must not latch the auto trigger.
    if (settleTimer.current !== null) window.clearTimeout(settleTimer.current);
    settleTimer.current = window.setTimeout(() => {
      settleTimer.current = null;
      if (!liveProps.current.loadingOlder) autoPending.current = false;
    }, SETTLE_MS);
  };
  loadEarlierRef.current = loadEarlier;

  // The auto-trigger re-arms once the load settled (or the blocks changed).
  const autoFills = useRef(0);
  useEffect(() => {
    if (!props.loadingOlder) {
      autoPending.current = false;
      stickEnd.current = false;
    }
  }, [props.loadingOlder, blocks.length]);

  // A first window that does not fill about two screens (a sidechain-heavy tail) asks once or
  // twice for older turns, since a list that cannot scroll never fires a scroll event.
  useEffect(() => {
    const el = scrollerRef.current;
    if (!el || !placedRef.current || el.clientHeight <= 0) return;
    if (!props.canLoadOlder || props.loadingOlder || autoPending.current) return;
    if (el.scrollHeight >= FILL_SCREENS * el.clientHeight || autoFills.current >= MAX_AUTO_FILLS) return;
    autoFills.current += 1;
    autoPending.current = true;
    loadEarlier(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [blocks.length, props.canLoadOlder, props.loadingOlder]);

  // After a toggle commits: hold the toggle where it was (or the end, when pinned there) and hand the
  // keyboard to the toggle that replaced the one it was on. A toggle never sets stickEnd.
  useLayoutEffect(() => {
    const p = pendingFold.current;
    pendingFold.current = null;
    const el = scrollerRef.current;
    if (!p || !el) return;
    // Keys are compared as attribute values (never spliced into a selector), so a key with a quote or a
    // bracket cannot break the lookup.
    const byKey = (key: string): HTMLElement | null => {
      for (const c of Array.from(el.querySelectorAll<HTMLElement>("[data-fold-key]"))) {
        if (c.getAttribute("data-fold-key") === key) return c;
      }
      return null;
    };
    let node = byKey(p.key);
    if (!node) {
      // The toggle was folded into a run (the phone's, or a work run): the run's row stands for it.
      for (const c of Array.from(el.querySelectorAll<HTMLElement>("[data-fold-members]"))) {
        if ((c.getAttribute("data-fold-members") ?? "").split(" ").includes(p.key)) {
          node = c;
          break;
        }
      }
    }
    if (!node && p.alt !== undefined) node = byKey(p.alt);
    if (p.pinned) scrollToEnd();
    else if (node) {
      const delta = node.getBoundingClientRect().top - el.getBoundingClientRect().top - p.top;
      if (delta !== 0) el.scrollTop += delta;
    }
    if (p.focus && node) node.focus({ preventScroll: true });
    // The text at the top edge may be another one now without a scroll event to say so.
    scheduleReport();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [overrides, openRuns, left, openWays]);

  const renderRow = (row: ListRow): ReactElement => (
    <RowView
      row={row}
      line={line !== null && row.turns.some((t) => t.id === line.id) ? line : null}
      states={states}
      linkCtx={linkCtx}
      overrides={overrides}
      onToggle={onToggle}
      onRun={onRun}
      harness={harness}
      left={left}
      onLeft={onLeft}
      ways={ways}
      openWays={openWays}
      onWay={onWay}
    />
  );

  return (
    <div className="kb-convview__scroll" ref={scrollerRef}
      onScroll={onScroll}
      onWheel={noteIntent}
      onTouchStart={noteIntent}
      onTouchMove={noteIntent}
      onKeyDown={(e) => {
        if (SCROLL_KEYS.has(e.key)) noteIntent();
      }}
      onPointerDown={noteIntent}
      onFocus={(e) => noteFocus(turnIdAt(e.target))}
      onBlur={(e) => {
        // The window losing the keyboard is not the control losing it: it has it back with the window. On the
        // way to another control, that one's row must stay too, or it is gone before the keyboard gets there.
        if (document.activeElement !== e.target) noteFocus(turnIdAt(e.relatedTarget));
      }}
      data-testid={props.scrollTestId ?? "convview-scroll"}
      {...(phone ? {} : { tabIndex: 0, role: "group", "aria-label": "Turns" })}
    >
      {props.edges}
      {props.presumed ? (
        <div className="kb-convview__presumed" data-testid="convview-presumed">
          <PresumedCaption className="kb-convview__note" />
        </div>
      ) : null}
      <div className="kb-convview__older">
        {props.canLoadOlder ? (
          <button
            type="button"
            className="kb-convview__btn"
            data-testid="convview-load-earlier"
            disabled={props.loadingOlder}
            onMouseDown={keepFocus}
            onClick={() => loadEarlier()}
          >
            {props.loadingOlder ? "Loading..." : "Load earlier"}
          </button>
        ) : null}
        <p className="kb-convview__note kb-convview__caption" data-testid="convview-caption">
          {`Showing the last ${props.visibleCount} of ${props.total} turns`}
          {props.hiddenSubagent > 0 ? ` · ${plural(props.hiddenSubagent, "agent turn")} not shown` : ""}
        </p>
      </div>
      <ConvBlockHostContext.Provider value={blockHost}>
        <ConvOpenedContext.Provider value={opened}>
        <div className="kb-convview__log" role="log" aria-live="off" aria-label="Conversation turns">
          {windowed ? (
            <div className="kb-convview__virt" style={{ height: virt.getTotalSize() }}>
              {virt.getVirtualItems().map((v) => (
                <div
                  key={v.key}
                  data-index={v.index}
                  ref={virt.measureElement}
                  className="kb-convview__vrow"
                  style={{ transform: `translateY(${v.start}px)` }}
                  role="article"
                  aria-label={rowLabel(rows[v.index], turnCount)}
                  aria-posinset={v.index + 1}
                  aria-setsize={rows.length}
                >
                  {renderRow(rows[v.index])}
                </div>
              ))}
            </div>
          ) : (
            rows.map((r) => <div key={r.key}>{renderRow(r)}</div>)
          )}
          {left !== null && left.end !== null ? <ConvLeftBehind line={left.end} onShow={onLeft} /> : null}
          {ways === null ? null : ways.end.map((l) => <ConvWayLine key={l.key} line={l} open={openWays.has(l.key)} onShow={onWay} />)}
          {props.writing}
        </div>
        </ConvOpenedContext.Provider>
      </ConvBlockHostContext.Provider>
      {went === null ? null : <div ref={room} data-testid="convview-room" aria-hidden="true" />}
    </div>
  );
});
