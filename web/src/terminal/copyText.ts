// COPYKEYS - what a copied selection of the terminal is worth as text. Pure.
//
// A full-screen agent stands its answer a few columns in, sometimes inside a frame, and the selection has all of it.
// Only what is there for the screen goes: the frame's bars, the margin that every line shares, the blanks behind a
// line. Lines are never joined and nothing else changes.

const BARS = "│┃║";
const LEFT_BAR = new RegExp(`^( *)[${BARS}] ?`);
const RIGHT_BAR = new RegExp(` ?[${BARS}] *$`);

const blank = (line: string): boolean => line.trim() === "";
const indent = (line: string): number => /^ */.exec(line)![0].length;

/**
 * The text of a selection whose first line starts in column `startCol` (from 0). One line comes back as it is.
 *
 * A frame counts only when every line that is not blank has its bar. ASCII `|` is none: it is Markdown and shell. The
 * first line of a selection that began behind the left bar cannot have one.
 */
export function cleanCopy(text: string, startCol: number): string {
  // xterm joins the lines with CR LF on Windows.
  const eol = text.includes("\r\n") ? "\r\n" : "\n";
  let lines = text.split(eol);
  if (lines.length < 2) return text;

  let firstCol = startCol;
  const barless = startCol > 0 && !blank(lines[0]) && !LEFT_BAR.test(lines[0]);
  const framed = lines.filter((l, i) => !blank(l) && !(i === 0 && barless));
  if (framed.length > 0 && framed.every((l) => LEFT_BAR.test(l))) {
    // The first line stands as many columns less far in as the others lose with their bar.
    if (barless) firstCol = Math.max(0, startCol - Math.max(...framed.map((l) => LEFT_BAR.exec(l)![0].length - indent(l))));
    lines = lines.map((l, i) => (i === 0 && barless ? l : l.replace(LEFT_BAR, "$1")));
  }
  const inside = lines.filter((l) => !blank(l));
  if (inside.length > 0 && inside.every((l) => RIGHT_BAR.test(l))) lines = lines.map((l) => l.replace(RIGHT_BAR, ""));

  let margin = Infinity;
  lines.forEach((l, i) => {
    if (!blank(l)) margin = Math.min(margin, indent(l) + (i === 0 ? firstCol : 0));
  });
  return lines.map((l) => l.slice(Math.min(margin, indent(l))).replace(/ +$/, "")).join(eol);
}
