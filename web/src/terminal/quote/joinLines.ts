// QUOTE - lines of prose that the program broke at the edge of the grid, joined again. Pure.
//
// Both agents break long lines themselves, so xterm sees real lines. A break is taken for one of theirs only where
// the next word had no room, both lines are prose of one paragraph (the same indentation, or a list item's hanging
// one), and neither looks like code, a table or a frame. Any doubt leaves the lines as they are.

/** Columns at the right edge an agent may leave empty: its margin and a frame. */
const EDGE = 6;
const FENCE = /^\s*(?:```|~~~)/;
/** A line that starts something of its own. */
const START = /^(?:[-*+•●○✓✔☐☑⎿]\s|\d+[.)]\s|#{1,6}\s|>|\|)/;
const MARKER = /^\s*(?:[-*+•●○]|\d+[.)])\s+/;
const NO_PROSE = /[\u2500-\u257f]|\S {2,}\S|[{};\\]$|^\s*\|/;

const indent = (l: string): number => /^ */.exec(l)![0].length;

/**
 * `clean` is `cleanCopy(raw, startCol)`; `raw` says in which column each of its lines ends on a grid of `cols`.
 * A `cols` of 0 joins nothing. `startCol`: where the first line starts (from 0).
 */
export function joinBroken(raw: string, clean: string, cols: number, startCol: number): string {
  const from = raw.split(/\r?\n/);
  const to = clean.split(/\r?\n/);
  if (to.length < 2 || from.length !== to.length || !(cols > EDGE)) return clean;
  const at = (i: number): number => indent(from[i]) + (i === 0 ? startCol : 0);
  const end = (i: number): number => from[i].replace(/ *[│┃║]? *$/, "").length + (i === 0 ? startCol : 0);
  const out = [to[0]];
  let fenced = FENCE.test(to[0]);
  /** The column a further line of this paragraph starts in. */
  let hang = at(0) + (MARKER.exec(to[0].trimStart())?.[0].length ?? 0);
  // The selection began inside the first line: where its paragraph starts is not known.
  let loose = startCol > 0;
  for (let i = 1; i < to.length; i += 1) {
    const prev = to[i - 1];
    const next = to[i];
    const word = next.trimStart();
    const fence = FENCE.test(next);
    const joins =
      !fenced &&
      !fence &&
      prev.trim() !== "" &&
      word !== "" &&
      !START.test(word) &&
      !NO_PROSE.test(prev) &&
      !NO_PROSE.test(next) &&
      // A line longer than the grid was not broken at its edge: xterm or the program joined it already.
      end(i - 1) <= cols &&
      (at(i) === hang || (loose && at(i) <= hang)) &&
      end(i - 1) + 1 + word.split(" ", 1)[0].length > cols - EDGE;
    if (joins) {
      if (loose) hang = at(i);
      loose = false;
      // A row filled to its last column was broken inside a word.
      out[out.length - 1] += `${end(i - 1) >= cols ? "" : " "}${word}`;
      continue;
    }
    if (fence) fenced = !fenced;
    out.push(next);
    hang = at(i) + (MARKER.exec(word)?.[0].length ?? 0);
    loose = false;
  }
  return out.join("\n");
}
