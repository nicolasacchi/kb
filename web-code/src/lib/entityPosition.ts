// Where a symbol is, in the terms the call-hierarchy and impact endpoints ask
// for: a line and a byte column that stands on the symbol's own name. Pure.

import { utf8LengthOf } from "./decorations";

/// Twins of the server's `hierarchy.rs` (`supports_hierarchy`,
/// `is_callable_kind`): it answers for these and refuses the rest, so asking
/// about anything else only costs a failed request.
const CALL_LANGS: ReadonlySet<string> = new Set(["rust", "typescript", "tsx", "python"]);
const CALLABLE_KINDS: ReadonlySet<string> = new Set([
  "fn",
  "method",
  "function",
  "def",
  "func",
  "constructor",
]);

export function canListCalls(lang: string | null | undefined, kind: string | null | undefined): boolean {
  return !!lang && !!kind && CALL_LANGS.has(lang) && CALLABLE_KINDS.has(kind);
}

/// Line `line` (1-based) of `content`, without its line end.
export function lineTextAt(content: string, line: number): string {
  let from = 0;
  for (let n = 1; n < line; n++) {
    const at = content.indexOf("\n", from);
    if (at === -1) return "";
    from = at + 1;
  }
  const to = content.indexOf("\n", from);
  return content.slice(from, to === -1 ? undefined : to).replace(/\r$/, "");
}

const WORD = /[\p{L}\p{N}_$]/u;

/// The byte column of `name` on its declaration line, or `colStart` (where the
/// declaration begins: `pub`, `async`, a decorator) when the name is not there.
export function nameColumn(lineText: string, name: string, colStart: number): number {
  if (!name) return colStart;
  for (let at = lineText.indexOf(name); at !== -1; at = lineText.indexOf(name, at + 1)) {
    const before = lineText[at - 1] ?? "";
    const after = lineText[at + name.length] ?? "";
    if (WORD.test(before) || WORD.test(after)) continue;
    const col = utf8LengthOf(lineText.slice(0, at));
    if (col >= colStart) return col;
  }
  return colStart;
}
