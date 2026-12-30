import { describe, expect, it, vi } from "vitest";
import { findUrls, linkAtCell, linkHint, linkSpansRows, linksAtRow, openExternal, openInApp, trimUrl, type RowSource } from "./links";

describe("findUrls and trimUrl", () => {
  it("finds http and https, not other schemes or a bare scheme", () => {
    const t = "see https://example.com/a?b=1#c and http://localhost:3000/x, ftp://no https:// nothing";
    expect(findUrls(t).map((m) => m.url)).toEqual(["https://example.com/a?b=1#c", "http://localhost:3000/x"]);
  });

  it("trims trailing sentence punctuation and an unbalanced closing bracket only", () => {
    expect(trimUrl("https://a.dev/x.")).toBe("https://a.dev/x");
    expect(trimUrl("https://a.dev/x,")).toBe("https://a.dev/x");
    expect(trimUrl("https://a.dev/x).")).toBe("https://a.dev/x");
    expect(trimUrl("https://a.dev/x?!")).toBe("https://a.dev/x");
    expect(trimUrl("https://a.dev/w_(b)")).toBe("https://a.dev/w_(b)");
    expect(trimUrl("https://a.dev/w_(b))")).toBe("https://a.dev/w_(b)");
  });

  it("offsets point at the trimmed url", () => {
    const [m] = findUrls("go (https://a.dev/p).");
    expect(m).toEqual({ start: 4, end: 4 + "https://a.dev/p".length, url: "https://a.dev/p" });
  });
});

function src(rows: Array<[string, boolean]>): RowSource {
  return { length: rows.length, row: (y) => (rows[y] ? { text: rows[y][0], wrapped: rows[y][1] } : null) };
}

describe("linksAtRow", () => {
  it("a link inside one row maps to 1-based cells on that row", () => {
    const l = linksAtRow(src([["x https://a.dev/p y", false]]), 0, 40);
    expect(l).toEqual([{ url: "https://a.dev/p", start: { x: 3, y: 1 }, end: { x: 17, y: 1 } }]);
  });

  it("joins wrapped rows: the same link is returned for either row, ending on the second", () => {
    const rows: Array<[string, boolean]> = [
      ["go https://exam", false],
      ["ple.com/path now", true],
    ];
    const a = linksAtRow(src(rows), 0, 15);
    const b = linksAtRow(src(rows), 1, 15);
    expect(a).toHaveLength(1);
    expect(b).toEqual(a);
    expect(a[0].url).toBe("https://example.com/path");
    expect(a[0].start).toEqual({ x: 4, y: 1 });
    expect(a[0].end).toEqual({ x: 12, y: 2 });
  });

  it("does not join across a row that is not a continuation", () => {
    const l = linksAtRow(src([["https://a.dev/ab", false], ["cd", false]]), 1, 30);
    expect(l).toEqual([]);
  });

  it("returns only links that touch the asked row", () => {
    const rows: Array<[string, boolean]> = [
      ["https://a.dev/1 aaaa", false],
      ["bbbbbbbbbbbbbbbbbbbb", false],
      ["https://b.dev/2", false],
    ];
    expect(linksAtRow(src(rows), 2, 20).map((x) => x.url)).toEqual(["https://b.dev/2"]);
    expect(linksAtRow(src(rows), 1, 20)).toEqual([]);
    expect(linksAtRow(src(rows), 9, 20)).toEqual([]);
  });
});

describe("openExternal", () => {
  it("opens http(s) in a new tab without opener or referrer, and refuses anything else", () => {
    const open = vi.fn();
    openExternal("https://a.dev/x", { open });
    expect(open).toHaveBeenCalledWith("https://a.dev/x", "_blank", "noopener,noreferrer");
    openExternal("javascript:alert(1)", { open });
    openExternal("file:///etc/passwd", { open });
    expect(open).toHaveBeenCalledTimes(1);
  });
});

describe("FUPHONELINKS linkAtCell", () => {
  const cols = 20;
  it("hits only a cell inside the url; the cells around it miss", () => {
    const s = src([["go https://a.dev/x ok", false]]);
    // "https://a.dev/x" starts at offset 3 (cell 4) and is 15 cells long (cells 4..18).
    expect(linkAtCell(s, 40, 4, 0)?.url).toBe("https://a.dev/x");
    expect(linkAtCell(s, 40, 18, 0)?.url).toBe("https://a.dev/x");
    expect(linkAtCell(s, 40, 3, 0)).toBeNull();
    expect(linkAtCell(s, 40, 19, 0)).toBeNull();
    expect(linkAtCell(s, 40, 1, 5)).toBeNull();
  });

  it("a url wrapped across rows resolves whole from a cell on either row", () => {
    const s = src([
      ["see https://example.", false],
      ["com/path done", true],
    ]);
    // Row 0 is a full 20-cell row; the url runs from cell 5 of row 0 to cell 8 of row 1.
    const a = linkAtCell(s, cols, 6, 0);
    const b = linkAtCell(s, cols, 3, 1);
    expect(a?.url).toBe("https://example.com/path");
    expect(b?.url).toBe("https://example.com/path");
    expect(a && linkSpansRows(a)).toBe(true);
    expect(linkAtCell(s, cols, 4, 0)).toBeNull();
    expect(linkAtCell(s, cols, 9, 1)).toBeNull();
  });

  it("a single-row link does not span rows", () => {
    const l = linkAtCell(src([["https://a.dev/x", false]]), 40, 2, 0)!;
    expect(linkSpansRows(l)).toBe(false);
  });
});

describe("FUPHONELINKS linkHint", () => {
  it("names the modifier of the platform", () => {
    expect(linkHint(false)).toBe("Ctrl+click to open");
    expect(linkHint(true)).toBe("Cmd+click to open");
  });

  it("with plain click on, says a click opens and the modifier also works", () => {
    expect(linkHint(false, true)).toBe("Click to open (Ctrl+click also works)");
    expect(linkHint(true, true)).toBe("Click to open (Cmd+click also works)");
  });
});

describe("TERMLINKS openInApp", () => {
  it("opens a site-relative path in a new tab with noopener,noreferrer", () => {
    const win = { open: vi.fn() };
    openInApp("/sessions/x", win);
    openInApp("/dispatch?session=x", win);
    expect(win.open).toHaveBeenCalledTimes(2);
    expect(win.open).toHaveBeenCalledWith("/sessions/x", "_blank", "noopener,noreferrer");
  });

  it("refuses anything else", () => {
    const win = { open: vi.fn() };
    for (const u of ["//evil", "https://x", "javascript:alert(1)", "sessions/x", ""]) openInApp(u, win);
    expect(win.open).not.toHaveBeenCalled();
  });
});

// Rows as omp 19.9.0 draws them at 120 columns. It breaks the address itself: no row is marked as wrapped.
describe("an address the program broke over rows", () => {
  const COLS = 120;
  const URL = "https://example.com/one-rather-long-address/with/many/parts/that/goes/over/the/end/of/the/row/because/it/is/longer/than/120/columns/ok";
  const BAR = "\u2502";
  const QUOTE = "\u258f";
  const plain = (...rows: string[]): RowSource => src(rows.map((r) => [r, false]));
  /** The address cut after `n` characters, the rows around it given by `lead`, `tail` and the indent of the rest. */
  const cut = (n: number): [string, string] => [URL.slice(0, n), URL.slice(n)];

  const cases: Array<[string, number, number, string[]]> = [
    ["a paragraph", 1, 1, [` ${cut(118)[0]}`, ` ${cut(118)[1]} end.`]],
    ["a list", 3, 3, [` - ${cut(116)[0]}`, `   ${cut(116)[1]}`]],
    ["a list, after a word", 3, 3, [`   ${cut(116)[0]}`, `   ${cut(116)[1]}`]],
    ["a numbered list", 4, 4, [` 1. ${cut(115)[0]}`, `    ${cut(115)[1]}`]],
    ["a nested list", 5, 5, [`   - ${cut(114)[0]}`, `     ${cut(114)[1]} tail`]],
    ["a quote", 3, 3, [` ${QUOTE} ${cut(116)[0]}`, ` ${QUOTE} ${cut(116)[1]} words`]],
    ["a code block", 0, 0, [cut(120)[0], `${cut(120)[1]} | head`]],
    ["a labelled link", 2, 1, [` (${cut(117)[0]}`, ` ${cut(117)[1]}) and more.`]],
    ["a table", 7, 7, [` ${BAR} x ${BAR} ${cut(110)[0]} ${BAR}`, ` ${BAR}   ${BAR} ${cut(110)[1].padEnd(110)} ${BAR}`]],
    ["the first cell of a table", 3, 3, [` ${BAR} ${cut(76)[0]} ${BAR} some words that wrap too            ${BAR}`, ` ${BAR} ${cut(76)[1].padEnd(76)} ${BAR} this other cell                     ${BAR}`]],
  ];

  it.each(cases)("%s: each row is the whole address, on its own cells", (_name, c1, c2, rows) => {
    const s = plain("before", ...rows, "after");
    const n = [...rows[0].slice(c1)].findIndex((ch) => ch === " ");
    const first = n < 0 ? rows[0].length - c1 : n;
    expect(linksAtRow(s, 1, COLS)).toEqual([{ url: URL, start: { x: c1 + 1, y: 2 }, end: { x: c1 + first, y: 2 }, broken: true }]);
    expect(linksAtRow(s, 2, COLS)).toEqual([{ url: URL, start: { x: c2 + 1, y: 3 }, end: { x: c2 + URL.length - first, y: 3 }, broken: true }]);
    // The indent, a quote's bar, a border and the text behind the address are no link.
    expect(linkAtCell(s, COLS, c2, 2)).toBeNull();
    expect(linkAtCell(s, COLS, c2 + URL.length - first + 1, 2)).toBeNull();
    expect(linkAtCell(s, COLS, c2 + 1, 2)?.url).toBe(URL);
    expect(linksAtRow(s, 0, COLS)).toEqual([]);
    expect(linksAtRow(s, 3, COLS)).toEqual([]);
  });

  it("goes on over three rows, and is the same address on each of them", () => {
    const long = `${URL}/${Array.from({ length: 26 }, (_, i) => `part${String(i).padStart(2, "0")}`).join("/")}`;
    const s = plain(` ${long.slice(0, 118)}`, ` ${long.slice(118, 236)}`, ` ${long.slice(236)} after.`);
    for (const y of [0, 1, 2]) expect(linksAtRow(s, y, COLS).map((l) => l.url), `row ${y}`).toEqual([long]);
    expect(linksAtRow(s, 2, COLS)[0].end).toEqual({ x: 1 + long.length - 236, y: 3 });
  });

  it("counts as an address over rows, so a phone shows it whole before it opens", () => {
    const [l] = linksAtRow(plain(...cases[0][3]), 0, COLS);
    expect(l.start.y).toBe(l.end.y);
    expect(linkSpansRows(l)).toBe(true);
  });

  it("the full stop behind it is not part of it, and a row that held only that is no link", () => {
    const u = `https://a.dev/${"x".repeat(105)}`;
    expect(u).toHaveLength(119);
    const s = plain(u, ").");
    expect(linksAtRow(s, 0, COLS)).toEqual([{ url: u, start: { x: 1, y: 1 }, end: { x: 119, y: 1 } }]);
    expect(linksAtRow(s, 1, COLS)).toEqual([]);
  });

  const full = `https://a.dev/${"x".repeat(104)}`; // 118 cells: from column 1 it leaves one free
  const same: Array<[string, string[]]> = [
    ["a short address at the end of a row, then text", [` see ${"w".repeat(98)} https://a.dev/x`, " more text"]],
    ["two short addresses under each other", [" https://a.dev/one", " https://a.dev/two"]],
    ["two long addresses under each other", [` ${full}`, ` ${full}`]],
    ["an address that ends well before the edge", [` ${full.slice(0, 110)}`, " more text"]],
    ["the next row starts at another column", [` ${full}`, "   more text"]],
    ["the next row is empty", [` ${full}`, "", " more text"]],
    ["the next row is a list", [` ${full}`, " - item"]],
    // A command prints an address that just fills the row, and the shell asks again.
    ...["$ ls", "$", "% ls", "\u276f", "\u279c  dir"].map((prompt): [string, string[]] => [`the next row is a prompt (${prompt})`, [`${full}x`, prompt]]),
    ["more text in the row behind it", [` ${full.slice(0, 108)} and`, " more text"]],
    ["the next row of a table", [` ${BAR} ${full.slice(0, 40)} ${BAR}`, ` \u251c${"\u2500".repeat(42)}\u2524`, ` ${BAR} ${"none".padEnd(40)} ${BAR}`]],
    ["the row below is no part of the cell", [` ${BAR} ${full.slice(0, 40)} ${BAR}`, `   more text`]],
  ];
  it.each(same)("not joined: %s", (_name, rows) => {
    const s = plain(...rows);
    rows.forEach((r, y) => expect(linksAtRow(s, y, COLS).map((l) => [l.url, l.broken]), `row ${y}`).toEqual(findUrls(r).map((m) => [m.url, undefined])));
  });

  it("stops at a row the terminal wrapped: that join is the terminal's", () => {
    const s = src([[full.padEnd(120, "y"), false], ["zz end", true]]);
    expect(linksAtRow(s, 1, COLS)).toEqual([{ url: `${full}yyzz`, start: { x: 1, y: 1 }, end: { x: 2, y: 2 } }]);
  });

  it("follows no more than twenty rows", () => {
    const rows = [`https://a.dev/${"x".repeat(106)}`, ...Array.from({ length: 30 }, () => "y".repeat(120))];
    const [l] = linksAtRow(plain(...rows), 0, COLS);
    expect(l.url).toHaveLength(20 * 120);
    expect(linksAtRow(plain(...rows), 19, COLS)).toHaveLength(1);
    expect(linksAtRow(plain(...rows), 20, COLS)).toEqual([]);
  });
});
