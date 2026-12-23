// TERMUI — the last few lines of a pane's screen text, cleaned for a preview.
// Pure: no React, no DOM. The input is terminal bytes (untrusted): every
// control character is removed here, and the result is only ever rendered as a
// React text node.

// C0 and C1 controls plus DEL, except tab (expanded before this runs).
// eslint-disable-next-line no-control-regex
const CONTROL_RE = /[\u0000-\u0008\u000a-\u001f\u007f-\u009f]/g;

/** The first `maxCols` code points of `line` (a surrogate pair is never split). */
function clip(line: string, maxCols: number): string {
  // A string has at least as many UTF-16 units as code points.
  if (line.length <= maxCols) return line;
  let i = 0;
  for (let n = 0; n < maxCols && i < line.length; n += 1) {
    i += (line.codePointAt(i) ?? 0) > 0xffff ? 2 : 1;
  }
  return line.slice(0, i);
}

/**
 * The LAST `maxLines` lines of `text`, each clipped to `maxCols` code points.
 * Trailing blank lines are dropped and a run of three or more blank lines
 * becomes one, so the tail is spent on content rather than on an empty lower
 * half of the screen.
 */
export function screenTail(text: string, maxLines = 16, maxCols = 120): string[] {
  if (maxLines <= 0) return [];
  const out: string[] = [];
  let blanks = 0;
  for (const raw of text.split("\n")) {
    const line = raw.replace(/\t/g, "  ").replace(CONTROL_RE, "").trimEnd();
    if (line === "") {
      blanks += 1;
      continue;
    }
    // Blank lines are only emitted ahead of content, so trailing ones vanish.
    for (let k = blanks >= 3 ? 1 : blanks; k > 0; k -= 1) out.push("");
    blanks = 0;
    out.push(clip(line, maxCols));
  }
  return out.length > maxLines ? out.slice(out.length - maxLines) : out;
}
