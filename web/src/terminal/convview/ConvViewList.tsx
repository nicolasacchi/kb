// CVVIEW - the scrolling turn list of the Conversation view. Text nodes only.
//
// One scroller. Up to WINDOW_BLOCKS human-turn blocks render plain; above that
// the blocks are windowed with @tanstack/react-virtual (the rail's pattern), keyed
// by block so a prepend keeps every measured size. A "Load earlier" prepend keeps
// the block the operator was reading where it was (key + offset, restored after
// the blocks change).
//
// What is being read never moves by itself. A new layout (another text size, another
// width) puts the element at the top edge back there (`readingPlace.ts`); a list at its
// end stays at its end. While text is selected in the list, the blocks that hold the
// selection keep the content they had (replacing a text node would drop the highlight)
// and the list does not follow new turns. Nor does it while a Run or Run here button waits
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
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useContext,
  type ReactElement,
} from "react";
import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { Icon } from "@kb/ui/icons";
import { PresumedCaption } from "../BindingChip";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvMarkdown } from "./ConvMarkdown";
import { ConvBlockHostContext, type ConvBlockHost } from "./ConvExec";
import { ConvRunContext } from "./ConvRun";
import { ConvToolLine } from "./ConvToolLine";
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
  NO_WORK,
  pictureCount,
  sameTurnWork,
  workLayout,
  type FoldOverride,
  type ItemKind,
  type KindStates,
  type TurnBlock,
  type TurnWork,
  type WorkRun,
  type WorkSpan,
} from "./convKinds";
import type { LinkCtx } from "./convLinks";
import { placeDelta, readPlace, type ReadingPlace } from "./readingPlace";
import type { ReaderMove } from "./readerKeys";
import { agentName } from "../harnessCaps";
import { answerText, promptText } from "./convState";
import { ConvProvisionalContext } from "./tailContext";
import { IN_PROGRESS, IN_PROGRESS_COPY_TITLE } from "./tailText";

export const WINDOW_BLOCKS = 40;
const ESTIMATE_BLOCK_PX = 180;
const OVERSCAN = 6;
const AT_END_SLOP_PX = 4;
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
const SCROLL_KEYS = new Set(["Home", "PageUp", "PageDown", "ArrowUp", "ArrowDown", "End", " "]);
/** ...at most this many times per mount (a window that adds nothing visible must not loop). */
const MAX_AUTO_FILLS = 2;
/** After a new layout the place is put back for this many frames: rows measure themselves over a few. */
const HOLD_FRAMES = 4;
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
   * Scroll the block holding this turn id to the top; false when it is not loaded. `toMark`: then keep the
   * find's active mark in that turn a quarter of the list below its top until the rows are measured.
   */
  jumpTo(turnId: string, toMark?: boolean): boolean;
  scrollToEnd(): void;
  scrollByPx(dy: number): void;
  /** One of the reader's scroll keys. */
  move(to: ReaderMove): void;
  /** Whether the list is at its end right now (measured). */
  isAtEnd(): boolean;
  /** Put the keyboard on the list. */
  focus(): void;
}

/** The reading place, by the first turn of its block. */
export interface ConvPlace extends Omit<ReadingPlace, "key"> {
  turnId: string;
  ordinal: number;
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
  /** Changes with the text size: the place holds across the change. */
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
   * CVRICH1: group runs of folded tool calls and thoughts under one row. Desktop only (the phone
   * view ignores it and keeps its own run fold). Absent = on, the preference's own default.
   */
  foldWork?: boolean;
  /**
   * The test id of the scroller. The view finds ITS OWN list by the default one (the keyboard's way back
   * from Find, the phone's touch rule, the e2e suite), so a list drawn inside another part of the view
   * must name a different one. Absent = `convview-scroll`.
   */
  scrollTestId?: string;
}

export const blockKey = (b: TurnBlock): string => b.human?.id ?? b.assistants[0]?.id ?? "empty";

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
    case "WorkflowCard":
      body = <ConvText text={[item.name, item.description].filter(Boolean).join(": ")} ctx={linkCtx} hitKey={hitKey} />;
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
}

interface BlockProps extends RowProps {
  block: TurnBlock;
  /** CVRICH1: work runs are grouped (the desktop view with foldWork on). */
  workOn: boolean;
  /** The opened runs, by first member key. */
  openRuns: ReadonlySet<string>;
  /** The find's active hit; null while runs are not grouped (the rows read the context themselves). */
  activeKey: string | null;
}

const NO_SPANS: readonly WorkSpan[] = [];

/** Whether the two override maps agree on every key that belongs to one of these turns. */
function sameOverridesFor(ids: readonly string[], a: ReadonlyMap<string, FoldOverride>, b: ReadonlyMap<string, FoldOverride>): boolean {
  if (a === b) return true;
  const mine = (k: string): boolean => ids.some((id) => k.startsWith(`${id}:`));
  let na = 0;
  for (const [k, v] of a) {
    if (!mine(k)) continue;
    na += 1;
    if (b.get(k) !== v) return false;
  }
  let nb = 0;
  for (const k of b.keys()) if (mine(k)) nb += 1;
  return na === nb;
}

/** The same question for the opened runs (their keys start with a turn id too). */
function sameOpenRunsFor(ids: readonly string[], a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
  if (a === b) return true;
  const mine = (k: string): boolean => ids.some((id) => k.startsWith(`${id}:`));
  let na = 0;
  for (const k of a) {
    if (!mine(k)) continue;
    na += 1;
    if (!b.has(k)) return false;
  }
  let nb = 0;
  for (const k of b) if (mine(k)) nb += 1;
  return na === nb;
}

/** A moved active hit concerns a block only when it leaves or enters one of its turns. */
function sameActiveFor(ids: readonly string[], a: string | null, b: string | null): boolean {
  if (a === b) return true;
  const mine = (k: string | null): boolean => k !== null && ids.some((id) => k.startsWith(`${id}:`));
  return !mine(a) && !mine(b);
}

const blockTurns = (b: TurnBlock): Turn[] => (b.human ? [b.human, ...b.assistants] : [...b.assistants]);

function sameBlock(a: TurnBlock, b: TurnBlock): boolean {
  if (a.human !== b.human || a.assistants.length !== b.assistants.length) return false;
  return a.assistants.every((t, i) => t === b.assistants[i]);
}

const turnPropsEqual = (p: TurnProps, n: TurnProps): boolean =>
  p.turn === n.turn &&
  p.states === n.states &&
  p.linkCtx === n.linkCtx &&
  p.onToggle === n.onToggle &&
  p.onRun === n.onRun &&
  p.harness === n.harness &&
  sameTurnWork(p.work, n.work) &&
  sameOverridesFor([p.turn.id], p.overrides, n.overrides);

const blockPropsEqual = (p: BlockProps, n: BlockProps): boolean => {
  if (
    !sameBlock(p.block, n.block) ||
    p.states !== n.states ||
    p.linkCtx !== n.linkCtx ||
    p.onToggle !== n.onToggle ||
    p.onRun !== n.onRun ||
    p.harness !== n.harness ||
    p.workOn !== n.workOn
  )
    return false;
  if (p.overrides === n.overrides && p.openRuns === n.openRuns && p.activeKey === n.activeKey) return true;
  const ids = blockTurns(n.block).map((t) => t.id);
  return sameOverridesFor(ids, p.overrides, n.overrides) && sameOpenRunsFor(ids, p.openRuns, n.openRuns) && sameActiveFor(ids, p.activeKey, n.activeKey);
};

const TurnView = memo(function TurnView(props: TurnProps): ReactElement {
  const { turn, states, linkCtx, overrides, onToggle, onRun, harness, work } = props;
  convRenderProbe.current?.(turn.id);
  const phone = useContext(ConvPhoneContext);
  const inProgress = useContext(ConvProvisionalContext) === turn.id;
  const human = turn.role === "human";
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
      if (phone && kind !== "system" && !open) {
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
  return (
    <div
      className={`kb-convview__turn kb-convview__turn--${human ? "human" : "assistant"}`}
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
        ) : (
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

const BlockView = memo(function BlockView(props: BlockProps): ReactElement {
  const { block, workOn, openRuns, activeKey, ...rest } = props;
  // CVRICH1: the runs cross turn boundaries, so they are laid out here, once per block, and each turn
  // is handed only its own part (compared by value in turnPropsEqual, so an untouched turn stays put).
  const work = workOn ? workLayout(block.assistants, rest.states, rest.overrides, openRuns, activeKey) : NO_WORK;
  return (
    <section className="kb-convview__block" data-testid="convview-block" data-block={blockKey(block)}>
      {block.human ? <TurnView turn={block.human} work={undefined} {...rest} /> : null}
      {block.assistants.map((t) => {
        const w = work.get(t.id);
        return w?.covered ? null : <TurnView key={t.id} turn={t} work={w} {...rest} />;
      })}
    </section>
  );
}, blockPropsEqual);

/** The blocks a text selection touches (first and last key, in list order) and their content at that moment. */
interface HeldSelection {
  from: string;
  to: string;
  blocks: ReadonlyMap<string, TurnBlock>;
}

const blockKeyAt = (n: Node | null): string | undefined =>
  (n instanceof Element ? n : n?.parentElement)?.closest<HTMLElement>("[data-block]")?.dataset.block;

/** What the document's selection holds of this list; null when it holds nothing. */
function heldIn(list: HTMLElement, shown: readonly TurnBlock[], prev: HeldSelection | null): HeldSelection | null {
  const sel = document.getSelection();
  if (!sel || sel.isCollapsed) return null;
  const ends: number[] = [];
  for (const n of [sel.anchorNode, sel.focusNode]) {
    if (!n || !list.contains(n)) continue;
    const key = blockKeyAt(n);
    const i = key === undefined ? -1 : shown.findIndex((b) => blockKey(b) === key);
    if (i >= 0) ends.push(i);
  }
  if (ends.length === 0) return null;
  const a = Math.min(...ends);
  const z = Math.max(...ends);
  const from = blockKey(shown[a]);
  const to = blockKey(shown[z]);
  if (prev && prev.from === from && prev.to === to) return prev;
  return { from, to, blocks: new Map(shown.slice(a, z + 1).map((b) => [blockKey(b), b])) };
}

export const ConvViewList = forwardRef<ConvListHandle, Props>(function ConvViewList(props, ref): ReactElement {
  const { states, linkCtx, place, onPlace, onAtEnd } = props;
  const harness = props.harness ?? "claude";
  const phone = useContext(ConvPhoneContext);
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const [held, setHeld] = useState<HeldSelection | null>(null);
  // How many Run and Run here buttons are armed (one, or none).
  const [armed, setArmed] = useState(0);
  const blocks = useMemo(
    () => (held ? props.blocks.map((b) => held.blocks.get(blockKey(b)) ?? b) : props.blocks),
    [props.blocks, held],
  );
  const lastIntent = useRef(Number.NEGATIVE_INFINITY);
  const [overrides, setOverrides] = useState<ReadonlyMap<string, FoldOverride>>(() => new Map());
  // CVRICH1: the opened work runs, by first member key. Like the overrides: per list instance, never stored.
  const [openRuns, setOpenRuns] = useState<ReadonlySet<string>>(() => new Set());
  const hl = useContext(ConvHighlightContext);
  const workOn = !phone && props.foldWork !== false;
  // What a toggle must keep still across its commit: the toggle's own place in the scroller, whether the
  // list was pinned at its end, and whether the keyboard was on the toggle. `alt` is where to look when
  // the toggle itself is gone (a run row whose run no longer exists: its first member's own toggle).
  const pendingFold = useRef<{ key: string; alt?: string; top: number; pinned: boolean; focus: boolean } | null>(null);
  const statesRef = useRef(states);
  statesRef.current = states;
  const hold = useCallback((key: string, from: HTMLElement | null | undefined, alt?: string): void => {
    const el = scrollerRef.current;
    if (!from || !el) return;
    pendingFold.current = {
      key,
      alt,
      top: from.getBoundingClientRect().top - el.getBoundingClientRect().top,
      pinned: el.scrollHeight - el.scrollTop - el.clientHeight <= AT_END_SLOP_PX,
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
  const windowed = blocks.length > WINDOW_BLOCKS;
  const keys = useMemo(() => blocks.map(blockKey), [blocks]);

  // A windowed list keeps every selected block mounted: a copy takes what is in the DOM.
  const rangeExtractor = useCallback(
    (r: Range): number[] => {
      const seen = defaultRangeExtractor(r);
      if (!held) return seen;
      const a = keys.indexOf(held.from);
      const z = keys.indexOf(held.to);
      if (a < 0 || z < 0) return seen;
      const all = new Set(seen);
      for (let i = a; i <= z; i += 1) all.add(i);
      return [...all].sort((x, y) => x - y);
    },
    [held, keys],
  );
  const virt = useVirtualizer({
    count: windowed ? blocks.length : 0,
    getScrollElement: () => scrollerRef.current,
    estimateSize: () => ESTIMATE_BLOCK_PX,
    overscan: OVERSCAN,
    getItemKey: (i) => keys[i] ?? i,
    rangeExtractor,
  });

  const atEndNow = (): boolean => {
    const el = scrollerRef.current;
    return !el || el.scrollHeight - el.scrollTop - el.clientHeight <= AT_END_SLOP_PX;
  };

  const blockRel = (key: string): number | null => {
    const el = scrollerRef.current;
    if (!el) return null;
    const node = Array.from(el.querySelectorAll<HTMLElement>("[data-block]")).find((n) => n.dataset.block === key);
    return node ? node.getBoundingClientRect().top - el.getBoundingClientRect().top : null;
  };

  // Where the list itself last moved the scroller, until the scroll event of that move. A write that moves
  // nothing fires no event, so it leaves no mark.
  const ownTop = useRef<number | null>(null);
  const setTop = useCallback((el: HTMLElement, to: number): void => {
    const before = el.scrollTop;
    el.scrollTop = to;
    if (el.scrollTop !== before) ownTop.current = el.scrollTop;
  }, []);

  const scrollToEnd = useCallback((): void => {
    const el = scrollerRef.current;
    if (!el) return;
    if (windowed && keys.length > 0) virt.scrollToIndex(keys.length - 1, { align: "end" });
    setTop(el, el.scrollHeight);
    window.requestAnimationFrame(() => {
      const e = scrollerRef.current;
      if (e) setTop(e, e.scrollHeight);
    });
  }, [windowed, keys, virt, setTop]);

  const jumpTo = useCallback(
    (turnId: string): boolean => {
      const idx = blocks.findIndex((b) => b.human?.id === turnId || b.assistants.some((t) => t.id === turnId));
      if (idx < 0) return false;
      const el = scrollerRef.current;
      if (windowed) virt.scrollToIndex(idx, { align: "start" });
      const rel = blockRel(keys[idx]);
      if (el && rel !== null) el.scrollTop += rel;
      return true;
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [blocks, keys, windowed, virt],
  );

  useImperativeHandle(
    ref,
    () => ({
      jumpTo: (turnId, toMark = false) => {
        endHold();
        if (!jumpTo(turnId)) return false;
        if (toMark) {
          markTurn.current = turnId;
          holdFrames.current = MARK_HOLD_FRAMES;
          holdLayout();
        }
        return true;
      },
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
    }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [jumpTo, scrollToEnd],
  );

  // First blocks: restore the remembered place, else open at the newest turn.
  const placedRef = useRef(false);
  useLayoutEffect(() => {
    if (placedRef.current || blocks.length === 0 || props.placePending) return;
    placedRef.current = true;
    if (place && jumpTo(place.turnId)) {
      const { turnId, path, above, gap } = place;
      const block = blocks.find((b) => b.human?.id === turnId || b.assistants.some((t) => t.id === turnId));
      placeRef.current = { key: block ? blockKey(block) : turnId, path, above, gap };
      wasAtEnd.current = false;
      holdLayout();
    } else {
      scrollToEnd();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [blocks.length, props.placePending]);

  // Follow the end while the operator is there; a prepend keeps the reading block in place.
  const wasAtEnd = useRef(true);
  const anchor = useRef<{ key: string; rel: number } | null>(null);
  const lastKey = keys[keys.length - 1];
  const firstKey = keys[0];
  const prevFirst = useRef<string | undefined>(firstKey);
  const stickEnd = useRef(false);
  useLayoutEffect(() => {
    if (prevFirst.current !== undefined && firstKey !== prevFirst.current && stickEnd.current) {
      // Stays set until loadingOlder settles, so every window of a chained load re-pins to the end.
      scrollToEnd();
    }
    if (prevFirst.current !== undefined && firstKey !== prevFirst.current && anchor.current) {
      const a = anchor.current;
      const idx = keys.indexOf(a.key);
      if (idx >= 0) {
        if (windowed) virt.scrollToIndex(idx, { align: "start" });
        const rel = blockRel(a.key);
        const el = scrollerRef.current;
        if (el && rel !== null) el.scrollTop += rel - a.rel;
      }
      anchor.current = null;
    }
    prevFirst.current = firstKey;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [firstKey]);
  // Letting a selection go, or a button disarmed, shows what was missed: a list still at its end follows it then.
  const holding = held !== null || armed > 0;
  useLayoutEffect(() => {
    if (placedRef.current && wasAtEnd.current && !holding) scrollToEnd();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [lastKey, holding]);

  useLayoutEffect(() => {
    if (props.followKey !== undefined && placedRef.current && wasAtEnd.current && !holding) scrollToEnd();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.followKey, holding]);

  // Scroll bookkeeping: at-end flag and the remembered place, once per frame.
  const frame = useRef<number | null>(null);
  const reportRef = useRef({ onPlace, onAtEnd });
  reportRef.current = { onPlace, onAtEnd };
  const lastAtEnd = useRef<boolean | null>(null);
  const blocksRef = useRef(blocks);
  blocksRef.current = blocks;
  const holdingRef = useRef(holding);
  holdingRef.current = holding;
  const armedRef = useRef(false);
  armedRef.current = armed > 0;
  // The last reported place, and how many more frames a new layout puts it back for.
  const placeRef = useRef<ReadingPlace | null>(null);
  const holdFrames = useRef(0);
  // The turn whose active find mark is held instead of the place on record; null = none.
  const markTurn = useRef<string | null>(null);
  const endHold = useCallback((): void => {
    holdFrames.current = 0;
    markTurn.current = null;
  }, []);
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
    const b = p ? blocksRef.current.find((x) => blockKey(x) === p.key) : undefined;
    const turn = b?.human ?? b?.assistants[0];
    if (p && turn) reportRef.current.onPlace({ turnId: turn.id, ordinal: turn.ordinal, path: p.path, above: p.above, gap: p.gap });
  }, []);
  const scheduleReport = useCallback((): void => {
    if (frame.current === null) frame.current = window.requestAnimationFrame(report);
  }, [report]);
  // Only a block's own command asks for a measure. The log is not observed: a figure that loads late
  // would stop the following.
  const blockHost = useMemo<ConvBlockHost>(
    () => ({ resized: scheduleReport, hold: (on) => setArmed((n) => n + (on ? 1 : -1)) }),
    [scheduleReport],
  );

  // The text was laid out again (its size, the list's width): the end stays the end, and anything else
  // keeps the element at the top edge there. Rows measure themselves over the next frames, so it is put
  // back in each of them; the reader's own scroll ends that at once.
  const holdRaf = useRef<number | null>(null);
  const putBack = useCallback((): void => {
    const el = scrollerRef.current;
    if (!el) return;
    if (markTurn.current !== null) {
      // A row is drawn at an estimated place and moves once the rows above it are measured: one scroll to the
      // mark, taken in between, would leave the hit outside the list.
      const mark = activeMarkIn(el, markTurn.current);
      const off = mark ? mark.getBoundingClientRect().top - el.getBoundingClientRect().top - el.clientHeight / 4 : 0;
      if (Math.abs(off) >= 1) setTop(el, el.scrollTop + off);
      return;
    }
    if (wasAtEnd.current && !holdingRef.current) {
      setTop(el, el.scrollHeight);
      return;
    }
    const delta = placeRef.current ? placeDelta(el, placeRef.current) : null;
    if (delta !== null && Math.abs(delta) >= 1) setTop(el, el.scrollTop + delta);
  }, [setTop]);
  const holdLayout = useCallback((): void => {
    putBack();
    holdFrames.current = Math.max(holdFrames.current, HOLD_FRAMES);
    if (holdRaf.current !== null) return;
    const step = (): void => {
      holdRaf.current = null;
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
  }, [putBack, report, endHold]);
  const textKey = props.textKey;
  const lastTextKey = useRef(textKey);
  useLayoutEffect(() => {
    if (lastTextKey.current === textKey) return;
    lastTextKey.current = textKey;
    if (placedRef.current) holdLayout();
  }, [textKey, holdLayout]);
  useEffect(() => {
    const el = scrollerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let was = { w: el.clientWidth, h: el.clientHeight, top: el.offsetTop };
    const ro = new ResizeObserver(() => {
      const now = { w: el.clientWidth, h: el.clientHeight, top: el.offsetTop };
      const moved = now.top - was.top;
      const rewrapped = now.w !== was.w;
      if (!rewrapped && moved === 0 && now.h === was.h) return;
      was = now;
      if (!placedRef.current) return;
      if (rewrapped || (wasAtEnd.current && !holdingRef.current)) {
        holdLayout();
        return;
      }
      // A line of chrome came or went above the list: the text stays where it is on the screen.
      if (moved !== 0) setTop(el, el.scrollTop + moved);
      scheduleReport();
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [holdLayout, scheduleReport, setTop]);

  useEffect(() => {
    const onSelection = (): void => {
      const el = scrollerRef.current;
      if (el) setHeld((prev) => heldIn(el, blocksRef.current, prev));
    };
    document.addEventListener("selectionchange", onSelection);
    return () => document.removeEventListener("selectionchange", onSelection);
  }, []);
  // CVPERF: a scroll that leaves the top within ~1.5 screens asks for the older window (the
  // same path as the button, so the reading block keeps its place). Only a scroll event
  // triggers it; mounting alone never does.
  const liveProps = useRef(props);
  liveProps.current = props;
  const loadEarlierRef = useRef<(keepEnd?: boolean) => void>(() => undefined);
  const autoPending = useRef(false);
  const settleTimer = useRef<number | null>(null);
  const noteIntent = useCallback((): void => {
    lastIntent.current = Date.now();
    endHold();
  }, [endHold]);
  const onScroll = useCallback((): void => {
    const el = scrollerRef.current;
    // While a button is armed only the reader leaves the end or comes back to it. A line of chrome that goes,
    // or a new width, still makes the list move the scroller to keep the text in place: that is not the reader.
    const own = el !== null && ownTop.current === el.scrollTop;
    ownTop.current = null;
    if (armedRef.current && !own) wasAtEnd.current = atEndNow();
    scheduleReport();
    const lp = liveProps.current;
    if (!el || el.clientHeight <= 0 || autoPending.current || !lp.canLoadOlder || lp.loadingOlder) return;
    if (Date.now() - lastIntent.current > INTENT_MS) return;
    if (el.scrollTop <= NEAR_TOP_SCREENS * el.clientHeight) {
      autoPending.current = true;
      loadEarlierRef.current(false);
    }
  }, [scheduleReport]);
  useEffect(
    () => () => {
      if (frame.current !== null) window.cancelAnimationFrame(frame.current);
      if (holdRaf.current !== null) window.cancelAnimationFrame(holdRaf.current);
      if (settleTimer.current !== null) window.clearTimeout(settleTimer.current);
    },
    [],
  );
  useEffect(() => {
    report();
  }, [report, blocks.length]);

  const loadEarlier = (keepEnd = false): void => {
    const el = scrollerRef.current;
    // An auto-fill of a short list keeps the operator at the newest turn; anything else holds the reading block.
    stickEnd.current = keepEnd;
    if (keepEnd) anchor.current = null;
    if (el && !keepEnd) {
      const top = el.getBoundingClientRect().top;
      for (const node of Array.from(el.querySelectorAll<HTMLElement>("[data-block]"))) {
        const r = node.getBoundingClientRect();
        if (r.bottom > top) {
          anchor.current = { key: node.dataset.block ?? "", rel: r.top - top };
          break;
        }
      }
    }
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
  }, [overrides, openRuns]);

  const renderBlock = (b: TurnBlock): ReactElement => (
    <BlockView
      block={b}
      states={states}
      linkCtx={linkCtx}
      overrides={overrides}
      onToggle={onToggle}
      onRun={onRun}
      harness={harness}
      workOn={workOn}
      openRuns={openRuns}
      activeKey={workOn ? hl.activeKey : null}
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
      data-testid={props.scrollTestId ?? "convview-scroll"}
      {...(phone ? {} : { tabIndex: 0, role: "group", "aria-label": "Turns" })}
    >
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
          {props.hiddenSubagent > 0 ? ` · ${plural(props.hiddenSubagent, "subagent turn")} not shown` : ""}
        </p>
      </div>
      <ConvBlockHostContext.Provider value={blockHost}>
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
                >
                  {renderBlock(blocks[v.index])}
                </div>
              ))}
            </div>
          ) : (
            blocks.map((b) => <div key={blockKey(b)}>{renderBlock(b)}</div>)
          )}
        </div>
      </ConvBlockHostContext.Provider>
    </div>
  );
});
