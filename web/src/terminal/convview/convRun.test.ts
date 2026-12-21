// @vitest-environment jsdom
// RUN - the one command line a code block holds, the fence languages that are a shell, and the
// state the live row gives. Everything here is invented.

import { describe, expect, it } from "vitest";
import type { LiveState } from "../../api/generated/LiveState";
import { convRunState, isRunLang, RUN_MAX_CHARS, runnableCommand } from "./ConvRun";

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
