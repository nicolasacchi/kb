// CVLOOK - one tool call as ONE line, the way Claude Code's own transcript shows it: a dot
// coloured by outcome (green ok, red failed, dim when no result paired), the tool name in bold
// and its headline argument dim, then the bounded result underneath. A result that is a
// unified diff is shown with +/-/@@ colouring (the only code colouring the view has); shell
// output keeps its whitespace and scrolls sideways instead of wrapping.

import { createContext, useContext, useEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import type { Item } from "../../api/generated/Item";
import type { ToolView } from "../../api/generated/ToolView";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvDiff } from "./ConvDiff";
import { ConvHighlightContext, ConvText, keepFocus } from "./ConvText";
import { ConvToolBadge, ConvToolView, hasToolViewBody, toolDiffChars } from "./ConvToolView";
import { looksLikeDiff } from "./convDiff";
import type { LinkCtx } from "./convLinks";
import { cappedRaw } from "./convState";
import { isTruncatedResult, resultSize } from "./leanTurn";

/**
 * TURNSLIM: loads one turn's FULL shape (by ordinal) and swaps it in for the held lean one.
 * Provided by the view that owns the turn windows; absent in a bare render, where a truncated
 * result simply has nothing to open.
 */
export const ConvFullContext = createContext<((ordinal: number) => Promise<void>) | null>(null);

/**
 * What the reader opened or closed inside the tool lines (a full result, a diff), by hit key. The list
 * holds it: a windowed list unmounts the rows out of sight, and they come back as they were left. A plain
 * map, read once per mount: nothing renders again when it changes. Null in a bare render.
 */
export const ConvOpenedContext = createContext<Map<string, boolean> | null>(null);

export type ToolItem = Extract<Item, { item: "ToolCall" }>;
export type ToolStatus = "ok" | "err" | "unk";

export function toolStatus(item: ToolItem): ToolStatus {
  if (!item.result || item.unpaired) return "unk";
  return item.result.is_error ? "err" : "ok";
}

/** PHUICONV: the phone's leading glyph by tool name; any other tool keeps the status dot. */
const TOOL_ICON: Record<string, "File" | "Pen" | "Terminal" | "Search" | "Link"> = {
  Read: "File",
  Edit: "Pen",
  Write: "Pen",
  MultiEdit: "Pen",
  NotebookEdit: "Pen",
  Bash: "Terminal",
  Grep: "Search",
  Glob: "Search",
  WebFetch: "Link",
  WebSearch: "Link",
};

/** "1.2 KB" style size of a raw result, for the phone's Output badge. */
export function sizeBadge(chars: number): string {
  if (chars < 1000) return `${chars} chars`;
  if (chars < 1_000_000) return `${(chars / 1000).toFixed(chars < 10_000 ? 1 : 0)}k chars`;
  return `${(chars / 1_000_000).toFixed(1)}M chars`;
}

const STATUS_LABEL: Record<ToolStatus, string> = { ok: "succeeded", err: "failed", unk: "no result yet" };

function foldQuery(query: string): string {
  return query.trim().toLowerCase().replace(/\s+/g, " ");
}

/** The raw result with every occurrence of the find query marked; the text itself when there is nothing to mark. */
export function markRaw(text: string, query: string, activeFirst: boolean): ReactNode {
  const needle = foldQuery(query);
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

/** Diffs up to this size open by themselves under their tool line. */
const DIFF_AUTO_OPEN_CHARS = 20_000;

export function RawResult({
  raw,
  hitKey,
  isError,
  stubBytes,
  onLoadFull,
  noDiff,
}: {
  raw: string;
  hitKey: string;
  isError: boolean;
  /** TOOLVIEW: a typed diff is shown above, so this body is never coloured or opened as a diff. */
  noDiff?: boolean;
  /** TURNSLIM: set when the body was left off the lean read (its real size in bytes). */
  stubBytes?: number;
  /** TURNSLIM: fetches the full turn; the body arrives through new props, not through this promise. */
  onLoadFull?: () => Promise<void>;
}): ReactElement {
  const hl = useContext(ConvHighlightContext);
  const phone = useContext(ConvPhoneContext);
  const rawActive = hl.activeKey === `${hitKey}:raw`;
  const isDiff = !noDiff && raw.length <= DIFF_AUTO_OPEN_CHARS && looksLikeDiff(raw);
  const stub = stubBytes !== undefined;
  const kept = useContext(ConvOpenedContext);
  const keptKey = `${hitKey}:raw`;
  // A body that is not here stays closed: opening it is what asks for it.
  const [left] = useState(() => (stub ? undefined : kept?.get(keptKey)));
  const [open, setOpen] = useState(left ?? isDiff);
  // TOOLVIEW: true while the body is open only because it opened by itself as a diff.
  const selfOpened = useRef(isDiff && left === undefined);
  // A stub opens onto a short wait; a load that returns with the body still absent says so.
  const [settled, setSettled] = useState(false);
  const toggle = (): void => {
    const next = !open;
    selfOpened.current = false;
    kept?.set(keptKey, next);
    setOpen(next);
    if (next && stub && onLoadFull) {
      setSettled(false);
      void onLoadFull()
        .catch(() => undefined)
        .then(() => setSettled(true));
    }
  };
  const size = stub ? stubBytes : raw.length;
  // The find opens the one result that holds its active hit; nothing else changes.
  useEffect(() => {
    if (rawActive) {
      selfOpened.current = false;
      setOpen(true);
    }
  }, [rawActive]);
  // TOOLVIEW: a typed diff that arrives on a refetch takes over; the self-opened raw diff closes.
  useEffect(() => {
    if (noDiff && selfOpened.current) {
      selfOpened.current = false;
      setOpen(false);
    }
  }, [noDiff]);
  const capped = open && !stub ? cappedRaw(raw) : null;
  const diff = capped !== null && !capped.truncated && isDiff;
  let body: ReactNode = null;
  if (capped) {
    if (diff) {
      // Mark per line: the first line holding the query leads (a multi-line query is not marked in a diff).
      const needle = foldQuery(hl.query);
      const lines = capped.text.split("\n");
      const firstLine = needle.length < 2 ? -1 : lines.findIndex((l) => l.toLowerCase().includes(needle));
      body = <ConvDiff text={capped.text} renderLine={(l, i) => markRaw(l, hl.query, rawActive && i === firstLine)} />;
    } else {
      body = markRaw(capped.text, hl.query, rawActive);
    }
  }
  return (
    <div className="kb-convview__rawwrap">
      <button
        type="button"
        className="kb-convview__disc"
        data-testid="convview-show-full"
        aria-expanded={open}
        {...(phone ? { "aria-label": `${open ? "Hide" : "Show"} full result, ${sizeBadge(size)}` } : {})}
        onMouseDown={keepFocus}
        onClick={toggle}
      >
        <ConvIcon name="chevron" phone={phone} />
        {phone ? (
          <>
            <span className="kb-convview__disc-label">Output</span>
            <span className="kb-convview__disc-badge">{sizeBadge(size)}</span>
          </>
        ) : (
          <span className="kb-convview__disc-label">{open ? "Hide full result" : "Show full result"}</span>
        )}
      </button>
      {open && stub ? (
        <p className="kb-convview__note" data-testid="convview-raw-loading">
          {settled || !onLoadFull ? "The full result could not be loaded" : "Loading the full result..."}
        </p>
      ) : null}
      {capped ? (
        <>
          <pre className={`kb-convview__raw${isError ? " kb-convview__raw--err" : ""}`} data-testid="convview-raw">
            {body}
          </pre>
          {capped.truncated ? <p className="kb-convview__note">truncated in view</p> : null}
        </>
      ) : null}
    </div>
  );
}

/**
 * TOOLVIEW: the typed view under the tool line. A diff sits behind its own disclosure and opens
 * by itself under the raw diff's size rule; a todo list or a delegation line is always shown.
 */
function TypedView({ view, ctx, hitKey }: { view: ToolView; ctx: LinkCtx; hitKey: string }): ReactElement {
  const phone = useContext(ConvPhoneContext);
  const kept = useContext(ConvOpenedContext);
  const keptKey = `${hitKey}:view`;
  // null until the reader toggles, so a view that arrives later still opens by the rule.
  const [chosen, setChosen] = useState<boolean | null>(() => kept?.get(keptKey) ?? null);
  const open = chosen ?? (view.view !== "diff" || toolDiffChars(view) <= DIFF_AUTO_OPEN_CHARS);
  return (
    <div className="kb-cvtv-wrap">
      {view.view === "diff" ? (
        <button
          type="button"
          className="kb-convview__disc"
          data-testid="convtool-diff-toggle"
          aria-expanded={open}
          {...(phone ? { "aria-label": `${open ? "Hide" : "Show"} diff` } : {})}
          onMouseDown={keepFocus}
          onClick={() => {
            kept?.set(keptKey, !open);
            setChosen(!open);
          }}
        >
          <ConvIcon name="chevron" phone={phone} />
          <span className="kb-convview__disc-label">{phone ? "Diff" : open ? "Hide diff" : "Show diff"}</span>
        </button>
      ) : null}
      {open ? <ConvToolView view={view} ctx={ctx} hitKey={hitKey} /> : null}
    </div>
  );
}

/** CONVFOLD: the fold chevron of a visible tool block (absent in a bare render: no chevron). */
export interface ToolFold {
  /** The block's fold key, carried as `data-fold-key` so a focus can follow the toggle. */
  foldKey: string;
  /** The find holds this block open: the chevron says so and does nothing. */
  held: boolean;
  onFold(from: HTMLElement): void;
}

export function ConvToolLine({
  item,
  ctx,
  hitKey,
  ordinal,
  fold,
}: {
  item: ToolItem;
  ctx: LinkCtx;
  hitKey: string;
  /** TURNSLIM: the owning turn's ordinal, for the on-demand full read of a truncated result. */
  ordinal?: number;
  fold?: ToolFold;
}): ReactElement {
  const status = toolStatus(item);
  const loadFull = useContext(ConvFullContext);
  const phone = useContext(ConvPhoneContext);
  const glyph = phone ? TOOL_ICON[item.name] : undefined;
  const GlyphIcon = glyph ? Icon[glyph] : null;
  // TOOLVIEW: the engine's typed reading, when it made one; absent = the line exactly as before.
  const view = item.view ?? null;
  const typed = view !== null && hasToolViewBody(view) ? view : null;
  const typedDiff = typed !== null && typed.view === "diff";
  // One unit: the line, its `└ summary` and the disclosure with its panel indented beneath.
  return (
    <div className="kb-cvtool-unit" data-testid="convview-toolunit">
      <span className={`kb-cvtool kb-cvtool--${status}`} data-status={status} data-testid="convview-toolline">
        {fold ? (
          <button
            type="button"
            className="kb-cvtool__fold"
            data-testid="convview-toolfold"
            data-fold-key={fold.foldKey}
            aria-expanded="true"
            aria-label={`Fold ${item.name}`}
            title={fold.held ? "Held open by find" : "Fold this block"}
            {...(fold.held ? { "aria-disabled": true } : {})}
            onMouseDown={keepFocus}
            onClick={(e) => {
              if (!fold.held) fold.onFold(e.currentTarget);
            }}
          >
            <ConvIcon name="chevron" phone={phone} />
          </button>
        ) : null}
        {GlyphIcon ? (
          <span className="kb-cvtool__dot kb-cvtool__dot--icon" role="img" aria-label={STATUS_LABEL[status]}>
            <GlyphIcon width={14} height={14} aria-hidden="true" focusable={false} />
          </span>
        ) : (
          <span className="kb-cvtool__dot" role="img" aria-label={STATUS_LABEL[status]} />
        )}
        <span className="kb-cvtool__name">{item.name}</span>
        {item.headline ? (
          <span className="kb-cvtool__args">
            <ConvText text={item.headline} ctx={ctx} hitKey={hitKey} />
          </span>
        ) : null}
        {view ? <ConvToolBadge view={view} /> : null}
      </span>
      {item.result ? (
        <span className={`kb-cvtool__result${item.result.is_error ? " kb-cvtool__result--err" : ""}`}>
          <ConvText text={item.result.preview} ctx={ctx} hitKey={`${hitKey}:r`} />
        </span>
      ) : null}
      {typed ? <TypedView view={typed} ctx={ctx} hitKey={hitKey} /> : null}
      {item.result && (item.result.raw || isTruncatedResult(item)) ? (
        <RawResult
          raw={item.result.raw}
          hitKey={hitKey}
          isError={item.result.is_error}
          noDiff={typedDiff}
          {...(isTruncatedResult(item)
            ? {
                stubBytes: resultSize(item.result),
                ...(loadFull && ordinal !== undefined ? { onLoadFull: () => loadFull(ordinal) } : {}),
              }
            : {})}
        />
      ) : null}
    </div>
  );
}
