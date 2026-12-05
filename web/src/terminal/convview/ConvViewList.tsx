// CVVIEW - the scrolling turn list of the Conversation view. Text nodes only.
//
// One scroller. Up to WINDOW_BLOCKS human-turn blocks render plain; above that
// the blocks are windowed with @tanstack/react-virtual (the rail's pattern), keyed
// by block so a prepend keeps every measured size. A "Load earlier" prepend keeps
// the block the operator was reading where it was (key + offset, restored after
// the blocks change).

import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useContext,
  type ReactElement,
  type ReactNode,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { toast } from "../../lib/toast";
import { PresumedCaption } from "../BindingChip";
import { tryWriteClipboardText } from "../clipboard";
import { ConvHighlightContext, ConvText, keepFocus } from "./ConvText";
import { foldLine, isOpen, kindOf, decisionKinds, type ItemKind, type KindStates, type TurnBlock } from "./convKinds";
import type { LinkCtx } from "./convLinks";
import { answerText, cappedRaw, promptText } from "./convState";

export const WINDOW_BLOCKS = 40;
const ESTIMATE_BLOCK_PX = 180;
const OVERSCAN = 6;
const AT_END_SLOP_PX = 4;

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

function copy(text: string): void {
  void tryWriteClipboardText(text).then((ok) => {
    if (!ok) toast.err("Could not copy to the clipboard");
  });
}

/** The raw result with every occurrence of the find query marked; the text itself when there is nothing to mark. */
function markRaw(text: string, query: string, activeFirst: boolean): ReactNode {
  const needle = query.trim().toLowerCase().replace(/\s+/g, " ");
  if (needle.length < 2 || text === "") return text;
  // A whitespace-folded copy (as the find scan folds), each folded char keeping its original span.
  let folded = "";
  const starts: number[] = [];
  const ends: number[] = [];
  for (let k = 0; k < text.length; ) {
    let j = k + 1;
    if (/\s/.test(text[k])) {
      while (j < text.length && /\s/.test(text[j])) j += 1;
      folded += " ";
    } else {
      folded += text[k].toLowerCase();
    }
    starts.push(k);
    ends.push(j);
    k = j;
  }
  if (folded.length !== starts.length) return text; // a case map changed the length: do not guess
  const out: ReactNode[] = [];
  let at = 0;
  let n = 0;
  let fi = 0;
  for (let i = folded.indexOf(needle); i !== -1; i = folded.indexOf(needle, fi)) {
    const from = starts[i];
    const to = ends[i + needle.length - 1];
    if (from > at) out.push(text.slice(at, from));
    out.push(
      <mark key={`m${n}`} className="kb-convview__mark" data-active={activeFirst && n === 0 ? "true" : undefined}>
        {text.slice(from, to)}
      </mark>,
    );
    n += 1;
    at = to;
    fi = i + needle.length;
  }
  if (n === 0) return text;
  if (at < text.length) out.push(text.slice(at));
  return out;
}

function RawResult({ raw, hitKey }: { raw: string; hitKey: string }): ReactElement {
  const hl = useContext(ConvHighlightContext);
  const rawActive = hl.activeKey === `${hitKey}:raw`;
  const [open, setOpen] = useState(false);
  // The find opens the one result that holds its active hit; nothing else changes.
  useEffect(() => {
    if (rawActive) setOpen(true);
  }, [rawActive]);
  const capped = open ? cappedRaw(raw) : null;
  return (
    <div className="kb-convview__rawwrap">
      <button
        type="button"
        className="kb-convview__btn kb-convview__btn--quiet"
        data-testid="convview-show-full"
        aria-expanded={open}
        onMouseDown={keepFocus}
        onClick={() => setOpen((o) => !o)}
      >
        {open ? "Hide full result" : "Show full result"}
      </button>
      {capped ? (
        <>
          <pre className="kb-convview__raw" data-testid="convview-raw">
            {markRaw(capped.text, hl.query, rawActive)}
          </pre>
          {capped.truncated ? <p className="kb-convview__note">truncated in view</p> : null}
        </>
      ) : null}
    </div>
  );
}

interface ItemProps {
  turn: Turn;
  item: Item;
  index: number;
  kind: ItemKind;
  states: KindStates;
  expanded: boolean;
  onExpand(): void;
  linkCtx: LinkCtx;
}

function ItemRow({ turn, item, index, kind, states, expanded, onExpand, linkCtx }: ItemProps): ReactElement | null {
  const hl = useContext(ConvHighlightContext);
  if (kind === "system") return null;
  const hitKey = `${turn.id}:${index}`;
  // The find's active hit shows its own line open (that hit only; the fold state is untouched).
  const forced = hl.activeKey !== null && (hl.activeKey === hitKey || hl.activeKey.startsWith(`${hitKey}:`));
  if (!isOpen(kind, states) && !expanded && !forced) {
    const fl = foldLine(kind, item);
    return (
      <button
        type="button"
        className="kb-convview__fold"
        data-kb-kind={kind}
        data-testid="convview-fold"
        title="Show this line"
        onMouseDown={keepFocus}
        onClick={onExpand}
      >
        <span className="kb-convview__fold-text">{fl.text || kind}</span>
        <span className="kb-convview__fold-chars">{fl.chars} chars</span>
      </button>
    );
  }
  let body: ReactElement;
  switch (item.item) {
    case "Prose":
      body = <ConvText text={item.text} ctx={linkCtx} hitKey={hitKey} />;
      break;
    case "Command":
      body = <ConvText text={item.args ? `${item.name} ${item.args}` : item.name} ctx={linkCtx} hitKey={hitKey} />;
      break;
    case "Decision":
      body = <ConvText text={kind === "mine" ? (item.answer ?? "") : item.prompt} ctx={linkCtx} hitKey={hitKey} />;
      break;
    case "ToolCall":
      body = (
        <>
          <span className="kb-convview__tool">
            <span className="kb-convview__toolname">{item.name}</span>{" "}
            <ConvText text={item.headline} ctx={linkCtx} hitKey={hitKey} />
          </span>
          {item.result ? (
            <>
              <span className={`kb-convview__preview${item.result.is_error ? " kb-convview__preview--err" : ""}`}>
                <ConvText text={item.result.preview} ctx={linkCtx} hitKey={`${hitKey}:r`} />
              </span>
              {item.result.raw ? <RawResult raw={item.result.raw} hitKey={hitKey} /> : null}
            </>
          ) : null}
        </>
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
  return (
    <div className="kb-convview__item" data-kb-kind={kind} data-testid="convview-item">
      {body}
    </div>
  );
}

function TurnView(props: {
  turn: Turn;
  states: KindStates;
  linkCtx: LinkCtx;
  expandedKeys: ReadonlySet<string>;
  onExpand(key: string): void;
}): ReactElement {
  const { turn, states, linkCtx, expandedKeys, onExpand } = props;
  const human = turn.role === "human";
  const time = timeOf(turn.ts);
  return (
    <div
      className={`kb-convview__turn kb-convview__turn--${human ? "human" : "assistant"}`}
      data-turn={turn.id}
      data-testid="convview-turn"
    >
      <div className="kb-convview__turnhead">
        <span className="kb-convview__ord">#{turn.ordinal}</span>
        {time ? <span className="kb-convview__time">{time}</span> : null}
        {human ? (
          <button
            type="button"
            className="kb-convview__btn kb-convview__btn--quiet"
            data-testid="convview-copy-prompt"
            onMouseDown={keepFocus}
            onClick={() => copy(promptText(turn))}
          >
            Copy prompt
          </button>
        ) : (
          <button
            type="button"
            className="kb-convview__btn kb-convview__btn--quiet"
            data-testid="convview-copy-answer"
            title="Copies Claude's written answer for this turn. Tool output is not included."
            onMouseDown={keepFocus}
            onClick={() => copy(answerText(turn))}
          >
            Copy answer
          </button>
        )}
      </div>
      {turn.items.map((item, i) => {
        const faces: ItemKind[] = [];
        if (item.item === "Decision") {
          const f = decisionKinds(item);
          faces.push(f.prompt);
          if (f.answer) faces.push(f.answer);
        } else {
          faces.push(kindOf(turn, item));
        }
        return faces.map((kind) => {
          const key = `${turn.id}:${i}:${kind}`;
          return (
            <ItemRow
              key={key}
              turn={turn}
              item={item}
              index={i}
              kind={kind}
              states={states}
              expanded={expandedKeys.has(key)}
              onExpand={() => onExpand(key)}
              linkCtx={linkCtx}
            />
          );
        });
      })}
    </div>
  );
}

function BlockView(props: {
  block: TurnBlock;
  states: KindStates;
  linkCtx: LinkCtx;
  expandedKeys: ReadonlySet<string>;
  onExpand(key: string): void;
}): ReactElement {
  const { block, ...rest } = props;
  return (
    <section className="kb-convview__block" data-testid="convview-block" data-block={blockKey(block)}>
      {block.human ? <TurnView turn={block.human} {...rest} /> : null}
      {block.assistants.map((t) => (
        <TurnView key={t.id} turn={t} {...rest} />
      ))}
    </section>
  );
}

export const ConvViewList = forwardRef<ConvListHandle, Props>(function ConvViewList(props, ref): ReactElement {
  const { blocks, states, linkCtx, place, onPlace, onAtEnd } = props;
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const [expandedKeys, setExpandedKeys] = useState<ReadonlySet<string>>(() => new Set());
  const onExpand = useCallback((key: string): void => setExpandedKeys((s) => new Set(s).add(key)), []);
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
  useLayoutEffect(() => {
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
  const onScroll = useCallback((): void => {
    if (frame.current === null) frame.current = window.requestAnimationFrame(report);
  }, [report]);
  useEffect(
    () => () => {
      if (frame.current !== null) window.cancelAnimationFrame(frame.current);
    },
    [],
  );
  useEffect(() => {
    report();
  }, [report, blocks.length]);

  const loadEarlier = (): void => {
    const el = scrollerRef.current;
    if (el) {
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
  };

  const renderBlock = (b: TurnBlock): ReactElement => (
    <BlockView block={b} states={states} linkCtx={linkCtx} expandedKeys={expandedKeys} onExpand={onExpand} />
  );

  return (
    <div className="kb-convview__scroll" ref={scrollerRef} onScroll={onScroll} data-testid="convview-scroll">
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
            onClick={loadEarlier}
          >
            {props.loadingOlder ? "Loading..." : "Load earlier"}
          </button>
        ) : null}
        <p className="kb-convview__note" data-testid="convview-caption">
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
