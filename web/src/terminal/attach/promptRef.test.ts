// ATTACH - the exact text that is written on a prompt.

import { describe, expect, it } from "vitest";
import { atInputBox, cursorRowHasText, cursorTouchesText, planPastes, promptPastes, type CursorTerm, type RefFile } from "./promptRef";

const f = (path: string, kind?: string): RefFile => (kind === undefined ? { path } : { path, kind });

describe("promptPastes for an agent", () => {
  it.each(["claude", "omp"])("%s: one picture is its bare path", (h) => {
    expect(promptPastes(h, [f("/up/p.png", "image")], false)).toEqual(["/up/p.png "]);
  });

  it("two pictures are one paste of nothing but paths", () => {
    expect(promptPastes("omp", [f("/up/p.png", "image"), f("/up/q.jpg", "image")], false)).toEqual(["/up/p.png /up/q.jpg "]);
  });

  it("a picture and a text file are two pastes, the pictures first whatever the order", () => {
    expect(promptPastes("claude", [f("/up/n.txt", "text"), f("/up/p.png", "image")], false)).toEqual(["/up/p.png ", "@/up/n.txt "]);
  });

  it("a pdf is mentioned; any other file, and one whose kind is not said, is its bare path", () => {
    expect(promptPastes("claude", [f("/up/a.pdf", "pdf")], false)).toEqual(["@/up/a.pdf "]);
    expect(promptPastes("claude", [f("/up/a.zip", "opaque"), f("/up/b"), f("/up/n.txt", "text")], false)).toEqual(["/up/a.zip /up/b @/up/n.txt "]);
  });

  it("a path a shell would have to quote goes without @", () => {
    expect(promptPastes("claude", [f("/up/a b.txt", "text")], false)).toEqual(["/up/a b.txt "]);
  });

  it("text right before the cursor: a space in front, but never in front of the pictures", () => {
    expect(promptPastes("claude", [f("/up/n.txt", "text")], true)).toEqual([" @/up/n.txt "]);
    expect(promptPastes("claude", [f("/up/p.png", "image")], true)).toEqual(["/up/p.png "]);
    expect(promptPastes("claude", [f("/up/p.png", "image"), f("/up/n.txt", "text")], true)).toEqual(["/up/p.png ", "@/up/n.txt "]);
  });
});

describe("promptPastes for any other program", () => {
  it("one paste of paths as a shell reads them", () => {
    expect(promptPastes("bash", [f("/up/it's.png", "image"), f("/up/n.txt", "text")], false)).toEqual(["'/up/it'\\''s.png' /up/n.txt "]);
    expect(promptPastes("", [f("/up/n.txt", "text")], true)).toEqual([" /up/n.txt "]);
  });
});

describe("every paste", () => {
  const files = [f("/up/p.png", "image"), f("/up/n.txt", "text"), f("/up/a b.zip", "opaque"), f("/up/x\ny.txt", "text"), f("/up/x\u001by.png", "image")];
  it("ends with one space, has no line break and no control character", () => {
    for (const h of ["claude", "omp", "bash", ""]) {
      for (const touches of [false, true]) {
        for (const text of promptPastes(h, files, touches)) {
          expect(text, h).toMatch(/\S $/);
          // eslint-disable-next-line no-control-regex
          expect(text, h).not.toMatch(/[\u0000-\u001f\u007f-\u009f]/);
        }
      }
    }
  });

  it("names its files, and leaves out one whose path cannot be written", () => {
    expect(planPastes("claude", files, false).map((p) => p.files.map((x) => x.path))).toEqual([["/up/p.png"], ["/up/n.txt", "/up/a b.zip"]]);
    expect(promptPastes("claude", [f("/up/x\ny.txt", "text")], false)).toEqual([]);
    expect(promptPastes("claude", [], false)).toEqual([]);
  });
});

describe("cursorTouchesText", () => {
  /** A terminal whose cursor stands at column `x` of `row`; a wide character takes two cells. */
  const term = (row: string, x: number, wide: number[] = []): CursorTerm => ({
    buffer: {
      active: {
        baseY: 100,
        cursorY: 2,
        cursorX: x,
        getLine: (y) =>
          y !== 102 ? undefined : { getCell: (c) => (c >= row.length ? undefined : { getChars: () => (wide.includes(c) ? "" : row[c]), getWidth: () => (wide.includes(c) ? 0 : 1) }) },
      },
    },
  });

  it("true right after a character, also a wide one", () => {
    expect(cursorTouchesText(term("> hello", 7))).toBe(true);
    expect(cursorTouchesText(term("> \u65e5.", 4, [3]))).toBe(true);
  });

  it("false after a blank, a frame character, at column 0 and where nothing can be read", () => {
    expect(cursorTouchesText(term("> hello ", 8))).toBe(false);
    expect(cursorTouchesText(term("\u276f\u00a0", 2))).toBe(false);
    expect(cursorTouchesText(term("\u2502", 1))).toBe(false);
    expect(cursorTouchesText(term("hello", 0))).toBe(false);
    expect(cursorTouchesText(term("hi", 9))).toBe(false);
    expect(cursorTouchesText(null)).toBe(false);
  });

  it("cursorRowHasText: text anywhere before the cursor counts, a prompt sign, a frame and a hint behind the cursor do not", () => {
    for (const [row, x] of [["\u276f hello ", 8], ["\u2502 > hello ", 10], ["  half a line ", 14], ["! ls ", 5], ["\u276f a", 3]] as const) {
      expect(cursorRowHasText(term(row, x)), row).toBe(true);
    }
    for (const [row, x] of [["\u276f\u00a0Try something", 2], ["\u2502 ", 2], ["\u2502 > ", 4], ["! ", 2], ["   ", 3], ["hello", 0]] as const) {
      expect(cursorRowHasText(term(row, x)), row).toBe(false);
    }
    expect(cursorRowHasText(null)).toBe(false);
  });
});

describe("atInputBox", () => {
  const r = "\u2500".repeat(40);
  it.each([
    ["empty", `Working\n${r}\n\u276f\u00a0\n${r}\n  hint\n`],
    ["with a draft of two lines", `${r}\n\u276f one\n  two\n${r}\n`],
    ["with a title in its rule", `${"\u2500".repeat(36)} name \u2500\n\u276f \n${r}`],
    ["for a shell command", `${r}\n! ls\n${r}\n`],
  ])("the input box %s", (_what, screen) => {
    expect(atInputBox(screen)).toBe(true);
  });

  it.each([
    ["an empty screen", ""],
    ["one rule", `${r}\n\u276f 1. Yes\n  2. No\n`],
    ["a question with a rule in it", `${r}\n Which?\n\u276f 1. one\n${r}\n  3. Chat about this\n`],
    ["its marked option under that rule", `${r}\n Which?\n  1. one\n${r}\n\u276f 3. Chat about this\n`],
    ["a question under an old box", `${r}\n\u276f \n${r}\n text\n${r}\n Proceed?\n \u276f 1. Yes\n`],
    ["short dashes", "\u2500\u2500\u2500\n\u276f \n\u2500\u2500\u2500\n"],
  ])("not %s", (_what, screen) => {
    expect(atInputBox(screen)).toBe(false);
  });
});
