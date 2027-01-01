// CVLOOK - Claude's answers as Markdown, in the terminal's own face and colours.
//
// SECURITY: the house posture of NoteMarkdown/CommentBody. No raw-HTML plugin and no
// inner-HTML sink: raw HTML in a transcript reaches the page as TEXT (react-markdown
// turns an html node into a text node), a Markdown image renders as its alt text and never
// loads, and every link goes through `safeHref` with `rel="noopener noreferrer"` and the shared
// tooltip.
//
// CVRICH1 - omp's dialect, with that posture unchanged. Three things are now DRAWN rather than
// shown as their source: an `svg` fence through an `<img>` data URI and a `mermaid` fence in the
// sandboxed frame (both ConvFigure's, which keeps the source one toggle away), and TeX math
// through KaTeX with `trust: false`, which arrives as a hast tree and becomes React elements like
// the rest of the document. `:::` directive blocks (mdDirectives.ts splits the text, ConvDirective
// lays the blocks out) and `> [!KIND]` quote callouts are plain elements around the same leaves.
// The math kit is a lazy chunk: until it arrives (and for a text with no math candidate) the
// text renders exactly as before.
//
// RUN: a shell fence's code panel may carry a Run button (ConvRun.tsx owns it and its two-step
// confirm). It exists only inside a `ConvRunContext`; without one the panel's DOM is unchanged.
//
// FIND: every text leaf of the document is wrapped, by a tiny AST pass, in a `conv-t` element
// that carries its document-order index. The leaf component renders the text through `ConvText`
// (link chips + `<mark>` highlights) with the item's `hitKey` (`${turn.id}:${i}`), exactly as a
// flat run was rendered before. Only the FIRST leaf holding the query carries `data-active`, so
// the one-active-mark-per-key behaviour is kept. The find index is over the raw Markdown text:
// a query spanning a Markdown boundary (`**a** b`) scrolls to the item but marks nothing.
// CVRICH1: a text with directives is several Markdown segments that fill ONE leaf array in
// document order (a directive's title is a leaf too), so the indices stay global; each directive
// knows the leaf range it can hide and shows it while the lead leaf is inside. Rendered math
// holds no leaves.
//
// PERFORMANCE: the parsed element tree is cached per text (module LRU, 200 entries) and is
// independent of the link context and the find query (both reach the leaves through React
// context), so scrolling, find typing and context changes never re-parse. A Markdown render is
// capped at MD_CAP_CHARS; the rest of a longer answer shows as plain text with a note (a cut
// inside a directive leaves it unclosed, which the grammar reads as running to the end).

import {
  Children,
  createContext,
  Fragment,
  memo,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentPropsWithoutRef,
  type CSSProperties,
  type ElementType,
  type ReactElement,
  type ReactNode,
  type RefObject,
} from "react";
import Markdown, { type Components, type Options } from "react-markdown";
import { Icon } from "@kb/ui/icons";
import remarkGfm from "remark-gfm";
import { ConvDiff } from "./ConvDiff";
import { CalloutBox, ConvDirective, ConvDirectiveContext, type DirPaneView, type DirView } from "./ConvDirective";
import { ConvFigure, figureKindOf, type FigureKind } from "./ConvFigure";
import { ConvGrowingContext } from "./tailContext";
import { ConvQuoteContext } from "../quote/quoteContext";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { useConvRunControl } from "./ConvRun";
import { hidesSomething, RunBox, useRunOffer } from "./RunBox";
import { ConvHighlightContext, ConvMarked, ConvText, copyTextOk, keepFocus, LinkHost, linkTitle, safeHref } from "./ConvText";
import { looksLikeDiff } from "./convDiff";
import type { LinkCtx } from "./convLinks";
import { calloutKindOf, hasDirective, parseDirectives, type MdBlock, type Pane } from "./mdDirectives";
import { ensureMath, hasMathCandidate, mathEpoch, mathKit, normalizeMathDelims, subscribeMath, type MathKit } from "./mdMath";
import "./convMarkdown.css";

/** At most this many characters of one answer are parsed as Markdown. */
export const MD_CAP_CHARS = 20_000;
const CACHE_MAX = 200;

type HNode = {
  type?: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: HNode[];
  /** Where it stands in the text: known for what the parser made. */
  position?: { start?: { line?: number } };
};

const NO_TEXT_PARENTS = new Set(["table", "thead", "tbody", "tfoot", "tr", "ul", "ol"]);

function textOf(n: HNode | undefined): string {
  if (!n) return "";
  if (typeof n.value === "string") return n.value;
  return (n.children ?? []).map(textOf).join("");
}

function langOf(code: HNode | undefined): string {
  const cls = code?.properties?.className;
  const list = Array.isArray(cls) ? cls : typeof cls === "string" ? cls.split(" ") : [];
  const hit = list.find((c) => typeof c === "string" && c.startsWith("language-"));
  return typeof hit === "string" ? hit.slice("language-".length) : "";
}

const isBlank = (n: HNode): boolean => n.type === "text" && (n.value ?? "").trim() === "";

function el(tagName: string, properties: Record<string, unknown>, children: HNode[]): HNode {
  return { type: "element", tagName, properties, children };
}

// ----- CVRICH1: `> [!KIND] Title` quote callouts -----

/** Cheap pre-check on the source: the step below only runs for a text that could hold a marker. */
const QUOTE_CALLOUT_HINT = /\[![A-Za-z]+\]/;
const QUOTE_MARK_RE = /^\s*\[!([A-Za-z]+)\][ \t]*/;

/**
 * The callout a block quote is when its first line is `[!KIND]` (a known kind, any case): the
 * marker line is removed, what follows the marker on that line is the title, the rest is the
 * body. null for any other quote. Builds new nodes; the quote is never mutated.
 */
function quoteCallout(quote: HNode): HNode | null {
  const kids = quote.children ?? [];
  const at = kids.findIndex((k) => !isBlank(k));
  const p = kids[at];
  if (!p || p.type !== "element" || p.tagName !== "p") return null;
  const inline = p.children ?? [];
  const lead = inline[0];
  if (!lead || lead.type !== "text" || typeof lead.value !== "string") return null;
  const m = QUOTE_MARK_RE.exec(lead.value);
  const kind = m ? calloutKindOf(m[1]) : null;
  if (!m || !kind) return null;
  const title: HNode[] = [];
  const rest: HNode[] = [];
  // The marker line ends at the paragraph's first line break (a soft one is a "\n" in a text node).
  let onLine = true;
  const unmarked: HNode[] = [{ type: "text", value: lead.value.slice(m[0].length) }, ...inline.slice(1)];
  for (const node of unmarked) {
    if (!onLine) {
      rest.push(node);
      continue;
    }
    if (node.type === "element" && node.tagName === "br") {
      onLine = false;
      continue;
    }
    if (node.type === "text" && typeof node.value === "string") {
      const nl = node.value.indexOf("\n");
      if (nl !== -1) {
        onLine = false;
        if (nl > 0) title.push({ type: "text", value: node.value.slice(0, nl) });
        if (nl + 1 < node.value.length) rest.push({ type: "text", value: node.value.slice(nl + 1) });
        continue;
      }
      if (node.value === "") continue;
    }
    title.push(node);
  }
  if (title.every(isBlank)) title.length = 0;
  const all = [...(rest.every(isBlank) ? [] : [{ ...p, children: rest }]), ...kids.slice(at + 1)];
  // The quote's own line breaks around its blocks are dropped, so the box is the `:::` form's.
  let from = 0;
  let to = all.length;
  while (from < to && isBlank(all[from])) from += 1;
  while (to > from && isBlank(all[to - 1])) to -= 1;
  const body = all.slice(from, to);
  return el("conv-callout", { dataKind: kind, dataTitled: title.length > 0, dataBody: body.length > 0 }, [
    el("conv-slot", {}, title),
    el("conv-slot", {}, body),
  ]);
}

function quoteCalloutPlugin() {
  return (tree: HNode): void => {
    const walk = (node: HNode): void => {
      if (!node.children) return;
      node.children = node.children.map((c) => (c.type === "element" && c.tagName === "blockquote" ? (quoteCallout(c) ?? c) : c));
      node.children.forEach(walk);
    };
    walk(tree);
  };
}

// ----- CVRICH1: the list shapes of `:::steps` and `:::stats` -----

type Shape = "steps" | "stats";
type StepState = "done" | "failed" | "pending";

const STEP_RE = /^\s*([\u2713\u2717\u25cb])(?:[ \t]+|$)/;
const STEP_LABEL: Record<StepState, string> = { done: "Done", failed: "Failed", pending: "Pending" };
const STAT_DOT = "\u00b7";
const STAT_ARROW = "\u2192";
const BLOCK_TAGS = new Set(["p", "ul", "ol", "pre", "blockquote", "table", "div", "hr", "h1", "h2", "h3", "h4", "h5", "h6"]);

/** A list item that starts with a state mark, as a step (the mark removed, the state on the row); else null. */
function stepOf(li: HNode): HNode | null {
  const blocks = li.children ?? [];
  const first = blocks.find((k) => !isBlank(k));
  // A loose item's text sits in its first paragraph.
  const host = first && first.type === "element" && first.tagName === "p" ? first : li;
  const kids = host.children ?? [];
  const at = kids.findIndex((k) => !isBlank(k));
  const lead = kids[at];
  if (!lead || lead.type !== "text" || typeof lead.value !== "string") return null;
  const m = STEP_RE.exec(lead.value);
  if (!m) return null;
  const state: StepState = m[1] === "\u2713" ? "done" : m[1] === "\u2717" ? "failed" : "pending";
  const text = lead.value.slice(m[0].length);
  const stripped: HNode[] = [...kids.slice(0, at), ...(text ? [{ type: "text", value: text }] : []), ...kids.slice(at + 1)];
  const body = host === li ? stripped : blocks.map((k) => (k === host ? { ...host, children: stripped } : k));
  return el("div", { className: ["kb-cvmd__step"], role: "listitem", dataState: state }, [
    // The mark is drawn by CSS from the state; this names it for assistive tech.
    el("span", { className: ["kb-cvmd__stepmark"], role: "img", ariaLabel: STEP_LABEL[state] }, []),
    el("div", { className: ["kb-cvmd__stepbody"] }, body),
  ]);
}

/** A list item that reads `value \u00b7 label` (inline content only), as a tile; else null. */
function statOf(li: HNode): HNode | null {
  const blocks = (li.children ?? []).filter((k) => !isBlank(k));
  const only = blocks.length === 1 ? blocks[0] : undefined;
  const host = only && only.type === "element" && only.tagName === "p" ? only : li;
  const kids = host.children ?? [];
  if (kids.some((k) => k.type === "element" && BLOCK_TAGS.has(k.tagName ?? ""))) return null;
  const at = kids.findIndex((k) => k.type === "text" && typeof k.value === "string" && k.value.includes(STAT_DOT));
  if (at === -1) return null;
  const text = kids[at].value as string;
  const cut = text.indexOf(STAT_DOT);
  const head = text.slice(0, cut).trimEnd();
  const tail = text.slice(cut + 1).trimStart();
  const value: HNode[] = [...kids.slice(0, at), ...(head ? [{ type: "text", value: head }] : [])];
  const label: HNode[] = [...(tail ? [{ type: "text", value: tail }] : []), ...kids.slice(at + 1)];
  if (value.every(isBlank) || label.every(isBlank)) return null;
  // `before \u2192 after`: the old value is dimmed beside the new one.
  const plain = value.length === 1 && value[0].type === "text" ? (value[0].value as string) : "";
  const arrow = plain.indexOf(STAT_ARROW);
  const was = arrow > 0 ? plain.slice(0, arrow).trimEnd() : "";
  const now = arrow > 0 ? plain.slice(arrow + 1).trimStart() : "";
  const shown: HNode[] =
    was && now
      ? [el("span", { className: ["kb-cvmd__statwas"] }, [{ type: "text", value: was }]), { type: "text", value: ` ${STAT_ARROW} ${now}` }]
      : value;
  return el("div", { className: ["kb-cvmd__stat"], role: "listitem" }, [
    el("div", { className: ["kb-cvmd__statval"] }, shown),
    el("div", { className: ["kb-cvmd__statlabel"] }, label),
  ]);
}

/**
 * Reshape the top-level lists of a `:::steps` / `:::stats` body. All or nothing: when any item of
 * any top-level list does not fit the shape the tree is left as ordinary Markdown.
 */
function shapePlugin(shape: Shape) {
  const itemOf = shape === "steps" ? stepOf : statOf;
  return () =>
    (tree: HNode): void => {
      const kids = tree.children ?? [];
      const shaped = new Map<HNode, HNode>();
      for (const list of kids) {
        if (list.type !== "element" || (list.tagName !== "ul" && list.tagName !== "ol")) continue;
        const items: HNode[] = [];
        for (const li of list.children ?? []) {
          if (li.type !== "element" || li.tagName !== "li") continue;
          const item = itemOf(li);
          if (!item) return;
          items.push(item);
        }
        if (items.length === 0) return;
        shaped.set(list, el("div", { className: [`kb-cvmd__${shape}`], role: "list" }, items));
      }
      if (shaped.size > 0) tree.children = kids.map((k) => shaped.get(k) ?? k);
    };
}

/** Wrap every text leaf (and every code block body) so the components can render it through ConvText. */
function leafPlugin(leaves: string[]) {
  return () => (tree: HNode) => {
    const walk = (node: HNode): void => {
      if (!node.children) return;
      const out: HNode[] = [];
      for (const c of node.children) {
        // CVRICH1: rendered math is KaTeX's own tree (its text is glyph runs and the TeX
        // annotation); it holds no find leaves.
        const cls = c.properties?.className;
        if (c.type === "element" && Array.isArray(cls) && cls.includes("katex")) {
          out.push(c);
          continue;
        }
        if (c.type === "element" && c.tagName === "pre") {
          const code = (c.children ?? []).find((x) => x.type === "element" && x.tagName === "code");
          const raw = textOf(code ?? c);
          const text = raw.endsWith("\n") ? raw.slice(0, -1) : raw;
          const idx = leaves.length;
          leaves.push(text);
          out.push({
            ...c,
            properties: { ...c.properties, dataLang: langOf(code) },
            children: [
              {
                type: "element",
                tagName: "conv-code",
                properties: { dataLeaf: idx, dataLang: langOf(code) },
                children: [{ type: "text", value: text }],
              },
            ],
          });
          continue;
        }
        if ((c.type === "text" || c.type === "raw") && typeof c.value === "string") {
          const parentHoldsNoText = NO_TEXT_PARENTS.has(node.tagName ?? "");
          if (parentHoldsNoText || c.value.trim() === "") {
            out.push(c.type === "raw" ? { type: "text", value: c.value } : c);
            continue;
          }
          const idx = leaves.length;
          leaves.push(c.value);
          out.push({
            type: "element",
            tagName: "conv-t",
            properties: { dataLeaf: idx },
            children: [{ type: "text", value: c.value }],
          });
          continue;
        }
        walk(c);
        out.push(c);
      }
      node.children = out;
    };
    walk(tree);
  };
}

// ----- the leaf context: the link context, the item's key and the one leaf that leads the find -----

interface MdMeta {
  ctx: LinkCtx;
  hitKey: string;
  /** Document-order index of the first leaf holding the find query, else -1. */
  first: number;
}

const MdMetaContext = createContext<MdMeta | null>(null);
/** Inside a link label: text is highlighted but never linkified (no nested anchors). */
const PlainContext = createContext(false);

function leafIndex(node: HNode | undefined): number {
  const v = node?.properties?.dataLeaf;
  return typeof v === "number" ? v : Number(v ?? -1);
}

function Leaf({ node }: { node?: HNode }): ReactElement {
  const meta = useContext(MdMetaContext);
  const plain = useContext(PlainContext);
  const text = textOf(node);
  if (!meta) return <>{text}</>;
  const lead = leafIndex(node) === meta.first;
  return plain ? (
    <ConvMarked text={text} hitKey={meta.hitKey} activeLead={lead} />
  ) : (
    <ConvText text={text} ctx={meta.ctx} hitKey={meta.hitKey} activeLead={lead} />
  );
}

function CodeBody({ node }: { node?: HNode }): ReactElement {
  const meta = useContext(MdMetaContext);
  const hl = useContext(ConvHighlightContext);
  const text = textOf(node);
  const lang = String(node?.properties?.dataLang ?? "");
  const lead = meta ? leafIndex(node) === meta.first : true;
  const key = meta?.hitKey;
  if (lang === "diff" || looksLikeDiff(text)) {
    const needle = hl.query.trim().toLowerCase();
    const firstLine = needle.length < 2 ? -1 : text.split("\n").findIndex((l) => l.toLowerCase().includes(needle));
    return (
      <code className="kb-cvmd__code">
        <ConvDiff
          text={text}
          renderLine={(l, i) => <ConvMarked text={l} hitKey={key} activeLead={lead && i === firstLine} />}
        />
      </code>
    );
  }
  return (
    <code className="kb-cvmd__code">
      <ConvMarked text={text} hitKey={key} activeLead={lead} />
    </code>
  );
}

/**
 * CVLOOK2: a block is a keyboard stop only while it really scrolls sideways (it is a Tab stop per
 * block otherwise, which a long answer multiplies). Measured on mount and whenever the box or the
 * fonts change; the value is tabIndex only, so a re-measure never moves layout.
 */
function useOverflowTab<T extends HTMLElement>(): { ref: RefObject<T | null>; tabIndex: 0 | undefined } {
  const ref = useRef<T | null>(null);
  const [over, setOver] = useState(false);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const check = (): void => setOver(el.scrollWidth > el.clientWidth);
    check();
    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      ro = new ResizeObserver(check);
      ro.observe(el);
    }
    let live = true;
    void document.fonts?.ready?.then(() => {
      if (live) check();
    });
    return () => {
      live = false;
      ro?.disconnect();
    };
  }, []);
  return { ref, tabIndex: over ? 0 : undefined };
}

const COPIED_MS = 1500;

function CopyIcon({ done }: { done: boolean }): ReactElement {
  const phone = useContext(ConvPhoneContext);
  return <ConvIcon name={done ? "codecopied" : "codecopy"} phone={phone} />;
}

/** CVRICH1: a `mermaid` / `svg` fence. ConvFigure owns the head, the label and Copy; the code body stays ours. */
function FigurePanel({ kind, code, children }: { kind: FigureKind; code: string; children?: ReactNode }): ReactElement {
  const hl = useContext(ConvHighlightContext);
  const pre = useOverflowTab<HTMLPreElement>();
  const needle = hl.query.trim().toLowerCase();
  // A find hit in the source shows the source, where the marks are.
  const forceSource = needle.length >= 2 && code.toLowerCase().includes(needle);
  return (
    <ConvFigure kind={kind} source={code} forceSource={forceSource}>
      <pre className="kb-cvmd__pre" ref={pre.ref} tabIndex={pre.tabIndex}>
        {children}
      </pre>
    </ConvFigure>
  );
}

function CodePanel({ node, children }: { node?: HNode; children?: ReactNode }): ReactElement {
  const code = textOf(node);
  const lang = String(node?.properties?.dataLang ?? "");
  const growing = useContext(ConvGrowingContext);
  const kind = growing ? null : figureKindOf(lang);
  return kind ? (
    <FigurePanel kind={kind} code={code}>
      {children}
    </FigurePanel>
  ) : (
    <CodeBox code={code} lang={lang} line={node?.position?.start?.line ?? 0}>
      {children}
    </CodeBox>
  );
}

function CodeBox({ code, lang, line, children }: { code: string; lang: string; line: number; children?: ReactNode }): ReactElement {
  const pre = useOverflowTab<HTMLPreElement>();
  // RUN: null unless a host offers Run and this is a shell block of a finished turn. The item key is
  // `${turn.id}:${i}`, so what precedes its last colon is the turn.
  const itemKey = useContext(MdMetaContext)?.hitKey;
  const turnId = itemKey === undefined ? null : itemKey.slice(0, Math.max(0, itemKey.lastIndexOf(":")));
  const run = useConvRunControl(code, lang, turnId);
  // RUNS: what stands in its place where the daemon runs commands itself. A command that hides a character is not
  // copied either.
  const offer = useRunOffer(code, lang, turnId, line);
  const hides = hidesSomething(offer);
  const growing = useContext(ConvGrowingContext);
  const quote = useContext(ConvQuoteContext);
  const px = useContext(ConvPhoneContext) ? 20 : 14;
  const [copied, setCopied] = useState(false);
  const timer = useRef(0);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const onCopy = (): void => {
    void copyTextOk(code).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), COPIED_MS);
    });
  };
  const body = (
    <pre className="kb-cvmd__pre" ref={pre.ref} tabIndex={pre.tabIndex}>
      {children}
    </pre>
  );
  return (
    <div className="kb-cvmd__codebox" data-testid="convmd-codebox" {...(run ? { "data-run": "" } : {})}>
      <div className="kb-cvmd__codehead">
        <span className="kb-cvmd__lang">{lang || "text"}</span>
        <span className="kb-cvmd__copywrap">
          {run?.button}
          <span className="kb-cvmd__copied" role="status" aria-live="polite" data-testid="convmd-copied">
            {copied ? "Copied" : ""}
          </span>
          {quote !== null && !growing && !hides ? (
            <button
              type="button"
              className="kb-cvmd__copy"
              data-testid="convmd-quote"
              aria-label="Quote code"
              title="Put this code on the prompt, quoted"
              onMouseDown={keepFocus}
              onClick={() => quote(code)}
            >
              <Icon.Quote width={px} height={px} aria-hidden="true" focusable={false} />
            </button>
          ) : null}
          {hides ? null : (
            <button
              type="button"
              className="kb-cvmd__copy"
              data-testid="convmd-copy"
              aria-label="Copy code"
              title="Copy code"
              onMouseDown={keepFocus}
              onClick={onCopy}
            >
              <CopyIcon done={copied} />
            </button>
          )}
        </span>
      </div>
      {run?.status}
      {offer === null ? body : <RunBox offer={offer}>{body}</RunBox>}
    </div>
  );
}

/** CVRICH1: the `> [!KIND]` quote form, drawn by the same box as `:::KIND`. Its two children are the title and body slots. */
function QuoteCallout({ node, children }: { node?: HNode; children?: ReactNode }): ReactElement {
  const [title, body] = Children.toArray(children);
  const props = node?.properties;
  return (
    <CalloutBox kind={calloutKindOf(String(props?.dataKind ?? "")) ?? "note"} title={props?.dataTitled ? title : null}>
      {props?.dataBody ? body : null}
    </CalloutBox>
  );
}

function TableWrap({ children }: { children?: ReactNode }): ReactElement {
  const wrap = useOverflowTab<HTMLDivElement>();
  return (
    <div className="kb-cvmd__tablewrap" ref={wrap.ref} tabIndex={wrap.tabIndex}>
      <table className="kb-cvmd__table">{children}</table>
    </div>
  );
}

type NodeProps<T extends ElementType> = ComponentPropsWithoutRef<T> & { node?: unknown };

/** The column's alignment from the Markdown alignment row; an unaligned column is explicitly left, never inherited. */
function cellStyle(style: CSSProperties | undefined, align: string | undefined): CSSProperties {
  if (style) return style;
  return align === "right" || align === "center" ? { textAlign: align } : { textAlign: "left" };
}

function heading(level: 1 | 2 | 3 | 4 | 5 | 6) {
  const Tag = `h${level}` as const;
  return function Heading({ children }: NodeProps<typeof Tag>): ReactElement {
    return <Tag className={`kb-cvmd__h kb-cvmd__h--${level}`}>{children}</Tag>;
  };
}

const COMPONENTS = {
  "conv-t": Leaf,
  "conv-code": CodeBody,
  "conv-callout": QuoteCallout,
  "conv-slot": ({ children }: { children?: ReactNode }) => <>{children}</>,
  pre: CodePanel,
  p: ({ children }: NodeProps<"p">) => <p className="kb-cvmd__p">{children}</p>,
  h1: heading(1),
  h2: heading(2),
  h3: heading(3),
  h4: heading(4),
  h5: heading(5),
  h6: heading(6),
  strong: ({ children }: NodeProps<"strong">) => <strong className="kb-cvmd__strong">{children}</strong>,
  em: ({ children }: NodeProps<"em">) => <em>{children}</em>,
  del: ({ children }: NodeProps<"del">) => <del>{children}</del>,
  ul: ({ children, className }: NodeProps<"ul">) => <ul className={`kb-cvmd__list ${className ?? ""}`.trim()}>{children}</ul>,
  ol: ({ children, start }: NodeProps<"ol">) => (
    <ol className="kb-cvmd__list kb-cvmd__list--ol" start={start}>
      {children}
    </ol>
  ),
  li: ({ children, className }: NodeProps<"li">) => <li className={`kb-cvmd__li ${className ?? ""}`.trim()}>{children}</li>,
  blockquote: ({ children }: NodeProps<"blockquote">) => <blockquote className="kb-cvmd__quote">{children}</blockquote>,
  hr: () => <hr className="kb-cvmd__hr" />,
  input: ({ checked }: NodeProps<"input">) => (
    <input type="checkbox" className="kb-cvmd__task" checked={!!checked} disabled readOnly aria-label={checked ? "done" : "not done"} />
  ),
  // Inline code only: a fenced block's code is replaced by `conv-code` above.
  code: ({ children }: NodeProps<"code">) => <code className="kb-cvmd__icode">{children}</code>,
  img: ({ alt }: NodeProps<"img">) => <span className="kb-cvmd__img">{alt ? `[image: ${alt}]` : "[image]"}</span>,
  a: ({ href, children, node }: NodeProps<"a">) => {
    const safe = safeHref(href);
    if (!safe) return <span>{children}</span>;
    return (
      <a
        className="kb-convview__link"
        href={safe}
        target="_blank"
        rel="noopener noreferrer"
        title={linkTitle(safe)}
        onMouseDown={keepFocus}
      >
        <PlainContext.Provider value>{children}</PlainContext.Provider>
        <LinkHost href={safe} label={textOf(node as HNode | undefined)} />
      </a>
    );
  },
  table: ({ children }: NodeProps<"table">) => <TableWrap>{children}</TableWrap>,
  th: ({ children, style, align }: NodeProps<"th">) => (
    <th className="kb-cvmd__th" style={cellStyle(style, align)}>
      {children}
    </th>
  ),
  td: ({ children, style, align }: NodeProps<"td">) => (
    <td className="kb-cvmd__td" style={cellStyle(style, align)}>
      {children}
    </td>
  ),
} as unknown as Components;

// ----- the per-text cache -----

interface Entry {
  element: ReactElement;
  leaves: string[];
  /**
   * CVRICH1: the math epoch the entry was built at, null when the text holds no math candidate
   * (such an entry never depends on the kit and is served at any epoch).
   */
  epoch: number | null;
}

type Plugins = NonNullable<Options["rehypePlugins"]>;

// ----- CVRICH1: directive blocks around the Markdown segments -----

interface Build {
  /** The ONE leaf array of the text, filled in document order by every segment and title. */
  leaves: string[];
  /** The next directive's document-order ordinal (its state key). */
  n: number;
  md(text: string, shape?: Shape): ReactElement;
}

/** A directive's title as a find leaf; `plain` inside a button (highlighted, never linkified). */
function titleOf(b: Build, title: string, plain: boolean): ReactNode | null {
  if (title === "") return null;
  const node: HNode = { type: "text", value: title, properties: { dataLeaf: b.leaves.length } };
  b.leaves.push(title);
  return plain ? (
    <PlainContext.Provider value>
      <Leaf node={node} />
    </PlainContext.Provider>
  ) : (
    <Leaf node={node} />
  );
}

function bodyOf(b: Build, blocks: readonly MdBlock[], shape?: Shape): ReactNode[] {
  return blocks.map((blk, i) =>
    blk.type === "md" ? <Fragment key={i}>{b.md(blk.text, shape)}</Fragment> : <ConvDirective key={i} view={viewOf(b, blk)} />,
  );
}

function paneOf(b: Build, pane: Pane, plain: boolean): DirPaneView {
  const title = titleOf(b, pane.title, plain);
  const from = b.leaves.length;
  const body = bodyOf(b, pane.children);
  return { title, body, from, to: b.leaves.length };
}

// Order matters throughout: a title is pushed before its body so the leaves stay in document order.
function viewOf(b: Build, blk: Exclude<MdBlock, { type: "md" }>): DirView {
  const n = b.n;
  b.n += 1;
  switch (blk.type) {
    case "details": {
      const title = titleOf(b, blk.title, true);
      const from = b.leaves.length;
      const body = bodyOf(b, blk.children);
      return { type: "details", n, title, body, from, to: b.leaves.length };
    }
    case "callout": {
      const title = titleOf(b, blk.title, false);
      return { type: "callout", kind: blk.kind, title, body: bodyOf(b, blk.children), empty: blk.children.length === 0 };
    }
    case "tabs":
      return { type: "tabs", n, panes: blk.panes.map((p) => paneOf(b, p, true)) };
    case "columns":
    case "cards":
      return { type: blk.type, panes: blk.panes.map((p) => paneOf(b, p, false)) };
    default: {
      const title = titleOf(b, blk.title, false);
      return { type: blk.type, title, body: bodyOf(b, blk.children, blk.type === "tree" ? undefined : blk.type) };
    }
  }
}

function buildEntry(text: string): Entry {
  const leaves: string[] = [];
  const wantsMath = hasMathCandidate(text);
  const kit: MathKit | null = wantsMath ? mathKit() : null;
  const remark: Plugins = kit ? [remarkGfm, ...kit.remarkPlugins] : [remarkGfm];
  // Everything that reshapes the tree runs before the leaf pass, which runs last.
  const before: Plugins = [...(kit ? kit.rehypePlugins : []), ...(QUOTE_CALLOUT_HINT.test(text) ? [quoteCalloutPlugin] : [])];
  const leaf = leafPlugin(leaves);
  const md = (src: string, shape?: Shape): ReactElement =>
    Markdown({
      children: kit ? normalizeMathDelims(src) : src,
      remarkPlugins: remark,
      rehypePlugins: shape ? [...before, shapePlugin(shape), leaf] : [...before, leaf],
      components: COMPONENTS,
    });
  const element = hasDirective(text) ? <>{bodyOf({ leaves, n: 0, md }, parseDirectives(text))}</> : md(text);
  return { element, leaves, epoch: wantsMath ? mathEpoch() : null };
}

const cache = new Map<string, Entry>();
let parses = 0;

/** Test seam: how many Markdown parses ran since the last reset. */
export function __convMarkdownParses(): number {
  return parses;
}

export function __resetConvMarkdownCache(): void {
  cache.clear();
  parses = 0;
}

function entryFor(text: string): Entry {
  const hit = cache.get(text);
  // CVRICH1: a math entry is keyed on the epoch too, so one built before the kit arrived is not
  // served after it.
  if (hit && (hit.epoch === null || hit.epoch === mathEpoch())) {
    cache.delete(text);
    cache.set(text, hit);
    return hit;
  }
  parses += 1;
  const entry = buildEntry(text);
  cache.delete(text);
  cache.set(text, entry);
  if (cache.size > CACHE_MAX) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  return entry;
}

/** Where the Markdown part ends: the cap, pulled back to a line boundary when one is near. */
export function splitForCap(text: string): { head: string; rest: string } {
  if (text.length <= MD_CAP_CHARS) return { head: text, rest: "" };
  const nl = text.lastIndexOf("\n", MD_CAP_CHARS);
  const at = nl > MD_CAP_CHARS / 2 ? nl : MD_CAP_CHARS;
  return { head: text.slice(0, at), rest: text.slice(at) };
}

function firstLeafWith(leaves: readonly string[], query: string): number {
  const needle = query.trim().toLowerCase();
  if (needle.length < 2) return -1;
  return leaves.findIndex((t) => t.toLowerCase().includes(needle));
}

export const ConvMarkdown = memo(function ConvMarkdown({
  text,
  ctx,
  hitKey,
}: {
  text: string;
  ctx: LinkCtx;
  hitKey: string;
}): ReactElement {
  const hl = useContext(ConvHighlightContext);
  // CVRICH1: re-render when the lazy math kit arrives; entryFor then rebuilds the entries that waited.
  const epoch = useSyncExternalStore(subscribeMath, mathEpoch, mathEpoch);
  const { head, rest } = useMemo(() => splitForCap(text), [text]);
  // A mounted answer keeps its entry: past the cache's size a find step would parse them all again.
  const entry = useMemo(() => entryFor(head), [head, epoch]);
  const waitsForMath = entry.epoch !== null && mathKit() === null;
  useEffect(() => {
    if (waitsForMath) ensureMath();
  }, [waitsForMath]);
  const first = firstLeafWith(entry.leaves, hl.query);
  const meta = useMemo<MdMeta>(() => ({ ctx, hitKey, first }), [ctx, hitKey, first]);
  return (
    <div className="kb-cvmd" data-testid="convmd">
      <MdMetaContext.Provider value={meta}>
        <ConvDirectiveContext.Provider value={meta}>{entry.element}</ConvDirectiveContext.Provider>
      </MdMetaContext.Provider>
      {rest ? (
        <>
          <p className="kb-cvmd__capnote" data-testid="convmd-capnote">
            {`Rendered the first ${MD_CAP_CHARS.toLocaleString("en-US")} characters as Markdown; the rest is plain text.`}
          </p>
          <pre className="kb-cvmd__rest">
            <ConvText text={rest} ctx={ctx} hitKey={hitKey} activeLead={first === -1} />
          </pre>
        </>
      ) : null}
    </div>
  );
});
