// CVVIEW - the scrolling turn list of the Conversation view. Text nodes only.
//
// One scroller. Up to WINDOW_BLOCKS human-turn blocks render plain; above that
// the blocks are windowed with @tanstack/react-virtual (the rail's pattern), keyed
// by block so a prepend keeps every measured size. A "Load earlier" prepend keeps
// the block the operator was reading where it was (key + offset, restored after
// the blocks change).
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
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { Icon } from "@kb/ui/icons";
import { PresumedCaption } from "../BindingChip";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvMarkdown } from "./ConvMarkdown";
import { ConvToolLine } from "./ConvToolLine";
import { ConvHighlightContext, ConvText, copyText, keepFocus } from "./ConvText";
import {
  decisionKinds,
  effectiveOpen,
  foldLine,
  isOpen,
  KIND_CHIPS,
  kindOf,
  type FoldOverride,
  type ItemKind,
  type KindStates,
  type TurnBlock,
} from "./convKinds";
import type { LinkCtx } from "./convLinks";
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

/**
 * Test seam: called with the turn id every time a `TurnView` body renders, so a test can
 * count which rows a capture re-rendered. Null (a no-op) in production.
 */
export const convRenderProbe: { current: ((turnId: string) => void) | null } = { current: null };

export interface ConvListHandle {
  /** Scroll the block holding this turn id to the top; false when it is not loaded. */
  jumpTo(turnId: string): boolean;
  scrollToEnd(): void;
  scrollByPx(dy: number): void;
  /** Whether the list is at its end right now (measured). */
  isAtEnd(): boolean;
  scroller(): HTMLDivElement | null;
}

export interface ConvPlace {
  turnId: string;
  offset: number;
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
  onPlace(p: ConvPlace): void;
  onAtEnd(atEnd: boolean): void;
  /** Names the agent in the copy tooltip; defaults to claude. */
  harness?: string;
  /**
   * TAILSPA: changes whenever the live tail grew the list. A reader pinned to the end follows it; a
   * reader who scrolled up is never moved. Absent = no live tail (nothing follows).
   */
  followKey?: string;
}

export const blockKey = (b: TurnBlock): string => b.human?.id ?? b.assistants[0]?.id ?? "empty";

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
  const forced = hl.activeKey !== null && (hl.activeKey === hitKey || hl.activeKey.startsWith(`${hitKey}:`));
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
  return (
    <div
      className={`kb-convview__item${item.item === "Prose" && kind === "claude" ? " kb-convview__item--md" : ""}${item.item === "ToolCall" ? " kb-convview__item--tool" : ""}${itemChevron ? " kb-convview__item--fold" : ""}`}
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
    const hitKey = `${turn.id}:${m.index}`;
    const forced = hl.activeKey !== null && (hl.activeKey === hitKey || hl.activeKey.startsWith(`${hitKey}:`));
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

interface RowProps {
  states: KindStates;
  linkCtx: LinkCtx;
  overrides: ReadonlyMap<string, FoldOverride>;
  onToggle(key: string, next: boolean, from?: HTMLElement | null): void;
  harness: string;
}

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

const blockTurns = (b: TurnBlock): Turn[] => (b.human ? [b.human, ...b.assistants] : [...b.assistants]);

function sameBlock(a: TurnBlock, b: TurnBlock): boolean {
  if (a.human !== b.human || a.assistants.length !== b.assistants.length) return false;
  return a.assistants.every((t, i) => t === b.assistants[i]);
}

const turnPropsEqual = (p: RowProps & { turn: Turn }, n: RowProps & { turn: Turn }): boolean =>
  p.turn === n.turn &&
  p.states === n.states &&
  p.linkCtx === n.linkCtx &&
  p.onToggle === n.onToggle &&
  p.harness === n.harness &&
  sameOverridesFor([p.turn.id], p.overrides, n.overrides);

const blockPropsEqual = (p: RowProps & { block: TurnBlock }, n: RowProps & { block: TurnBlock }): boolean =>
  sameBlock(p.block, n.block) &&
  p.states === n.states &&
  p.linkCtx === n.linkCtx &&
  p.onToggle === n.onToggle &&
  p.harness === n.harness &&
  sameOverridesFor(blockTurns(n.block).map((t) => t.id), p.overrides, n.overrides);

const TurnView = memo(function TurnView(props: RowProps & { turn: Turn }): ReactElement {
  const { turn, states, linkCtx, overrides, onToggle, harness } = props;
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
  turn.items.forEach((item, i) => {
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
      const key = `${turn.id}:${i}:${kind}`;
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
    </div>
  );
}, turnPropsEqual);

const BlockView = memo(function BlockView(props: RowProps & { block: TurnBlock }): ReactElement {
  const { block, ...rest } = props;
  return (
    <section className="kb-convview__block" data-testid="convview-block" data-block={blockKey(block)}>
      {block.human ? <TurnView turn={block.human} {...rest} /> : null}
      {block.assistants.map((t) => (
        <TurnView key={t.id} turn={t} {...rest} />
      ))}
    </section>
  );
}, blockPropsEqual);

export const ConvViewList = forwardRef<ConvListHandle, Props>(function ConvViewList(props, ref): ReactElement {
  const { blocks, states, linkCtx, place, onPlace, onAtEnd } = props;
  const harness = props.harness ?? "claude";
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const lastIntent = useRef(Number.NEGATIVE_INFINITY);
  const [overrides, setOverrides] = useState<ReadonlyMap<string, FoldOverride>>(() => new Map());
  // What a toggle must keep still across its commit: the toggle's own place in the scroller, whether the
  // list was pinned at its end, and whether the keyboard was on the toggle.
  const pendingFold = useRef<{ key: string; top: number; pinned: boolean; focus: boolean } | null>(null);
  const statesRef = useRef(states);
  statesRef.current = states;
  const onToggle = useCallback((key: string, next: boolean, from?: HTMLElement | null): void => {
    const el = scrollerRef.current;
    if (from && el) {
      pendingFold.current = {
        key,
        top: from.getBoundingClientRect().top - el.getBoundingClientRect().top,
        pinned: el.scrollHeight - el.scrollTop - el.clientHeight <= AT_END_SLOP_PX,
        focus: document.activeElement === from,
      };
    }
    setOverrides((m) => {
      // Always a new map: the commit effect below must run once per toggle, even for a no-op.
      const n = new Map(m);
      const kind = key.slice(key.lastIndexOf(":") + 1) as ItemKind;
      // An override equal to the kind default carries no information.
      if (next === isOpen(kind, statesRef.current)) n.delete(key);
      else n.set(key, next ? "open" : "folded");
      return n;
    });
  }, []);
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

  const virt = useVirtualizer({
    count: windowed ? blocks.length : 0,
    getScrollElement: () => scrollerRef.current,
    estimateSize: () => ESTIMATE_BLOCK_PX,
    overscan: OVERSCAN,
    getItemKey: (i) => keys[i] ?? i,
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

  const scrollToEnd = useCallback((): void => {
    const el = scrollerRef.current;
    if (!el) return;
    if (windowed && keys.length > 0) virt.scrollToIndex(keys.length - 1, { align: "end" });
    el.scrollTop = el.scrollHeight;
    window.requestAnimationFrame(() => {
      const e = scrollerRef.current;
      if (e) e.scrollTop = e.scrollHeight;
    });
  }, [windowed, keys, virt]);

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
      jumpTo,
      scrollToEnd,
      scrollByPx: (dy) => {
        // The strip forwards the operator's wheel here: that is their input on the list.
        lastIntent.current = Date.now();
        if (scrollerRef.current) scrollerRef.current.scrollTop += dy;
      },
      isAtEnd: atEndNow,
      scroller: () => scrollerRef.current,
    }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [jumpTo, scrollToEnd],
  );

  // First blocks: restore the remembered place, else open at the newest turn.
  const placedRef = useRef(false);
  useLayoutEffect(() => {
    if (placedRef.current || blocks.length === 0) return;
    placedRef.current = true;
    if (place && jumpTo(place.turnId)) {
      const el = scrollerRef.current;
      if (el) el.scrollTop -= place.offset;
    } else {
      scrollToEnd();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [blocks.length]);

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
  useLayoutEffect(() => {
    if (placedRef.current && wasAtEnd.current) scrollToEnd();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [lastKey]);

  useLayoutEffect(() => {
    if (props.followKey !== undefined && placedRef.current && wasAtEnd.current) scrollToEnd();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.followKey]);

  // Scroll bookkeeping: at-end flag and the remembered place, once per frame.
  const frame = useRef<number | null>(null);
  const reportRef = useRef({ onPlace, onAtEnd });
  reportRef.current = { onPlace, onAtEnd };
  const lastAtEnd = useRef<boolean | null>(null);
  const blocksRef = useRef(blocks);
  blocksRef.current = blocks;
  const report = useCallback((): void => {
    frame.current = null;
    const el = scrollerRef.current;
    if (!el) return;
    const at = atEndNow();
    wasAtEnd.current = at;
    if (lastAtEnd.current !== at) {
      lastAtEnd.current = at;
      reportRef.current.onAtEnd(at);
    }
    const top = el.getBoundingClientRect().top;
    for (const node of Array.from(el.querySelectorAll<HTMLElement>("[data-block]"))) {
      const r = node.getBoundingClientRect();
      if (r.bottom > top) {
        const b = blocksRef.current.find((x) => blockKey(x) === node.dataset.block);
        if (b) {
          const turn = b.human ?? b.assistants[0];
          if (turn) reportRef.current.onPlace({ turnId: turn.id, offset: r.top - top });
        }
        break;
      }
    }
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
  }, []);
  const onScroll = useCallback((): void => {
    if (frame.current === null) frame.current = window.requestAnimationFrame(report);
    const el = scrollerRef.current;
    const lp = liveProps.current;
    if (!el || el.clientHeight <= 0 || autoPending.current || !lp.canLoadOlder || lp.loadingOlder) return;
    if (Date.now() - lastIntent.current > INTENT_MS) return;
    if (el.scrollTop <= NEAR_TOP_SCREENS * el.clientHeight) {
      autoPending.current = true;
      loadEarlierRef.current(false);
    }
  }, [report]);
  useEffect(
    () => () => {
      if (frame.current !== null) window.cancelAnimationFrame(frame.current);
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
    let node: HTMLElement | null = null;
    for (const c of Array.from(el.querySelectorAll<HTMLElement>("[data-fold-key]"))) {
      if (c.getAttribute("data-fold-key") === p.key) {
        node = c;
        break;
      }
    }
    if (!node) {
      for (const c of Array.from(el.querySelectorAll<HTMLElement>("[data-fold-members]"))) {
        if ((c.getAttribute("data-fold-members") ?? "").split(" ").includes(p.key)) {
          node = c;
          break;
        }
      }
    }
    if (p.pinned) scrollToEnd();
    else if (node) {
      const delta = node.getBoundingClientRect().top - el.getBoundingClientRect().top - p.top;
      if (delta !== 0) el.scrollTop += delta;
    }
    if (p.focus && node) node.focus({ preventScroll: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [overrides]);

  const renderBlock = (b: TurnBlock): ReactElement => (
    <BlockView block={b} states={states} linkCtx={linkCtx} overrides={overrides} onToggle={onToggle} harness={harness} />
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
      data-testid="convview-scroll"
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
    </div>
  );
});
