import type { Anchor } from "../api/client";
import { isReaderUser } from "./canEditComment";

/// The stored `user` iff this comment or reply was typed through a shared
/// reader link. Its `author` says `you` all the same, so every text that
/// leaves for an agent or the clipboard must name it and quote it (the web
/// twin of kb-core `review.rs` `link_user`).
export function linkUser(row: { user?: string | null }): string | null {
  return row.user && isReaderUser(row.user) ? row.user : null;
}

/// Every line of `body` behind `prefix`, so that no line of it can start with
/// the markup an export uses for its own structure. A lone CR ends a line in
/// Markdown too.
export function quoteLines(body: string, prefix: string): string {
  return body
    .split(/\r\n?|\n/)
    .map((l) => prefix + l)
    .join("\n");
}

// Relative "Ns/Nm/Nh/Nd ago" label for a kb-comments/1 ISO timestamp.
// (History events use lib/time.ts — different shape: unix seconds + a
// calendar-style label.)
export function relTime(iso: string): string {
  const then = new Date(iso).getTime();
  const sec = Math.max(0, Math.floor((Date.now() - then) / 1000));
  if (sec < 60) return `${sec}s ago`;
  if (sec < 3600) return `${Math.floor(sec / 60)}m ago`;
  if (sec < 86400) return `${Math.floor(sec / 3600)}h ago`;
  return `${Math.floor(sec / 86400)}d ago`;
}

// Short human label for a comment's (or pending compose's) anchor, minus its
// own leading glyph — the bare "where" (file/chapter path/section id/quoted
// selection). W1.reader's citation template (lib/quote.ts) supplies its own
// "§" separator ("<title> § <label>"), so it composes this instead of
// `anchorLabel` — using `anchorLabel`'s section case there would double up
// ("Title § § sec-id").
export function anchorLocationLabel(c: { anchor: Anchor }): string {
  switch (c.anchor.kind) {
    case "file":
      return "file";
    case "chapter":
      return c.anchor.path.length > 28
        ? "…" + c.anchor.path.slice(-26)
        : c.anchor.path;
    case "section":
      return c.anchor.id.slice(0, 24);
    case "selection":
      return `“${c.anchor.snippet.slice(0, 22)}…”`;
  }
}

// Short human label for a comment's (or pending compose's) anchor.
export function anchorLabel(c: { anchor: Anchor }): string {
  return c.anchor.kind === "section"
    ? `§ ${anchorLocationLabel(c)}`
    : anchorLocationLabel(c);
}
