// CVLOOK - Claude's answers as Markdown, in the terminal's own face and colours.
//
// SECURITY: the house posture of NoteMarkdown/CommentBody. No raw-HTML plugin and no
// inner-HTML sink: raw HTML in a transcript reaches the page as TEXT (react-markdown
// turns an html node into a text node), an image renders as its alt text and never loads, and
// every link goes through `safeHref` with `rel="noopener noreferrer"` and the shared tooltip.
//
// FIND: every text leaf of the document is wrapped, by a tiny AST pass, in a `conv-t` element
// that carries its document-order index. The leaf component renders the text through `ConvText`
// (link chips + `<mark>` highlights) with the item's `hitKey` (`${turn.id}:${i}`), exactly as a
// flat run was rendered before. Only the FIRST leaf holding the query carries `data-active`, so
// the one-active-mark-per-key behaviour is kept. The find index is over the raw Markdown text:
// a query spanning a Markdown boundary (`**a** b`) scrolls to the item but marks nothing.
//
// PERFORMANCE: the parsed element tree is cached per text (module LRU, 200 entries) and is
// independent of the link context and the find query (both reach the leaves through React
// context), so scrolling, find typing and context changes never re-parse. A Markdown render is
// capped at MD_CAP_CHARS; the rest of a longer answer shows as plain text with a note.

import {
  createContext,
  memo,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentPropsWithoutRef,
  type CSSProperties,
  type ElementType,
  type ReactElement,
  type ReactNode,
  type RefObject,
} from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { ConvDiff } from "./ConvDiff";
import { ConvHighlightContext, ConvMarked, ConvText, copyTextOk, keepFocus, LinkHost, linkTitle, safeHref } from "./ConvText";
import { looksLikeDiff } from "./convDiff";
import type { LinkCtx } from "./convLinks";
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

/** Wrap every text leaf (and every code block body) so the components can render it through ConvText. */
function leafPlugin(leaves: string[]) {
  return () => (tree: HNode) => {
    const walk = (node: HNode): void => {
      if (!node.children) return;
      const out: HNode[] = [];
      for (const c of node.children) {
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
  return done ? (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false" className="kb-cvmd__copyicon">
      <path d="M3 8.5l3.2 3.2L13 4.8" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  ) : (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false" className="kb-cvmd__copyicon">
      <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
      <path d="M10.5 3.5v-.5a1 1 0 0 0-1-1h-6a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
    </svg>
  );
}

function CodePanel({ node, children }: { node?: HNode; children?: ReactNode }): ReactElement {
  const code = textOf(node);
  const lang = String(node?.properties?.dataLang ?? "");
  const pre = useOverflowTab<HTMLPreElement>();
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
  return (
    <div className="kb-cvmd__codebox" data-testid="convmd-codebox">
      <div className="kb-cvmd__codehead">
        <span className="kb-cvmd__lang">{lang || "text"}</span>
        <span className="kb-cvmd__copywrap">
          <span className="kb-cvmd__copied" role="status" aria-live="polite" data-testid="convmd-copied">
            {copied ? "Copied" : ""}
          </span>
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
        </span>
      </div>
      <pre className="kb-cvmd__pre" ref={pre.ref} tabIndex={pre.tabIndex}>
        {children}
      </pre>
    </div>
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
  if (hit) {
    cache.delete(text);
    cache.set(text, hit);
    return hit;
  }
  parses += 1;
  const leaves: string[] = [];
  const element = Markdown({
    children: text,
    remarkPlugins: [remarkGfm],
    rehypePlugins: [leafPlugin(leaves)],
    components: COMPONENTS,
  });
  const entry = { element, leaves };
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
  const { head, rest } = useMemo(() => splitForCap(text), [text]);
  const entry = entryFor(head);
  const first = firstLeafWith(entry.leaves, hl.query);
  const meta = useMemo<MdMeta>(() => ({ ctx, hitKey, first }), [ctx, hitKey, first]);
  return (
    <div className="kb-cvmd" data-testid="convmd">
      <MdMetaContext.Provider value={meta}>{entry.element}</MdMetaContext.Provider>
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
