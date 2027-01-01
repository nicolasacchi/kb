// @vitest-environment jsdom
// RUN - the one command line a code block holds, the fence languages that are a shell, and the
// state the live row gives. Everything here is invented.

import { describe, expect, it } from "vitest";
import type { LiveState } from "../../api/generated/LiveState";
import { convRunState, isRefusedChar, isRunLang, RUN_MAX_CHARS, RUN_REFUSED_RANGES, runnableCommand } from "./ConvRun";

/**
 * The refused code points beyond the control characters, as inclusive ranges. This is a copy of the
 * list in `is_refused_char` (crates/kb-server/src/terminal/exec.rs) and of the table in its test
 * `invisible_and_direction_characters_are_refused`; the runner keeps a twin (kb-term,
 * `runner/exec.rs`). Change all of them together.
 */
const SERVER_REFUSED: ReadonlyArray<readonly [number, number]> = [
  [0x00a0, 0x00a0],
  [0x00ad, 0x00ad],
  [0x034f, 0x034f],
  [0x061c, 0x061c],
  [0x115f, 0x1160],
  [0x1680, 0x1680],
  [0x17b4, 0x17b5],
  [0x180b, 0x180f],
  [0x2000, 0x200f],
  [0x2028, 0x202f],
  [0x205f, 0x206f],
  [0x2800, 0x2800],
  [0x3000, 0x3000],
  [0x3164, 0x3164],
  [0xfe00, 0xfe0f],
  [0xfeff, 0xfeff],
  [0xffa0, 0xffa0],
  [0xfff0, 0xfffb],
  [0x1bca0, 0x1bca3],
  [0x1d173, 0x1d17a],
  [0xe0000, 0xe0fff],
];

const hex = (cp: number): string => `U+${cp.toString(16).toUpperCase().padStart(4, "0")}`;
const inServerList = (cp: number): boolean => SERVER_REFUSED.some(([first, last]) => cp >= first && cp <= last);

describe("runnableCommand", () => {
  it("a single line is the command, trimmed", () => {
    expect(runnableCommand("npm test")).toEqual({ ok: true, command: "npm test" });
    expect(runnableCommand("  npm test  \n")).toEqual({ ok: true, command: "npm test" });
    expect(runnableCommand("npm test\r\n")).toEqual({ ok: true, command: "npm test" });
  });

  it("strips one leading prompt marker, and only one", () => {
    expect(runnableCommand("$ npm test")).toEqual({ ok: true, command: "npm test" });
    expect(runnableCommand("% make check")).toEqual({ ok: true, command: "make check" });
    expect(runnableCommand("  $ ls -la")).toEqual({ ok: true, command: "ls -la" });
    expect(runnableCommand("$ $ echo hi")).toEqual({ ok: true, command: "$ echo hi" });
    // No space after the sign: it is part of the command.
    expect(runnableCommand("$TOOLS/bin/lint .")).toEqual({ ok: true, command: "$TOOLS/bin/lint ." });
  });

  it("drops blank lines and comment lines", () => {
    expect(runnableCommand("# build first\n\nmake all\n   # nothing after\n")).toEqual({ ok: true, command: "make all" });
    // A hash inside the line is the command's own.
    expect(runnableCommand("echo one # two")).toEqual({ ok: true, command: "echo one # two" });
  });

  it("joins a line that ends with a backslash to the next, as the shell does", () => {
    expect(runnableCommand("tool run \\\n  --quiet \\\n  demo")).toEqual({ ok: true, command: "tool run   --quiet   demo" });
    expect(runnableCommand("$ tool \\\nrun")).toEqual({ ok: true, command: "tool run" });
    // A dangling continuation on the last line has nothing to join.
    expect(runnableCommand("tool run \\")).toEqual({ ok: true, command: "tool run" });
  });

  it("an escaped backslash at the end of a line is not a continuation", () => {
    expect(runnableCommand("echo one\\\\\necho two")).toEqual({ ok: false, reason: "multiline" });
  });

  it("two commands, or a command with its output, are not one line", () => {
    expect(runnableCommand("cd app\nnpm test")).toEqual({ ok: false, reason: "multiline" });
    expect(runnableCommand("$ ls\nREADME.md\nsrc")).toEqual({ ok: false, reason: "multiline" });
    expect(runnableCommand("# two steps\nmake a\n\nmake b")).toEqual({ ok: false, reason: "multiline" });
  });

  it("nothing left is empty", () => {
    for (const code of ["", "\n\n", "   ", "# only a comment", "$ ", "# one\n# two"]) {
      expect(runnableCommand(code), JSON.stringify(code)).toEqual({ ok: false, reason: "empty" });
    }
  });

  it("is too long past the cap", () => {
    expect(runnableCommand("a".repeat(RUN_MAX_CHARS))).toEqual({ ok: true, command: "a".repeat(RUN_MAX_CHARS) });
    expect(runnableCommand("a".repeat(RUN_MAX_CHARS + 1))).toEqual({ ok: false, reason: "too-long" });
    expect(RUN_MAX_CHARS).toBe(2000);
  });

  it("refuses a control character other than tab, and marks that change how the line reads", () => {
    expect(runnableCommand("printf 'a\tb'")).toEqual({ ok: true, command: "printf 'a\tb'" });
    for (const code of ["echo a\u001b[31mb", "echo a\u0007", "echo a\rb", "echo a\u007fb", "echo a\u0085b", "echo \u202egnp.txt", "echo a\u2028b"]) {
      expect(runnableCommand(code), JSON.stringify(code)).toEqual({ ok: false, reason: "control" });
    }
  });

  const ONE_PER_RANGE: Array<[string, number]> = [
    ["the line separator", 0x2028],
    ["the paragraph separator", 0x2029],
    ["the left-to-right mark", 0x200e],
    ["the right-to-left mark", 0x200f],
    ["an embedding or override", 0x202d],
    ["an isolate", 0x2067],
    ["the Arabic letter mark", 0x061c],
    ["a zero-width space or joiner", 0x200c],
    ["the word joiner", 0x2060],
    ["a no-break space", 0x00a0],
    ["a soft hyphen", 0x00ad],
    ["a filler that looks like a space", 0x3164],
    ["a variation selector", 0xfe0f],
    ["a variation selector outside the BMP", 0xe0100],
    ["the byte order mark", 0xfeff],
    ["a tag character, outside the BMP", 0xe0041],
  ];

  it.each(ONE_PER_RANGE)("refuses %s inside the command", (_name, cp) => {
    expect(runnableCommand(`echo a${String.fromCodePoint(cp)}b`), hex(cp)).toEqual({ ok: false, reason: "control" });
  });

  it("refuses the same characters as the server: every code point of every range, and not their neighbours", () => {
    // The app's list is the server's, range for range.
    const sorted = (t: ReadonlyArray<readonly [number, number]>): string[] => t.map(([first, last]) => `${hex(first)}..${hex(last)}`).sort();
    expect(sorted(RUN_REFUSED_RANGES)).toEqual(sorted(SERVER_REFUSED));
    for (const [first, last] of SERVER_REFUSED) {
      for (let cp = first; cp <= last; cp += 1) {
        const c = String.fromCodePoint(cp);
        expect(runnableCommand(`l${c}s`), hex(cp)).toEqual({ ok: false, reason: "control" });
        // At either end it is refused or trimmed away: a command that is offered never holds it.
        for (const code of [`${c}ls`, `ls${c}`]) {
          const r = runnableCommand(code);
          if (r.ok) expect(r.command, hex(cp)).toBe("ls");
        }
      }
      // The code points next to a range are not refused, unless another range holds them.
      for (const cp of [first - 1, last + 1]) {
        // Below U+00A0 is a control character.
        if (inServerList(cp) || cp < 0xa0) continue;
        const code = `l${String.fromCodePoint(cp)}s`;
        expect(runnableCommand(code), hex(cp)).toEqual({ ok: true, command: code });
      }
    }
  });

  it("reads by code point: a visible character outside the BMP is not mistaken for a control", () => {
    // U+1F600 is two UTF-16 units and neither half is refused. The tag block is refused from its
    // first code point to its last, and the code points on either side of it are not.
    expect(runnableCommand("echo \u{1F600}")).toEqual({ ok: true, command: "echo \u{1F600}" });
    expect(runnableCommand("echo \u{DFFFF}")).toEqual({ ok: true, command: "echo \u{DFFFF}" });
    expect(runnableCommand("echo a\u{E0000}b")).toEqual({ ok: false, reason: "control" });
    expect(runnableCommand("echo a\u{E007F}b")).toEqual({ ok: false, reason: "control" });
    expect(runnableCommand("echo a\u{E1000}b")).toEqual({ ok: true, command: "echo a\u{E1000}b" });
  });

  it("knows every character of Unicode that is not drawn, and every space but the usual one", () => {
    const unseen = /[\p{Default_Ignorable_Code_Point}\p{Zs}\p{Zl}\p{Zp}\u2800\ufff9-\ufffb]/u;
    const missed: string[] = [];
    for (let cp = 0xa0; cp <= 0x10ffff; cp += 1) {
      if (cp >= 0xd800 && cp <= 0xdfff) continue;
      const ch = String.fromCodePoint(cp);
      if (unseen.test(ch) && !isRefusedChar(ch)) missed.push(hex(cp));
    }
    expect(missed).toEqual([]);
  });

  it("still refuses every control character except tab", () => {
    for (let cp = 0; cp < 0xa0; cp += 1) {
      const control = cp < 0x20 || cp >= 0x7f;
      // A line break splits the block before the check: it is never part of a command either.
      if (cp === 0x0a || cp === 0x0d) continue;
      const r = runnableCommand(`l${String.fromCodePoint(cp)}s`);
      if (cp === 0x09 || !control) expect(r.ok, hex(cp)).toBe(true);
      else expect(r, hex(cp)).toEqual({ ok: false, reason: "control" });
    }
  });
});

describe("isRunLang", () => {
  it("is the four shell names in any case, and nothing else", () => {
    for (const lang of ["sh", "shell", "bash", "zsh", "Bash", "ZSH", "Shell"]) expect(isRunLang(lang), lang).toBe(true);
    for (const lang of ["", "text", "python", "console", "fish", "shellscript", "bash2", "constructor"]) expect(isRunLang(lang), lang).toBe(false);
  });
});

describe("convRunState", () => {
  const row = (state: LiveState, blocked = false): { state: LiveState; blocked: boolean } => ({ state, blocked });

  it("is unknown without a verified binding or without a row", () => {
    expect(convRunState(undefined, true)).toBe("unknown");
    expect(convRunState(row("waiting"), false)).toBe("unknown");
  });

  it("is ready only while the agent waits for input", () => {
    expect(convRunState(row("waiting"), true)).toBe("ready");
    expect(convRunState(row("cold"), true)).toBe("ready");
  });

  it("is busy while the agent works and blocked while it waits for an answer", () => {
    expect(convRunState(row("working"), true)).toBe("busy");
    expect(convRunState(row("stalled"), true)).toBe("busy");
    expect(convRunState(row("working", true), true)).toBe("blocked");
    expect(convRunState(row("stalled", true), true)).toBe("blocked");
  });

  it("an ended session is unknown: its pane may hold a plain shell", () => {
    expect(convRunState(row("finished"), true)).toBe("unknown");
    expect(convRunState(row("presumed_ended"), true)).toBe("unknown");
  });
});
