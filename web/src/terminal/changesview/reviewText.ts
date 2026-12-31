// The message the comments of a review become: plain text an agent can work through, with the path, the line and a
// short quote of what each comment is about. A comment in another copy than the terminal's own folder stands under the
// name of that folder, or the agent would change the file of the same name in its own. Nothing else is in it. Pure.

import type { ReviewComment } from "./reviewStore";

export const OPENING = "Please look at these points in the changes:";
/** So many of the lines are quoted: enough to find the place, whatever the numbers are by then. */
export const QUOTE_LINES = 3;
const LINE_CHARS = 200;

const OWN_FOLDER = "In the folder this session started in:";

const folderOf = (c: ReviewComment): string => c.copy?.folder ?? "";
const byPlace = (a: ReviewComment, b: ReviewComment): number => {
  if (folderOf(a) !== folderOf(b)) return folderOf(a) < folderOf(b) ? -1 : 1;
  return a.path === b.path ? (a.at?.from ?? 0) - (b.at?.from ?? 0) : a.path < b.path ? -1 : 1;
};

/** The comments that are finished, in the order of the message. */
export function finished(comments: readonly ReviewComment[]): ReviewComment[] {
  return comments.filter((c) => c.text !== "").sort(byPlace);
}

/** `path:12-14`, with a word when the numbers are not those of the file as it is now. */
export function placeOf(c: Pick<ReviewComment, "path" | "at" | "changed">): string {
  if (c.at === null) return `${c.path} (the whole file)`;
  const { from, to, side } = c.at;
  const lines = from === to ? String(from) : `${from}-${to}`;
  const notes = [...(side === "old" ? ["removed"] : []), ...(c.changed === true ? ["changed since"] : [])];
  return `${c.path}:${lines}${notes.length === 0 ? "" : ` (${notes.join(", ")})`}`;
}

/** The quoted lines as a code block. A range over old and new lines keeps its signs: without them it reads as one text. */
function quoteOf(c: ReviewComment): string[] {
  if (c.at === null || c.at.quote.length === 0) return [];
  const signs = c.at.side === "both";
  const lines = c.at.quote.slice(0, QUOTE_LINES).map((q) => {
    const line = (signs ? q : q.slice(1)).replace(/\r$/, "");
    return line.length > LINE_CHARS ? `${line.slice(0, LINE_CHARS)}\u2026` : line;
  });
  // A line with a fence in it needs a longer one around it.
  const longest = Math.max(0, ...lines.flatMap((l) => [...l.matchAll(/`+/g)].map((m) => m[0].length)));
  const fence = "`".repeat(Math.max(3, longest + 1));
  return [fence, ...lines, fence];
}

/** The message for these comments; "" when none is finished. */
export function reviewText(comments: readonly ReviewComment[]): string {
  const points = finished(comments);
  if (points.length === 0) return "";
  const named = points.some((c) => c.copy !== undefined);
  return [
    OPENING,
    ...points.flatMap((c, i) => [
      // The folder once, before its first point.
      ...(named && (i === 0 || folderOf(points[i - 1]!) !== folderOf(c)) ? [c.copy === undefined ? OWN_FOLDER : `In the folder ${c.copy.folder}:`] : []),
      [`${i + 1}. ${placeOf(c)}`, ...quoteOf(c), c.text].join("\n"),
    ]),
  ].join("\n\n");
}
