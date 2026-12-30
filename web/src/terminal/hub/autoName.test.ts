import { describe, expect, it } from "vitest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import {
  MAX_TITLE_CHARS,
  resolveTitle,
  stripTitleNoise,
  tidyTitle,
  type AutoNameEntry,
  type TitleInput,
} from "./autoName";

const CTX = { harness: "claude", project: "kb", cwd: "/home/dev/project/kb" };
const tidy = (raw: string, ctx = CTX): string | null => tidyTitle(raw, ctx);

const ASTERISK = "\u2733"; // the text-style asterisk Claude Code shows when idle
const BRAILLE = "\u2810"; // one frame of the braille spinner
const HOURGLASS = "\u23F3";
const WRENCH = "\u{1F527}";

describe("tidyTitle: status glyphs", () => {
  it("strips a leading spinner or status glyph and its spaces", () => {
    expect(tidy(`${ASTERISK} Fix login bug`)).toBe("Fix login bug");
    expect(tidy(`${BRAILLE} Fix login bug`)).toBe("Fix login bug");
    expect(tidy(`${HOURGLASS}  Waiting on tests`)).toBe("Waiting on tests");
    for (const g of ["\u273B", "\u273D", "\u2736", "\u2722", "\u00B7", "\u2022", "\u25CF", "\u25CB", "\u25D2", "\u28FF"]) {
      expect(tidy(`${g} Build the rail`)).toBe("Build the rail");
    }
  });

  it("strips a run of glyphs and the emoji variation selector after one", () => {
    expect(tidy(`\u25CF \u00B7 ${BRAILLE}${BRAILLE} Build`)).toBe("Build");
    expect(tidy(`${ASTERISK}\uFE0F Build`)).toBe("Build");
  });

  it("gives every frame of one animated title the same name", () => {
    const frames = [ASTERISK, BRAILLE, "\u2802", "\u2820", "\u00B7"].map((g) => tidy(`${g} Refactor: auth module`));
    expect(new Set(frames)).toEqual(new Set(["Refactor: auth module"]));
  });

  it("keeps a glyph that is not leading", () => {
    expect(tidy("Fix \u2022 login")).toBe("Fix \u2022 login");
    expect(tidy("3 \u00B7 4")).toBe("3 \u00B7 4");
  });

  it("keeps omp's card title (emoji, code, colon, text) as it is", () => {
    expect(tidy(`${WRENCH} KB-12: wire the rail`)).toBe(`${WRENCH} KB-12: wire the rail`);
    expect(tidy(`${HOURGLASS} KB-12: waiting on review`)).toBe(`${HOURGLASS} KB-12: waiting on review`);
    // Not a card: no code before the colon, so the hourglass is only a status glyph.
    expect(tidy(`${HOURGLASS} waiting: on review`)).toBe("waiting: on review");
  });
});

describe("tidyTitle: cleaning", () => {
  it("strips control, zero-width and bidi characters", () => {
    expect(tidy("Fix\u0007 it\u202E\u200B\u2066")).toBe("Fix it");
    expect(tidy("\u009bFix it\u0000")).toBe("Fix it");
  });

  it("collapses whitespace and line breaks to single spaces", () => {
    expect(tidy("  Fix \t the\n\nbug  ")).toBe("Fix the bug");
  });

  it("caps at 60 code points with a trailing ellipsis", () => {
    expect(tidy("x".repeat(MAX_TITLE_CHARS))).toBe("x".repeat(MAX_TITLE_CHARS));
    const long = tidy("x".repeat(80));
    expect(long).toBe(`${"x".repeat(MAX_TITLE_CHARS - 1)}\u2026`);
    const wide = tidy("a" + "\u{1F600}".repeat(80));
    expect(Array.from(wide ?? "").length).toBe(MAX_TITLE_CHARS);
    expect(wide?.endsWith("\u2026")).toBe(true);
    // 40 astral characters are 80 UTF-16 units but only 40 code points: not capped.
    expect(tidy("a" + "\u{1F600}".repeat(40))).toBe("a" + "\u{1F600}".repeat(40));
  });
});

describe("tidyTitle: rejections", () => {
  it("rejects an empty or invisible title", () => {
    for (const raw of ["", "   ", "\n", "\u200B\u202E", ASTERISK, `${BRAILLE} `, "\uFE0F"]) {
      expect(tidy(raw)).toBeNull();
    }
  });

  it("rejects the harness name and known program names, in any case", () => {
    for (const raw of ["claude", "Claude", "Claude Code", "codex", "omp", "opencode", "grok", "Terminal", "tmux", "bash", "zsh", "sh", "fish"]) {
      expect(tidy(raw)).toBeNull();
    }
    expect(tidy(`${ASTERISK} Claude Code`)).toBeNull();
    expect(tidy("Aider", { ...CTX, harness: "aider" })).toBeNull();
    expect(tidy("Aider")).toBe("Aider");
  });

  it("rejects a user@host echo, with or without a path", () => {
    for (const raw of ["dev@box", "dev@box:~/project/kb", "dev@box: /srv/app", "root@10.0.0.2:/"]) {
      expect(tidy(raw)).toBeNull();
    }
  });

  it("rejects the cwd, the project name and any bare path", () => {
    expect(tidy("/home/dev/project/kb")).toBeNull();
    expect(tidy("kb")).toBeNull();
    for (const raw of ["/", "/usr/local/bin", "~", "~/project/kb", "~dev/x"]) expect(tidy(raw)).toBeNull();
    const spaced = { harness: "claude", project: "my project", cwd: "/home/dev/my project/" };
    expect(tidy("/home/dev/my project/", spaced)).toBeNull();
    expect(tidy("/home/dev/my project", spaced)).toBeNull();
    expect(tidy("my project", spaced)).toBeNull();
  });

  it("keeps a real name that merely mentions a rejected word", () => {
    expect(tidy("claude is fixing the tests")).toBe("claude is fixing the tests");
    expect(tidy("mail dev@box about kb")).toBe("mail dev@box about kb");
    expect(tidy("kb release notes")).toBe("kb release notes");
  });
});

describe("stripTitleNoise", () => {
  it("is stable across spinner frames and keeps what tidyTitle would reject", () => {
    expect(stripTitleNoise(`${ASTERISK} Claude Code`)).toBe("Claude Code");
    expect(stripTitleNoise(`${BRAILLE} Claude Code`)).toBe("Claude Code");
    expect(stripTitleNoise(" dev@box:~ ")).toBe("dev@box:~");
  });
});

function live(o: Partial<LiveStatusRow> = {}): LiveStatusRow {
  return {
    session_id: "s",
    harness: "claude",
    holder: "agent",
    state: "waiting",
    source: "hook",
    confidence: "exact",
    since_unix: 500,
    since_secs: 10,
    resume: "r",
    blocked: false,
    ...o,
  } as LiveStatusRow;
}

const mem = (o: Partial<AutoNameEntry> = {}): AutoNameEntry => ({ name: "", source: "osc", at: 1, ...o });

/** Unix seconds of a wall-clock time on one day, in whatever time zone the test runs in. */
const at = (hour: number, minute: number): number => new Date(2026, 0, 5, hour, minute).getTime() / 1000;

function input(o: Partial<TitleInput> = {}): TitleInput {
  return {
    id: "t1",
    label: null,
    live: null,
    bound: true,
    sid: "s",
    paneDead: false,
    project: "kb",
    harness: "claude",
    cwd: "/home/dev/project/kb",
    started: at(14, 32),
    remembered: undefined,
    ...o,
  };
}

describe("resolveTitle ladder", () => {
  const everything = {
    live: live({ name: "refactor auth", name_source: "native", title: "kb title" }),
    remembered: mem({ name: "old name", source: "derived", osc: `${ASTERISK} Fix login` }),
  };

  it("1: the operator's label wins over everything", () => {
    expect(resolveTitle(input({ ...everything, label: "mine" }))).toEqual({ title: "mine", source: "label" });
  });

  it("the name a person gave the session comes before what the program calls it", () => {
    const named = live({ name: "Garden plan", name_source: "operator" });
    expect(resolveTitle(input({ ...everything, live: named }))).toEqual({ title: "Garden plan", source: "label" });
    expect(resolveTitle(input({ ...everything, live: named, label: "mine" })).title).toBe("mine");
  });

  it("an empty label is no label", () => {
    expect(resolveTitle(input({ ...everything, label: "" })).source).toBe("native");
  });

  it("2: the harness's native session name", () => {
    expect(resolveTitle(input(everything))).toEqual({ title: "refactor auth", source: "native" });
  });

  it("3: the program's terminal title beats a derived name", () => {
    const r = resolveTitle(
      input({ live: live({ name: "first prompt", name_source: "derived" }), remembered: everything.remembered }),
    );
    expect(r).toEqual({ title: "Fix login", source: "osc" });
  });

  it("4: the daemon's derived name, else the live title", () => {
    expect(resolveTitle(input({ live: live({ name: "first prompt", name_source: "derived", title: "kb title" }) }))).toEqual({
      title: "first prompt",
      source: "derived",
    });
    // A fallback-rung daemon name ("<project> · <id8>") is never used: the title is.
    expect(resolveTitle(input({ live: live({ name: "kb \u00B7 1234abcd", name_source: "fallback", title: "kb title" }) }))).toEqual({
      title: "kb title",
      source: "derived",
    });
    expect(resolveTitle(input({ live: live({ title: `${BRAILLE} Fix it` }) }))).toEqual({ title: "Fix it", source: "derived" });
  });

  it("5: the name this browser last saw", () => {
    expect(resolveTitle(input({ remembered: mem({ name: "old name", source: "native" }) }))).toEqual({
      title: "old name",
      source: "memory",
    });
  });

  it("an ended row with no bound session shows its remembered name, not a placeholder", () => {
    const r = resolveTitle(input({ bound: false, sid: null, paneDead: true, remembered: mem({ name: "old name", source: "derived" }) }));
    expect(r).toEqual({ title: "old name", source: "memory" });
  });

  it("6: the fallback is 'starting…' only for a live pane with no session", () => {
    expect(resolveTitle(input({ bound: false, sid: null }))).toEqual({ title: "starting\u2026", source: "fallback" });
    expect(resolveTitle(input({ bound: false, sid: null, paneDead: true }))).toEqual({ title: "kb, claude, 14:32", source: "fallback" });
    expect(resolveTitle(input({ bound: true }))).toEqual({ title: "kb, claude, 14:32", source: "fallback" });
  });
});

describe("resolveTitle: a row with no name of its own", () => {
  const ended = { bound: false, sid: null, paneDead: true };
  const title = (o: Partial<TitleInput>): string => resolveTitle(input({ ...ended, ...o })).title;

  it("is its project, its harness and when it started", () => {
    expect(title({ harness: "codex", started: at(14, 32) })).toBe("kb, codex, 14:32");
    expect(title({ harness: "codex", started: at(9, 5) })).toBe("kb, codex, 09:05");
  });

  it("two of one project differ by harness or by start time, ended or live", () => {
    expect(title({ harness: "codex" })).not.toBe(title({ harness: "omp" }));
    expect(title({ started: at(14, 32) })).not.toBe(title({ started: at(14, 40) }));
    const running = { bound: true, sid: "s", paneDead: false };
    expect(title({ ...running, started: at(14, 32) })).not.toBe(title({ ...running, started: at(14, 40) }));
  });

  it("leaves out a part that is not known", () => {
    expect(title({ started: 0 })).toBe("kb, claude");
    expect(title({ started: undefined })).toBe("kb, claude");
    expect(title({ harness: "", sid: "s", bound: true })).toBe("kb, 14:32");
  });

  it("keeps its name when the terminal ends", () => {
    expect(title({ bound: true, sid: "s", paneDead: false })).toBe(title({ bound: true, sid: "s", paneDead: true }));
  });
});

describe("resolveTitle: a row about which nothing is known", () => {
  const unknown = {
    id: "deadbeef",
    harness: "",
    cwd: "",
    started: 0,
    project: "Not answering",
    bound: false,
    sid: null,
    paneDead: true,
  };

  it("is titled by its terminal id, so its card does not repeat its heading", () => {
    expect(resolveTitle(input(unknown))).toEqual({ title: "deadbeef", source: "fallback" });
  });

  it("every higher rung still wins: a label, a remembered name", () => {
    expect(resolveTitle(input({ ...unknown, label: "mine" }))).toEqual({ title: "mine", source: "label" });
    const remembered = mem({ name: "Fix login", source: "derived", sid: "s-old" });
    expect(resolveTitle(input({ ...unknown, remembered }))).toEqual({ title: "Fix login", source: "memory" });
  });

  it("a known harness or a bound session makes the project the head of the fallback", () => {
    expect(resolveTitle(input({ ...unknown, harness: "codex" })).title).toBe("Not answering, codex");
    expect(resolveTitle(input({ ...unknown, bound: true, sid: "s" })).title).toBe("Not answering");
    // A live pane with no session is still "starting…", whatever its harness.
    expect(resolveTitle(input({ ...unknown, paneDead: false })).title).toBe("starting\u2026");
  });
});

describe("resolveTitle: a program title names one session", () => {
  const stamped = mem({ name: "Fix login", source: "osc", osc: `${ASTERISK} Fix login`, oscSid: "s" });

  it("applies while the terminal is bound to the session it was seen under", () => {
    const r = resolveTitle(input({ sid: "s", live: live({ title: "kb title" }), remembered: stamped }));
    expect(r).toEqual({ title: "Fix login", source: "osc" });
  });

  it("an unstamped title applies to whatever session is bound", () => {
    const r = resolveTitle(input({ sid: "another", live: live({ title: "kb title" }), remembered: mem({ osc: "Fix login" }) }));
    expect(r).toEqual({ title: "Fix login", source: "osc" });
  });

  it("does not outrank the new session's name once the terminal is bound to another session", () => {
    const r = resolveTitle(input({ sid: "s2", live: live({ title: "Review the diff" }), remembered: stamped }));
    expect(r).toEqual({ title: "Review the diff", source: "derived" });
  });

  it("an ended row that lost its session still shows the name it last resolved", () => {
    const r = resolveTitle(input({ bound: false, sid: null, paneDead: true, remembered: stamped }));
    expect(r).toEqual({ title: "Fix login", source: "memory" });
  });

  it("with nothing else to go on, another session's title alone does not name the row", () => {
    const only = mem({ osc: "Fix login", oscSid: "s" });
    expect(resolveTitle(input({ sid: "s2", remembered: only }))).toEqual({ title: "kb, claude, 14:32", source: "fallback" });
    expect(resolveTitle(input({ bound: false, sid: null, remembered: only }))).toEqual({
      title: "starting\u2026",
      source: "fallback",
    });
  });
});

describe("resolveTitle: a remembered name belongs to one session", () => {
  const kept = mem({ name: "Fix login", source: "derived", sid: "s" });

  it("an ended or unbound row keeps the name it had", () => {
    expect(resolveTitle(input({ bound: false, sid: null, paneDead: true, remembered: kept }))).toEqual({
      title: "Fix login",
      source: "memory",
    });
    expect(resolveTitle(input({ bound: false, sid: null, remembered: kept }))).toEqual({
      title: "Fix login",
      source: "memory",
    });
  });

  it("a row still bound to the same session shows it (the live row dropped out)", () => {
    expect(resolveTitle(input({ sid: "s", remembered: kept }))).toEqual({ title: "Fix login", source: "memory" });
    expect(resolveTitle(input({ sid: "s", paneDead: true, remembered: kept }))).toEqual({
      title: "Fix login",
      source: "memory",
    });
  });

  it("a row re-bound to another session does not show the old session's name", () => {
    expect(resolveTitle(input({ sid: "s2", remembered: kept }))).toEqual({ title: "kb, claude, 14:32", source: "fallback" });
    // Not even once that other session has ended in the same terminal.
    expect(resolveTitle(input({ sid: "s2", paneDead: true, remembered: kept }))).toEqual({
      title: "kb, claude, 14:32",
      source: "fallback",
    });
  });

  it("the new session's own name takes over as soon as there is one", () => {
    const r = resolveTitle(input({ sid: "s2", live: live({ title: "Review the diff" }), remembered: kept }));
    expect(r).toEqual({ title: "Review the diff", source: "derived" });
  });

  it("an entry with no session recorded applies to whatever is bound", () => {
    const older = mem({ name: "Fix login", source: "derived" });
    expect(resolveTitle(input({ sid: "s2", remembered: older }))).toEqual({ title: "Fix login", source: "memory" });
  });
});

describe("resolveTitle fall-through", () => {
  it("a useless native name falls to the program title", () => {
    const r = resolveTitle(
      input({ live: live({ name: "Claude Code", name_source: "native" }), remembered: mem({ osc: "Fix login" }) }),
    );
    expect(r).toEqual({ title: "Fix login", source: "osc" });
  });

  it("a useless native name with no program title falls to the live title", () => {
    const r = resolveTitle(input({ live: live({ name: "claude", name_source: "native", title: "kb title" }) }));
    expect(r).toEqual({ title: "kb title", source: "derived" });
  });

  it("a shell-echo program title falls to the derived name", () => {
    const r = resolveTitle(
      input({ live: live({ name: "first prompt", name_source: "derived" }), remembered: mem({ osc: "dev@box:~/project/kb" }) }),
    );
    expect(r).toEqual({ title: "first prompt", source: "derived" });
  });

  it("a derived name that only repeats the project falls to the remembered name", () => {
    const r = resolveTitle(
      input({ live: live({ name: "kb", name_source: "derived" }), remembered: mem({ name: "old name", source: "native" }) }),
    );
    expect(r).toEqual({ title: "old name", source: "memory" });
  });

  it("an entry that only holds a useless program title falls to the fallback", () => {
    const remembered = mem({ osc: "zsh" });
    expect(resolveTitle(input({ remembered }))).toEqual({ title: "kb, claude, 14:32", source: "fallback" });
    expect(resolveTitle(input({ remembered, bound: false, sid: null }))).toEqual({ title: "starting\u2026", source: "fallback" });
  });

  it("every rung useless at once still names the row", () => {
    const r = resolveTitle(
      input({
        live: live({ name: "/home/dev/project/kb", name_source: "native", title: "dev@box" }),
        remembered: mem({ osc: `${ASTERISK} Claude Code` }),
      }),
    );
    expect(r).toEqual({ title: "kb, claude, 14:32", source: "fallback" });
  });
});
