// CVVIEW - one text run of the Conversation view: link segments to elements and
// `<mark>` highlights from the find context. React text nodes only: there is no
// raw-HTML prop anywhere in the view.

import { createContext, useContext, type ReactElement, type ReactNode } from "react";
import { tryWriteClipboardText } from "../clipboard";
import { toast } from "../../lib/toast";
import { linkify, type LinkCtx, type Segment } from "./convLinks";

/** What CVFIND highlights: the query, and the key of the one active hit. */
export interface ConvHighlight {
  query: string;
  activeKey: string | null;
}

export const NO_HIGHLIGHT: ConvHighlight = { query: "", activeKey: null };
export const ConvHighlightContext = createContext<ConvHighlight>(NO_HIGHLIGHT);

export const LINK_TOOLTIP = "Links resolve for files this session read or edited";

/** Controls never take focus from the terminal: the mousedown default is what moves it. */
export const keepFocus = (e: { preventDefault(): void }): void => e.preventDefault();

/** Only these hrefs are ever rendered as a link. */
export function safeHref(href: string | undefined): string | null {
  if (!href) return null;
  return /^https?:\/\//i.test(href) || /^\/(?!\/)/.test(href) ? href : null;
}

/** The host of an absolute http(s) href, else null (a site-relative link has no host to show). */
export function hrefHost(href: string): string | null {
  if (!/^https?:\/\//i.test(href)) return null;
  try {
    return new URL(href).host || null;
  } catch {
    return null;
  }
}

const bare = (s: string): string => s.trim().replace(/^https?:\/\//i, "").replace(/\/+$/, "").toLowerCase();

/**
 * CVLOOK2: where a link really goes, shown when its label does not say so. The host of an
 * absolute http(s) href, or null when the label already is the URL or its host (or the href has
 * no host), so text echoed from a web page cannot disguise its target.
 */
export function linkHostSuffix(href: string, label: string): string | null {
  const host = hrefHost(href);
  if (!host) return null;
  const l = bare(label);
  if (l === bare(href) || l === host.toLowerCase()) return null;
  return host;
}

/** The dim ` (host)` after a link label; nothing when the label already names the target. */
export function LinkHost({ href, label }: { href: string; label: string }): ReactElement | null {
  const host = linkHostSuffix(href, label);
  return host ? <span className="kb-convview__linkhost">{` (${host})`}</span> : null;
}

/** An anchor's title: the real href; a session-file link keeps its hint and the tooltip sentence and adds the href. */
export function linkTitle(href: string, hint?: string): string {
  return hint ? `${hint} - ${LINK_TOOLTIP} (${href})` : href;
}

function highlight(
  text: string,
  hl: ConvHighlight,
  hitKey: string | undefined,
  base: string,
  lead: boolean,
): ReactNode {
  const q = hl.query.trim();
  if (q.length < 2 || text === "") return text;
  const lower = text.toLowerCase();
  const needle = q.toLowerCase();
  const out: ReactNode[] = [];
  let at = 0;
  let n = 0;
  for (let i = lower.indexOf(needle); i !== -1; i = lower.indexOf(needle, at)) {
    if (i > at) out.push(text.slice(at, i));
    const active = lead && hl.activeKey !== null && hl.activeKey === hitKey && n === 0;
    out.push(
      <mark key={`${base}-m${n}`} className="kb-convview__mark" data-active={active ? "true" : undefined}>
        {text.slice(i, i + needle.length)}
      </mark>,
    );
    n += 1;
    at = i + needle.length;
  }
  if (n === 0) return text;
  if (at < text.length) out.push(text.slice(at));
  return out;
}

function copyChip(seg: Segment, label: string, key: string): ReactElement {
  return (
    <button
      key={key}
      type="button"
      className="kb-convview__chip"
      data-kind={seg.t}
      title={`${seg.hint ? `${seg.hint} - ` : ""}${label}`}
      onMouseDown={keepFocus}
      onClick={() => {
        void tryWriteClipboardText(seg.text).then((ok) => {
          if (!ok) toast.err("Could not copy to the clipboard");
        });
      }}
    >
      {seg.text}
    </button>
  );
}

/** One run of text with its links and highlights. `hitKey` names the run for the find context. */
export function ConvText({
  text,
  ctx,
  hitKey,
  activeLead = true,
}: {
  text: string;
  ctx: LinkCtx;
  hitKey?: string;
  /** CVLOOK: false when an earlier leaf of the same item already carries the active mark. */
  activeLead?: boolean;
}): ReactElement {
  const hl = useContext(ConvHighlightContext);
  const segs = linkify(text, ctx);
  return (
    <>
      {segs.map((seg, i) => {
        const key = `${hitKey ?? "t"}-${i}`;
        if (seg.t === "text") return <span key={key}>{highlight(seg.text, hl, hitKey, key, activeLead)}</span>;
        if (seg.t === "file") return copyChip(seg, "Copy path", key);
        if (seg.t === "commit") return copyChip(seg, "Copy commit", key);
        const href = safeHref(seg.href);
        if (!href) return <span key={key}>{highlight(seg.text, hl, hitKey, key, activeLead)}</span>;
        return (
          <a
            key={key}
            className="kb-convview__link"
            data-kind={seg.t}
            href={href}
            target="_blank"
            rel="noopener noreferrer"
            title={linkTitle(href, seg.hint)}
            onMouseDown={keepFocus}
          >
            {highlight(seg.text, hl, hitKey, key, activeLead)}
            <LinkHost href={href} label={seg.text} />
          </a>
        );
      })}
    </>
  );
}

/** CVLOOK: highlight-only text (no link chips): inside a link label and inside code blocks. */
export function ConvMarked({
  text,
  hitKey,
  activeLead = true,
}: {
  text: string;
  hitKey?: string;
  activeLead?: boolean;
}): ReactElement {
  const hl = useContext(ConvHighlightContext);
  return <>{highlight(text, hl, hitKey, hitKey ?? "t", activeLead)}</>;
}

/** Copy text and say so when the clipboard refuses; resolves true when it was copied. */
export function copyTextOk(text: string): Promise<boolean> {
  return tryWriteClipboardText(text).then((ok) => {
    if (!ok) toast.err("Could not copy to the clipboard");
    return ok;
  });
}

/** Copy text and say so when the clipboard refuses. */
export function copyText(text: string): void {
  void copyTextOk(text);
}
