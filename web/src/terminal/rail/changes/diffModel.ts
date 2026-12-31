// CHGDIFF — pure model for the Changes tab's diff body: line classing of a
// unified diff, the derived `+N -M` counts and the wording of every typed
// state. No React, no fetching. Counts are derived from the text, never
// supplied by the server.

import type { DiffState } from "./diffApi";

export type DiffLineKind = "add" | "del" | "hunk" | "meta" | "ctx";

export interface DiffRowModel {
  kind: DiffLineKind;
  text: string;
}

/**
 * Class every line of a unified diff. File headers (`diff --git`, `index`,
 * `---`, `+++`, mode lines) are `meta` ONLY before a hunk starts: inside a
 * hunk a line beginning with `+`/`-` is an addition/removal even when it
 * reads `--- x` (a removed `-- x` line). A new `diff --git` ends the hunk.
 */
export function classifyDiff(text: string): DiffRowModel[] {
  const raw = text.split("\n");
  if (raw.length > 0 && raw[raw.length - 1] === "") raw.pop();
  const out: DiffRowModel[] = [];
  let inHunk = false;
  for (const line of raw) {
    if (line.startsWith("diff --git ")) {
      inHunk = false;
      out.push({ kind: "meta", text: line });
    } else if (line.startsWith("@@")) {
      inHunk = true;
      out.push({ kind: "hunk", text: line });
    } else if (line.startsWith("\\")) {
      out.push({ kind: "meta", text: line });
    } else if (!inHunk) {
      out.push({ kind: "meta", text: line });
    } else if (line.startsWith("+")) {
      out.push({ kind: "add", text: line });
    } else if (line.startsWith("-")) {
      out.push({ kind: "del", text: line });
    } else {
      out.push({ kind: "ctx", text: line });
    }
  }
  return out;
}

/** A line with its numbers: in the text it is compared with, and in the file as it is now. */
export interface NumberedRow extends DiffRowModel {
  oldNo: number | null;
  newNo: number | null;
}

const HUNK = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/;

/** Number the lines of the hunks. Headers, notes and a hunk that says no numbers have none. */
export function numberRows(rows: readonly DiffRowModel[]): NumberedRow[] {
  let oldNo: number | null = null;
  let newNo: number | null = null;
  return rows.map((r) => {
    const none = { ...r, oldNo: null, newNo: null };
    if (r.kind === "hunk") {
      const m = HUNK.exec(r.text);
      oldNo = m === null ? null : Number(m[1]);
      newNo = m === null ? null : Number(m[2]);
      return none;
    }
    if (r.kind === "meta" || oldNo === null || newNo === null) return none;
    if (r.kind === "add") return { ...r, oldNo: null, newNo: newNo++ };
    if (r.kind === "del") return { ...r, oldNo: oldNo++, newNo: null };
    return { ...r, oldNo: oldNo++, newNo: newNo++ };
  });
}

/** The lines below the file header, which only repeats the name. A diff with no hunk is its header (a mode, an empty file). */
export function withoutHeader<T extends DiffRowModel>(rows: readonly T[]): readonly T[] {
  const first = rows.findIndex((r) => r.kind === "hunk");
  return first < 0 ? rows : rows.slice(first);
}

export interface DiffStats {
  added: number;
  removed: number;
}

export function diffStats(lines: readonly DiffRowModel[]): DiffStats {
  let added = 0;
  let removed = 0;
  for (const l of lines) {
    if (l.kind === "add") added++;
    else if (l.kind === "del") removed++;
  }
  return { added, removed };
}

export function statsText(s: DiffStats): string {
  return `+${s.added} -${s.removed}`;
}

export type CardKind = "empty" | "degraded" | "refused";

export interface StateWords {
  kind: CardKind;
  title: string;
  reason: string;
}

/** The designed wording of every non-`diff` state. */
export function stateWords(state: Exclude<DiffState, "diff">, bytes: number): StateWords {
  switch (state) {
    case "clean":
      return { kind: "empty", title: "No changes", reason: "This file matches HEAD in the working directory." };
    case "untracked":
      return {
        kind: "empty",
        title: "Untracked, no diff",
        reason: "Git does not track this file yet, so there is nothing to compare it with.",
      };
    case "binary":
      return { kind: "empty", title: "Binary file", reason: "Git reports a binary change; there is no text diff to show." };
    case "too-large":
      return {
        kind: "degraded",
        title: "Diff too large to show",
        reason: `The diff is over the display limit (${formatBytes(bytes)} or more). Open the file in kb-code or git to read it.`,
      };
    case "not-a-repo":
      return {
        kind: "empty",
        title: "Not a git repository",
        reason: "The terminal's working directory is not inside a git work tree this host can read.",
      };
    case "no-git":
      return { kind: "degraded", title: "git is not installed", reason: "The host runner could not find a git executable." };
    case "path-not-found":
      return { kind: "empty", title: "File not found", reason: "This path is neither tracked by git nor on disk any more." };
    case "no-base":
      return {
        kind: "empty",
        title: "Nothing to compare with",
        reason: "This repository has no main branch that this one started from.",
      };
    case "runner-too-old":
      return {
        kind: "degraded",
        title: "Update the host runner",
        reason: "The host runner predates per-file diffs. Update the host runner (kb-term) to see them here.",
      };
  }
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
}

/** How a failed request reads, by HTTP status. */
export function errorWords(status: number, detail: string, copy?: string): StateWords {
  switch (status) {
    case 403:
      return {
        kind: "refused",
        title: "Outside the working directory",
        reason: "Diffs are only available for files inside the terminal's launch directory.",
      };
    case 422:
      return { kind: "refused", title: "Not a regular file", reason: "Links and special files are not diffed." };
    case 503:
      return {
        kind: "degraded",
        title: "Terminal runner unavailable",
        reason: "The host runner did not answer. Try again in a moment.",
      };
    case 404:
      if (copy !== undefined) return { kind: "degraded", title: "This copy cannot be read now", reason: "The copy or the terminal is not there any more." };
      return { kind: "degraded", title: "Terminal not available", reason: "This terminal is gone or the terminal tier is off." };
    default:
      return { kind: "degraded", title: "Could not load the diff", reason: detail };
  }
}
