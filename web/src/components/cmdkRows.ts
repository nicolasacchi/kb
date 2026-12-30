// X2 — Cmd+K flat-cursor geometry. The palette concatenates every visible
// group into ONE keyboard cursor; centralising the offset math here (used by
// BOTH the ↑↓/Enter handler and the render) is what keeps the highlighted row
// and the Enter target from ever disagreeing as groups grow/shrink. Pure +
// unit-tested (cmdkRows.test.ts) so the arithmetic is verified without a DOM.

export type CmdkRowKind =
  | "recent"
  | "command"
  // "Go to corpus NAME" (lib/corpusGroups.ts corpusJumps).
  | "corpus"
  | "hit"
  | "note"
  | "memory"
  | "session"
  // OL S1 — the single "Search code for …" row (0 or 1), always last.
  | "code";

export type CmdkCounts = {
  recents: number;
  commands: number;
  // Optional so callers that predate the row stay valid.
  corpora?: number;
  hits: number;
  notes: number;
  memories: number;
  sessions: number;
  // OL S1 — 1 when the active kb has a `code_url` and a query is typed.
  // Optional so existing callers/tests that predate the row stay valid.
  code?: number;
};

// The fixed top-to-bottom order the palette renders groups in.
const ORDER: CmdkRowKind[] = [
  "recent",
  "command",
  "corpus",
  "hit",
  "note",
  "memory",
  "session",
  "code",
];

function countOf(kind: CmdkRowKind, c: CmdkCounts): number {
  switch (kind) {
    case "recent":
      return c.recents;
    case "command":
      return c.commands;
    case "corpus":
      return c.corpora ?? 0;
    case "hit":
      return c.hits;
    case "note":
      return c.notes;
    case "memory":
      return c.memories;
    case "session":
      return c.sessions;
    case "code":
      return c.code ?? 0;
  }
}

export function cmdkTotalRows(c: CmdkCounts): number {
  return ORDER.reduce((n, kind) => n + countOf(kind, c), 0);
}

// The flat index of the FIRST row of `kind` — the base offset a render adds its
// in-group index to.
export function cmdkRowBase(kind: CmdkRowKind, c: CmdkCounts): number {
  let base = 0;
  for (const k of ORDER) {
    if (k === kind) return base;
    base += countOf(k, c);
  }
  return base;
}

// Resolve a flat cursor to its group + in-group index, or null if out of range
// (empty groups are skipped, so the kind is always a non-empty group).
export function cmdkRowAt(
  cursor: number,
  c: CmdkCounts,
): { kind: CmdkRowKind; idx: number } | null {
  if (cursor < 0) return null;
  let base = 0;
  for (const k of ORDER) {
    const n = countOf(k, c);
    if (cursor < base + n) return { kind: k, idx: cursor - base };
    base += n;
  }
  return null;
}
