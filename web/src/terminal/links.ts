// FUTERMFULL — http/https links in the terminal buffer. Pure over narrow row
// sources so the regex, the trailing-punctuation trim and the wrapped-row join
// are unit-testable without xterm. A link spanning wrapped rows is joined; the
// wide-character case (a double-width cell before the URL on its row) is not
// compensated: the range would start one column early. A program that breaks
// a long address over rows by itself (omp does) is a second join: `brokenLinks`.

export interface LinkMatch {
  /** Offsets into the joined text, end exclusive. */
  start: number;
  end: number;
  url: string;
}

const URL_RE = /https?:\/\/[^\s<>"'`\u0000-\u001f]+/g;
const TRAILING = /[.,;:!?'"’”]$/;
const PAIRS: Record<string, string> = { ")": "(", "]": "[", "}": "{" };

function count(s: string, ch: string): number {
  let n = 0;
  for (const c of s) if (c === ch) n += 1;
  return n;
}

/** Trim sentence punctuation and an unbalanced closing bracket from a raw match. */
export function trimUrl(raw: string): string {
  let u = raw;
  for (;;) {
    if (TRAILING.test(u)) {
      u = u.slice(0, -1);
      continue;
    }
    const last = u[u.length - 1];
    const open = last === undefined ? undefined : PAIRS[last];
    if (open && count(u, last) > count(u, open)) {
      u = u.slice(0, -1);
      continue;
    }
    return u;
  }
}

export function findUrls(text: string): LinkMatch[] {
  const out: LinkMatch[] = [];
  for (const m of text.matchAll(URL_RE)) {
    const url = trimUrl(m[0]);
    // A bare scheme is not a link.
    if (!/^https?:\/\/[^/?#]+/.test(url)) continue;
    out.push({ start: m.index!, end: m.index! + url.length, url });
  }
  return out;
}

export interface BufRow {
  /** Full-width text (not right-trimmed) for a row that continues on the next one. */
  text: string;
  wrapped: boolean;
}

export interface RowSource {
  length: number;
  /** 0-based buffer line; `wrapped` = continues the previous row. */
  row(y: number): BufRow | null;
}

export interface LinkRange {
  url: string;
  /** 1-based inclusive cell positions, as xterm's ILink range. */
  start: { x: number; y: number };
  end: { x: number; y: number };
  /** The program broke the address over rows itself: `url` is all of it, the range is its piece on this row. */
  broken?: true;
}

/** A logical line (a row plus every soft-wrapped neighbour) joined, and where its offsets land. */
export interface LogicalLine {
  joined: string;
  /** Maps an offset into `joined` to a 1-based cell. */
  at: (off: number) => { x: number; y: number };
}

/** The soft-wrapped logical line around buffer line `y0` (0-based), or null off the buffer. */
export function logicalLine(src: RowSource, y0: number, cols: number): LogicalLine | null {
  if (y0 < 0 || y0 >= src.length) return null;
  let first = y0;
  while (first > 0 && src.row(first)?.wrapped) first -= 1;
  const rows: string[] = [];
  let y = first;
  for (;;) {
    const r = src.row(y);
    if (!r) break;
    rows.push(r.text);
    const next = y + 1 < src.length ? src.row(y + 1) : null;
    if (!next?.wrapped) break;
    y += 1;
  }
  // Every row but the last is a full row of `cols` cells.
  const joined = rows.map((t, i) => (i < rows.length - 1 ? t.padEnd(cols, " ").slice(0, cols) : t)).join("");
  const at = (off: number): { x: number; y: number } => ({ x: (off % cols) + 1, y: first + Math.floor(off / cols) + 1 });
  return { joined, at };
}

/** A broken address is followed over no more rows than this. */
const MAX_BROKEN_ROWS = 20;
/** Free cells a program leaves at the right edge, or before the right border of a table cell. */
const EDGE_CELLS = 2;
/** Box drawing, and the bar of a quote. */
const FRAME = /[\u2500-\u257f\u258f]/;
/** What may stand before the address on its first row: blanks and frame, then at most one list mark ("-", "3."). */
const LEAD = /(?:^|[\u2500-\u257f\u258f])[\s\u2500-\u257f\u258f]*(?:(?:[^\s\p{L}\p{N}]|\d{1,3}[.)])\s+)?$/u;
/** The first character of a row that is text. */
const TEXT = /[^\s\u2500-\u257f\u258f]/;
/** The cells of an address: what `URL_RE` takes, up to a border. */
const PIECE = /[^\s<>"'`\u0000-\u001f\u2500-\u257f\u258f]*/y;
/** The start of another address, or a list, heading or prompt mark that stands alone: no piece of the one above. */
const OTHER = /^(?:https?:\/\/|[-*+#>$%\u2022\u203a\u276f\u279c]+$)/;

function pieceAt(text: string, from: number): string {
  PIECE.lastIndex = from;
  return PIECE.exec(text)?.[0] ?? "";
}

/**
 * Whether text that ends before `end` (0-based) fills its row or its table cell: the column of the cell's right
 * border, -1 for the edge of the terminal, null when there is room left. Rows are trimmed on the right, so the
 * edge is the terminal's `cols`.
 */
function edgeAfter(text: string, end: number, cols: number): number | null {
  const gap = text.slice(end).search(/\S/);
  if (gap < 0) return cols - end <= EDGE_CELLS ? -1 : null;
  return gap <= EDGE_CELLS && FRAME.test(text[end + gap]) ? end + gap : null;
}

/** The addresses that start on row `first` and that the program broke there, one range per row. */
function brokenFrom(src: RowSource, first: number, cols: number): LinkRange[] {
  const text = src.row(first)?.text ?? "";
  const out: LinkRange[] = [];
  for (const m of text.matchAll(/https?:\/\//g)) {
    const at = m.index!;
    // omp writes a labelled link as "label (https://...)": the bracket starts the row, and the rest stands under it.
    const col = /[([{<]/.test(text[at - 1] ?? "") ? at - 1 : at;
    if (!LEAD.test(text.slice(0, col))) continue;
    let joined = pieceAt(text, at);
    const pieces = [{ y: first, x: at, cells: joined.length }];
    let edge = edgeAfter(text, at + joined.length, cols);
    for (let y = first + 1; edge !== null && y < src.length && pieces.length < MAX_BROKEN_ROWS; y += 1) {
      const next = src.row(y);
      // A row the terminal wrapped is `logicalLine`'s.
      if (!next || next.wrapped || next.text.search(TEXT) !== col) break;
      if (edge >= 0 && !FRAME.test(next.text[edge] ?? "")) break;
      const piece = pieceAt(next.text, col);
      if (piece === "" || OTHER.test(piece)) break;
      joined += piece;
      pieces.push({ y, x: col, cells: piece.length });
      edge = edgeAfter(next.text, col + piece.length, cols);
    }
    const url = trimUrl(joined);
    let left = url.length;
    const ranges: LinkRange[] = [];
    for (const p of pieces) {
      const cells = Math.min(p.cells, left);
      if (cells === 0) break;
      ranges.push({ url, start: { x: p.x + 1, y: p.y + 1 }, end: { x: p.x + cells, y: p.y + 1 }, broken: true });
      left -= cells;
    }
    // On one row it is an ordinary link.
    if (ranges.length > 1) out.push(...ranges);
  }
  return out;
}

/**
 * The pieces on buffer line `y0` of addresses that the program itself broke over rows, each with the whole
 * address. Such a break is a plain new line, often with an indent, a quote's bar or a table's borders: the buffer
 * does not mark it. What tells it: an address too long for its row starts the row (or its table cell), fills it to
 * the edge, and goes on in the next row at the column where it started.
 *
 * An address that just fills its row looks the same when the text below happens to start at its column: the first
 * word of that text is then joined to it by mistake. Nothing on the screen tells the two apart, so a broken address
 * is always shown whole before it opens (the tooltip here, the confirm row on a phone).
 */
export function brokenLinks(src: RowSource, y0: number, cols: number): LinkRange[] {
  if (y0 < 0 || y0 >= src.length) return [];
  const out: LinkRange[] = [];
  for (let first = Math.max(0, y0 - MAX_BROKEN_ROWS + 1); first <= y0; first += 1) {
    out.push(...brokenFrom(src, first, cols).filter((l) => l.start.y === y0 + 1));
  }
  return out;
}

/** Do two ranges share a cell (reading order, ends inclusive)? */
export function overlaps(a: Pick<LinkRange, "start" | "end">, b: Pick<LinkRange, "start" | "end">): boolean {
  const before = (p: LinkRange["start"], q: LinkRange["start"]): boolean => p.y < q.y || (p.y === q.y && p.x < q.x);
  return !before(a.end, b.start) && !before(b.end, a.start);
}

/**
 * Links that touch buffer line `y0` (0-based): the logical line (the row and
 * every wrapped continuation around it) is joined, scanned, and each match
 * mapped back to rows. A piece of a broken address stands for all of it.
 */
export function linksAtRow(src: RowSource, y0: number, cols: number): LinkRange[] {
  const ll = logicalLine(src, y0, cols);
  if (!ll) return [];
  const broken = brokenLinks(src, y0, cols);
  const out: LinkRange[] = [...broken];
  for (const m of findUrls(ll.joined)) {
    const s = ll.at(m.start);
    const e = ll.at(m.end - 1);
    const line = y0 + 1;
    if (line < s.y || line > e.y || broken.some((b) => overlaps(b, { start: s, end: e }))) continue;
    out.push({ url: m.url, start: s, end: e });
  }
  return out;
}

/** Open a clicked link: http(s) only, a new tab, no opener, no referrer. */
export function openExternal(url: string, win: { open: (u: string, target: string, features: string) => unknown }): void {
  if (!/^https?:\/\//i.test(url)) return;
  win.open(url, "_blank", "noopener,noreferrer");
}

/**
 * TERMLINKS — open an in-app path (a session page, the dispatch board) in a NEW tab: a router push
 * would abandon the live terminal stream on an accidental click. Site-relative paths only.
 */
export function openInApp(go: string, win: { open: (u: string, target: string, features: string) => unknown }): void {
  if (!/^\/(?!\/)/.test(go)) return;
  win.open(go, "_blank", "noopener,noreferrer");
}

/** Is the 1-based cell (x, y1) inside the range (reading order, end inclusive)? */
export function inRange(l: Pick<LinkRange, "start" | "end">, x: number, y1: number): boolean {
  if (y1 < l.start.y || y1 > l.end.y) return false;
  if (y1 === l.start.y && x < l.start.x) return false;
  if (y1 === l.end.y && x > l.end.x) return false;
  return true;
}

/**
 * FUPHONELINKS — the link under one cell: `x` is the 1-based column, `y0` the
 * 0-based buffer line. A URL wrapped across rows resolves whole from a cell on
 * any of its rows. Null when the cell is not part of a URL.
 */
export function linkAtCell(src: RowSource, cols: number, x: number, y0: number): LinkRange | null {
  for (const l of linksAtRow(src, y0, cols)) {
    if (inRange(l, x, y0 + 1)) return l;
  }
  return null;
}

/** A URL that continues on another row is confirmed before it opens on a phone. */
export function linkSpansRows(l: Pick<LinkRange, "start" | "end" | "broken">): boolean {
  return l.broken === true || l.start.y !== l.end.y;
}

/**
 * The desktop hover hint: how a link is opened. `plain` says a plain click opens too (no
 * application mouse reporting); omitted, the modifier-only text.
 */
export function linkHint(mac: boolean, plain = false): string {
  const mod = mac ? "Cmd" : "Ctrl";
  return plain ? `Click to open (${mod}+click also works)` : `${mod}+click to open`;
}

/** Apple platforms open with Cmd. */
export function isMacLike(nav: { platform?: string; userAgent?: string } | undefined): boolean {
  return /Mac|iPhone|iPad|iPod/i.test(nav?.platform || nav?.userAgent || "");
}
