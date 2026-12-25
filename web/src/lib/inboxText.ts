// The words an inbox row is made of. Pure: no React, no DOM.

import { isReaderUser } from "./canEditComment";

/// The daemon sends this many characters of a comment and no more
/// (`EXCERPT_CHARS` in routes/inbox.rs), so a text this long was cut.
const EXCERPT_CHARS = 200;

/// A comment body on one line, without the marks of its Markdown. The rendered
/// text is one tap away, in the thread.
export function plainExcerpt(text: string): string {
  const flat = text
    .replace(/^\s*(```|~~~).*$/gm, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^\s{0,3}(#{1,6}|>)\s+/gm, "")
    .replace(/(\*\*|~~|`)/g, "")
    .replace(/\s+/g, " ")
    .trim();
  return Array.from(text).length >= EXCERPT_CHARS ? `${flat}…` : flat;
}

/// What the comment is about, from the scope name the daemon sends. A scope
/// this app does not know yet is shown as it came.
export function anchorWords(scope: string): string {
  switch (scope) {
    case "file":
      return "on the whole document";
    case "chapter":
      return "on a chapter";
    case "section":
      return "on a section";
    case "selection":
      return "on selected text";
    default:
      return scope;
  }
}

/// Who wrote it. A row typed through a shared reader link says "you" in its
/// role and is not the operator.
export function authorWord(row: { author: string; user?: string | null }): string {
  return row.user && isReaderUser(row.user) ? "reader link" : row.author;
}

/// The folder of a source path, "" for a file at the top.
export function folderOf(sourceRelative: string | null): string {
  if (!sourceRelative) return "";
  const cut = sourceRelative.lastIndexOf("/");
  return cut > 0 ? sourceRelative.slice(0, cut) : "";
}
