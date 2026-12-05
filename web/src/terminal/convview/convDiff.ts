// CVLOOK - the one piece of "syntax colouring" the Conversation view has: unified-diff
// lines. No highlighter exists in the SPA bundle and none is added; text that does not
// look like a diff is never touched. Pure: no React.

export type DiffKind = "add" | "del" | "hunk" | "meta" | "ctx";

/** How many lines are classified at most; a longer text is shown uncoloured. */
export const DIFF_MAX_LINES = 5000;

/** Classify one line of a unified diff. */
export function diffKind(line: string): DiffKind {
  if (line.startsWith("@@")) return "hunk";
  if (line.startsWith("+++ ") || line.startsWith("--- ") || line.startsWith("diff ") || line.startsWith("index ")) return "meta";
  if (line.startsWith("+")) return "add";
  if (line.startsWith("-")) return "del";
  return "ctx";
}

/**
 * Does the text look like a unified diff? It needs a header (a `@@` hunk line, or both a
 * `--- ` and a `+++ ` line) AND at least one added or removed line, so a plain list that
 * happens to start with dashes is never coloured.
 */
export function looksLikeDiff(text: string): boolean {
  if (text.length < 8) return false;
  const lines = text.split("\n", DIFF_MAX_LINES + 1);
  if (lines.length > DIFF_MAX_LINES) return false;
  let hunk = false;
  let minus = false;
  let plus = false;
  let changes = 0;
  for (const l of lines) {
    const k = diffKind(l);
    if (k === "hunk") hunk = true;
    else if (k === "meta") {
      if (l.startsWith("--- ")) minus = true;
      else if (l.startsWith("+++ ")) plus = true;
    } else if (k === "add" || k === "del") changes += 1;
  }
  return (hunk || (minus && plus)) && changes > 0;
}

export interface ConvDiffLine {
  kind: DiffKind;
  text: string;
}

/** The text split into classified lines (the caller joins them back with "\n"). */
export function diffLines(text: string): ConvDiffLine[] {
  return text.split("\n").map((l) => ({ kind: diffKind(l), text: l }));
}
