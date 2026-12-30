// TERMLINKS — dispatch act ids (`d-<digits>`) and full session UUIDs in the live terminal buffer.
// Pure (no React, no xterm). The grammar and the targets come from the Conversation view's
// resolvers; nothing here restates them. A URL always wins over a token inside it, also on the later rows of an
// address that the program broke.

import { DISPATCH_TOKEN, EMPTY_CTX, UUID_TOKEN, resolveDispatch, resolveSessionId, type LinkCtx } from "./convview/convLinks";
import { brokenLinks, findUrls, inRange, logicalLine, overlaps, type RowSource } from "./links";

export interface IdLinkCtx {
  dispatchEnabled: boolean;
  /** The terminal's VERIFIED session id (never the server's cwd guess); absent = unbound. */
  boundSid: string | undefined;
}

export interface IdTarget {
  text: string;
  /** A site-relative path, opened in a new tab. */
  go: string;
  hint: string;
  kind: "dispatch" | "session";
}

export interface IdRange {
  target: IdTarget;
  /** 1-based inclusive cell positions, as xterm's ILink range. */
  start: { x: number; y: number };
  end: { x: number; y: number };
}

export const DISPATCH_HINT = "Open dispatch board for this session in a new tab";
export const SESSION_HINT = "Open this session in a new tab";

function linkCtx(ctx: IdLinkCtx): LinkCtx {
  return { ...EMPTY_CTX, dispatch: { enabled: ctx.dispatchEnabled }, sid: ctx.boundSid || undefined };
}

/** The target of one whole token, or null (a lookalike, a gate that is off, the terminal's own session). */
export function idTargetFor(text: string, ctx: IdLinkCtx): IdTarget | null {
  const lc = linkCtx(ctx);
  const d = resolveDispatch(text, lc);
  if (d?.go) return { text, go: d.go, hint: DISPATCH_HINT, kind: "dispatch" };
  const s = resolveSessionId(text, lc);
  if (s?.go) return { text, go: s.go, hint: SESSION_HINT, kind: "session" };
  return null;
}

/** Id links that touch buffer line `y0` (0-based), over the same soft-wrapped join as URLs. */
export function idLinksAtRow(src: RowSource, y0: number, cols: number, ctx: IdLinkCtx): IdRange[] {
  const ll = logicalLine(src, y0, cols);
  if (!ll) return [];
  const urls = findUrls(ll.joined);
  const broken = brokenLinks(src, y0, cols);
  const out: IdRange[] = [];
  const line = y0 + 1;
  for (const re of [DISPATCH_TOKEN, UUID_TOKEN]) {
    for (const m of ll.joined.matchAll(re)) {
      const start = m.index!;
      const end = start + m[0].length;
      if (urls.some((u) => start < u.end && end > u.start)) continue;
      const target = idTargetFor(m[0], ctx);
      if (!target) continue;
      const s = ll.at(start);
      const e = ll.at(end - 1);
      if (line < s.y || line > e.y || broken.some((b) => overlaps(b, { start: s, end: e }))) continue;
      out.push({ target, start: s, end: e });
    }
  }
  return out.sort((a, b) => a.start.y - b.start.y || a.start.x - b.start.x);
}

/** The id link under one cell (`x` 1-based column, `y0` 0-based buffer line), or null. */
export function idLinkAtCell(src: RowSource, cols: number, x: number, y0: number, ctx: IdLinkCtx): IdRange | null {
  for (const l of idLinksAtRow(src, y0, cols, ctx)) {
    if (inRange(l, x, y0 + 1)) return l;
  }
  return null;
}
