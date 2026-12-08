// CVLOOK - one tool call as ONE line, the way Claude Code's own transcript shows it: a dot
// coloured by outcome (green ok, red failed, dim when no result paired), the tool name in bold
// and its headline argument dim, then the bounded result underneath. A result that is a
// unified diff is shown with +/-/@@ colouring (the only code colouring the view has); shell
// output keeps its whitespace and scrolls sideways instead of wrapping.

import { useContext, useEffect, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import type { Item } from "../../api/generated/Item";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvDiff } from "./ConvDiff";
import { ConvHighlightContext, ConvText, keepFocus } from "./ConvText";
import { looksLikeDiff } from "./convDiff";
import type { LinkCtx } from "./convLinks";
import { cappedRaw } from "./convState";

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

export function RawResult({ raw, hitKey, isError }: { raw: string; hitKey: string; isError: boolean }): ReactElement {
  const hl = useContext(ConvHighlightContext);
  const phone = useContext(ConvPhoneContext);
  const rawActive = hl.activeKey === `${hitKey}:raw`;
  const isDiff = raw.length <= DIFF_AUTO_OPEN_CHARS && looksLikeDiff(raw);
  const [open, setOpen] = useState(isDiff);
  // The find opens the one result that holds its active hit; nothing else changes.
  useEffect(() => {
    if (rawActive) setOpen(true);
  }, [rawActive]);
  const capped = open ? cappedRaw(raw) : null;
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
        {...(phone ? { "aria-label": `${open ? "Hide" : "Show"} full result, ${sizeBadge(raw.length)}` } : {})}
        onMouseDown={keepFocus}
        onClick={() => setOpen((o) => !o)}
      >
        <ConvIcon name="chevron" phone={phone} />
        {phone ? (
          <>
            <span className="kb-convview__disc-label">Output</span>
            <span className="kb-convview__disc-badge">{sizeBadge(raw.length)}</span>
          </>
        ) : (
          <span className="kb-convview__disc-label">{open ? "Hide full result" : "Show full result"}</span>
        )}
      </button>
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

export function ConvToolLine({ item, ctx, hitKey }: { item: ToolItem; ctx: LinkCtx; hitKey: string }): ReactElement {
  const status = toolStatus(item);
  const phone = useContext(ConvPhoneContext);
  const glyph = phone ? TOOL_ICON[item.name] : undefined;
  const GlyphIcon = glyph ? Icon[glyph] : null;
  // One unit: the line, its `└ summary` and the disclosure with its panel indented beneath.
  return (
    <div className="kb-cvtool-unit" data-testid="convview-toolunit">
      <span className={`kb-cvtool kb-cvtool--${status}`} data-status={status} data-testid="convview-toolline">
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
      </span>
      {item.result ? (
        <>
          <span className={`kb-cvtool__result${item.result.is_error ? " kb-cvtool__result--err" : ""}`}>
            <ConvText text={item.result.preview} ctx={ctx} hitKey={`${hitKey}:r`} />
          </span>
          {item.result.raw ? <RawResult raw={item.result.raw} hitKey={hitKey} isError={item.result.is_error} /> : null}
        </>
      ) : null}
    </div>
  );
}
