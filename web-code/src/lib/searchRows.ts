// Per-lane row shaping for the Search-Everywhere box (W4.3) - pure
// derivations shared by `components/search/SearchSection.tsx` (rendering)
// and `lib/searchTargets.ts` (click/Enter resolution), so both read the
// SAME flattened row list rather than two independently-maintained loops.

import type { FileHit, TextFileResult, TextMatch } from "../api/types";
import { makeByteToUtf16Mapper } from "./decorations";
import { relativeTime } from "./format";

/// One navigable row in the text lane. `search::text::TextFileResult` is
/// one row per FILE with an array of matches (`search::text`'s own
/// "line-oriented, one SinkMatch per matching line" convention); the
/// omnibox/search page render one row PER MATCH (the box's own "path +
/// line + highlighted match line" row shape), so this flattens the
/// server's per-file grouping into the box's per-match row list. Order is
/// preserved: file order, then match order within each file (both already
/// server-ranked).
export interface TextRow {
  path: string;
  line_no: number;
  line: string;
  byte_range: [number, number];
}

export function flattenTextRows(results: TextFileResult[]): TextRow[] {
  const rows: TextRow[] = [];
  for (const file of results) {
    for (const m of file.matches) {
      rows.push({ path: file.path, line_no: m.line_no, line: m.line, byte_range: m.byte_range });
    }
  }
  return rows;
}

export interface HighlightedLine {
  before: string;
  match: string;
  after: string;
}

/// Split a text-lane match's `line` into pre-match/match/post-match slices
/// for highlighting. `byteRange` is UTF-8 BYTE offsets WITHIN `line`
/// (`grep_matcher`'s convention - see `TextMatch`'s doc in `api/types.ts`),
/// so this reuses the SAME byte->UTF-16 mapper `CodeView` uses for syntax
/// highlight spans (`lib/decorations.ts`) rather than assuming ASCII.
export function highlightMatch(line: string, byteRange: TextMatch["byte_range"]): HighlightedLine {
  const mapper = makeByteToUtf16Mapper(line);
  const from = mapper(byteRange[0]);
  const to = Math.min(mapper(byteRange[1]), line.length);
  if (to <= from) return { before: line, match: "", after: "" };
  return { before: line.slice(0, from), match: line.slice(from, to), after: line.slice(to) };
}

/// "opened 3 minutes ago" for a recents row, `null` for a match.
///
/// A recents hit (the empty query) has no `tier`, and its `score` IS the unix
/// MILLISECOND the file was last opened; a match has a tier, and its score is
/// a ranking number that means nothing to a reader. An older daemon sends no
/// tier for either, so the value must also look like a time.
export function openedCaption(hit: Pick<FileHit, "score" | "tier">, now: number = Date.now()): string | null {
  if (hit.tier !== undefined || !(hit.score > EARLIEST_OPEN_MS)) return null;
  return `opened ${relativeTime(Math.floor(hit.score / 1000), now)}`;
}

/// 2001-09-09, the first 13-digit millisecond: no ranking score gets there.
const EARLIEST_OPEN_MS = 1e12;

/// `SessionHit.started_at` is unix SECONDS (kb's own session-digest
/// convention). A plain `YYYY-MM-DD` - deterministic under the vitest
/// harness's pinned `TZ=UTC` (`vitest.config.ts`) and locale-independent,
/// unlike `toLocaleDateString()`.
export function formatSessionDate(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toISOString().slice(0, 10);
}
