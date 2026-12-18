// CVVIEW - one text run of the Conversation view: link segments to elements and
// `<mark>` highlights from the find context. React text nodes only: there is no
// raw-HTML prop anywhere in the view.

import { createContext, useCallback, useContext, useEffect, useRef, type MouseEvent, type PointerEvent, type ReactElement, type ReactNode } from "react";
import { useInRouterContext, useNavigate } from "react-router-dom";
import { LONG_PRESS_MS, LONG_PRESS_SLOP } from "@kb/ui/useLongPressLabel";
import { tryWriteClipboardText } from "../clipboard";
import { toast } from "../../lib/toast";
import { linkify, NO_CODE_READER, safeHref, type LinkCtx, type Segment } from "./convLinks";

export { safeHref };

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

function copyChip(seg: Segment, key: string): ReactElement {
  const label = seg.t === "commit" ? "Copy commit" : "Copy path";
  const reason = seg.why ?? (seg.t === "file" ? NO_CODE_READER : "");
  const why = reason ? `. ${reason}` : "";
  return (
    <button
      key={key}
      type="button"
      className="kb-convview__chip"
      data-kind={seg.t}
      title={`${seg.hint ? `${seg.hint} - ` : ""}${label}${why}`}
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

const COPY_HINT = "Alt+click or long press to copy";

/**
 * The open/copy gesture of a chip that has a destination: click or tap opens, a long press (touch)
 * or Alt+click (desktop) copies the source text and swallows the click that follows it.
 */
function useChipGesture(text: string): {
  handlers: {
    onPointerDown(e: PointerEvent): void;
    onPointerMove(e: PointerEvent): void;
    onPointerUp(): void;
    onPointerCancel(): void;
    onContextMenu(e: MouseEvent): void;
  };
  /** True when the click was a copy gesture (default prevented); false when it should open. */
  copyIfGesture(e: MouseEvent): boolean;
} {
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const origin = useRef<{ x: number; y: number } | null>(null);
  const fired = useRef(false);
  const cancel = useCallback((): void => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    origin.current = null;
  }, []);
  useEffect(() => cancel, [cancel]);
  const copy = useCallback((): void => {
    void copyTextOk(text).then((ok) => {
      if (ok) toast.ok("Copied");
    });
  }, [text]);
  return {
    handlers: {
      onPointerDown: (e) => {
        cancel();
        fired.current = false;
        // Touch and pen always arm the long press; a mouse only on the primary button, so a
        // right or middle press (a context menu, an autoscroll) never copies.
        if (e.pointerType !== "touch" && e.pointerType !== "pen" && e.button !== 0) return;
        origin.current = { x: e.clientX, y: e.clientY };
        timer.current = setTimeout(() => {
          timer.current = null;
          fired.current = true;
          copy();
        }, LONG_PRESS_MS);
      },
      onPointerMove: (e) => {
        const o = origin.current;
        if (o && Math.hypot(e.clientX - o.x, e.clientY - o.y) > LONG_PRESS_SLOP) cancel();
      },
      onPointerUp: cancel,
      onPointerCancel: cancel,
      onContextMenu: (e) => {
        if (fired.current) e.preventDefault();
      },
    },
    copyIfGesture: (e) => {
      if (fired.current) {
        fired.current = false;
        e.preventDefault();
        e.stopPropagation();
        return true;
      }
      if (e.altKey) {
        e.preventDefault();
        copy();
        return true;
      }
      return false;
    },
  };
}

const plainClick = (e: MouseEvent): boolean => e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey;

/** A file or commit chip with a code reader destination: a new-tab anchor. */
function OpenChip({ seg, href, children }: { seg: Segment; href: string; children: ReactNode }): ReactElement {
  const g = useChipGesture(seg.text);
  return (
    <a
      className="kb-convview__chip kb-convview__chip--go"
      data-kind={seg.t}
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      title={`${seg.hint ? `${seg.hint} - ` : ""}${seg.t === "commit" ? "Open commit in the code reader" : "Open in the code reader"}. ${COPY_HINT}`}
      onMouseDown={keepFocus}
      onClick={(e) => {
        g.copyIfGesture(e);
      }}
      {...g.handlers}
    >
      {children}
    </a>
  );
}

function GoAnchor({
  seg,
  go,
  children,
  onOpen,
}: {
  seg: Segment;
  go: string;
  children: ReactNode;
  onOpen?: (go: string) => void;
}): ReactElement {
  const g = useChipGesture(seg.text);
  return (
    <a
      className="kb-convview__chip kb-convview__chip--go"
      data-kind={seg.t}
      href={go}
      title={`${seg.hint ? `${seg.hint} - ` : ""}${COPY_HINT}`}
      onMouseDown={keepFocus}
      onClick={(e) => {
        if (g.copyIfGesture(e)) return;
        if (onOpen && plainClick(e)) {
          e.preventDefault();
          onOpen(go);
        }
      }}
      {...g.handlers}
    >
      {children}
    </a>
  );
}

function RoutedGoAnchor(props: { seg: Segment; go: string; children: ReactNode }): ReactElement {
  const navigate = useNavigate();
  return <GoAnchor {...props} onOpen={(go) => navigate(go)} />;
}

/** An in-app destination: a router push (Back returns) inside a router, else a plain anchor. */
function GoChip(props: { seg: Segment; go: string; children: ReactNode }): ReactElement {
  return useInRouterContext() ? <RoutedGoAnchor {...props} /> : <GoAnchor {...props} />;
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
        const label = (): ReactNode => highlight(seg.text, hl, hitKey, key, activeLead);
        if (seg.t === "file") {
          const fileHref = safeHref(seg.href);
          return fileHref ? (
            <OpenChip key={key} seg={seg} href={fileHref}>
              {label()}
            </OpenChip>
          ) : (
            copyChip(seg, key)
          );
        }
        if (seg.t === "commit") {
          const commitHref = safeHref(seg.href);
          return commitHref ? (
            <OpenChip key={key} seg={seg} href={commitHref}>
              {label()}
            </OpenChip>
          ) : (
            copyChip(seg, key)
          );
        }
        if ((seg.t === "dispatch" || seg.t === "session") && seg.go) {
          return (
            <GoChip key={key} seg={seg} go={seg.go}>
              {label()}
            </GoChip>
          );
        }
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
