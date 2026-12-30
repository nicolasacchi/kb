// @vitest-environment jsdom
// OMP-CONV - the one capability table, and the strings that moved onto it.

import { describe, expect, it } from "vitest";
import { CAPABILITIES, OMP_GAPS, agentName, agentOnAltScreen, expandInApproval, findScreenNote, harnessCaps, isPlainCommand, keepsPictures, pictureMaxBytes, readScreenNote, takesWhileWorking, unblocksLate } from "./harnessCaps";
import { BLOCKED_FOOTER, blockedFooter } from "./convview/convState";

describe("harnessCaps", () => {
  it("claude: a conversation and the background guard", () => {
    expect(harnessCaps("claude")).toEqual({ conversation: true, backgroundGuard: true, expandKey: true, bangShell: true, readsRefs: true });
  });
  it("omp: a conversation, no background guard", () => {
    expect(harnessCaps("omp")).toEqual({ conversation: true, backgroundGuard: false, expandKey: true, bangShell: true, readsRefs: true });
  });
  it.each(["codex", "grok", "opencode", "unknown", "", "constructor", "toString"])("%j has no capability", (h) => {
    expect(harnessCaps(h)).toEqual({ conversation: false, backgroundGuard: false, expandKey: false, bangShell: false, readsRefs: false });
  });
});

describe("harnessCaps renderer (FSR2)", () => {
  it("a fullscreen Claude offers no Conversation view; the guard stays", () => {
    expect(harnessCaps("claude", "fullscreen")).toEqual({ conversation: false, backgroundGuard: true, expandKey: true, bangShell: true, readsRefs: true });
  });
  it("classic and absent are the unchanged row", () => {
    expect(harnessCaps("claude", "classic")).toEqual(harnessCaps("claude"));
    expect(harnessCaps("claude", undefined)).toEqual({ conversation: true, backgroundGuard: true, expandKey: true, bangShell: true, readsRefs: true });
  });
  it("a fullscreen omp keeps the Conversation view: its prompt stays at the bottom of the screen", () => {
    expect(harnessCaps("omp", "fullscreen")).toEqual(harnessCaps("omp"));
  });
  it("another harness gains no capability from a renderer", () => {
    expect(harnessCaps("codex", "fullscreen")).toEqual({ conversation: false, backgroundGuard: false, expandKey: false, bangShell: false, readsRefs: false });
  });
  it("only a fullscreen omp is the agent itself on the alternate screen", () => {
    expect(agentOnAltScreen("omp", "fullscreen")).toBe(true);
    // An omp that was not launched full screen is there for a picker, a pager or an editor.
    expect(agentOnAltScreen("omp")).toBe(false);
    expect(agentOnAltScreen("claude", "fullscreen")).toBe(false);
    expect(agentOnAltScreen("codex", "fullscreen")).toBe(false);
  });
  it("Find and Read point to the Conversation only where there is one", () => {
    expect(findScreenNote("omp")).toBe("Find sees only this screen: omp scrolls its own history. Open the Conversation to search all of it.");
    expect(findScreenNote("claude")).toBe("Find sees only this screen: Claude scrolls its own history.");
    expect(readScreenNote("omp")).toBe("Read has no history here: omp scrolls its own. Open the Conversation to read it all.");
    expect(readScreenNote("claude")).toBe("Read has no history here: Claude scrolls its own.");
  });
});

it("only omp keeps the pictures of a conversation where they can be read by their hash", () => {
  expect(["omp", "claude", "codex", "", "constructor"].filter(keepsPictures)).toEqual(["omp"]);
});

it("a limit on the size of a picture is known of omp alone", () => {
  expect(pictureMaxBytes("omp")).toBe(20 * 1024 * 1024);
  for (const h of ["claude", "codex", "", "constructor"]) expect(pictureMaxBytes(h), h).toBeNull();
});

it("only Claude's report that it is blocked is checked against its screen", () => {
  expect(["omp", "claude", "codex", "", "constructor"].filter(unblocksLate)).toEqual(["claude"]);
});

describe("harnessCaps readsRefs (ATTACH)", () => {
  it("claude and omp read a file from its path on the prompt; nobody says it of the others", () => {
    for (const h of ["claude", "omp"]) expect(harnessCaps(h).readsRefs, h).toBe(true);
    for (const h of ["codex", "bash", "", "constructor"]) expect(harnessCaps(h).readsRefs, h).toBe(false);
  });
});

describe("harnessCaps bangShell (RUN)", () => {
  it("claude and omp run a `!` line as a shell command, in either renderer; no other harness does", () => {
    expect(harnessCaps("claude").bangShell).toBe(true);
    expect(harnessCaps("claude", "fullscreen").bangShell).toBe(true);
    expect(harnessCaps("omp").bangShell).toBe(true);
    for (const h of ["codex", "grok", "opencode", "", "constructor"]) expect(harnessCaps(h).bangShell, h).toBe(false);
  });
});

describe("harnessCaps expandKey (TERMEXPAND)", () => {
  it("claude and omp offer Expand in either renderer; no other harness does", () => {
    expect(harnessCaps("claude").expandKey).toBe(true);
    expect(harnessCaps("claude", "fullscreen").expandKey).toBe(true);
    expect(harnessCaps("omp").expandKey).toBe(true);
    expect(harnessCaps("omp", "fullscreen").expandKey).toBe(true);
    for (const h of ["codex", "", "constructor"]) expect(harnessCaps(h).expandKey, h).toBe(false);
  });
});

it("only omp unfolds with Ctrl-O what it asks to run", () => {
  expect(["omp", "claude", "codex", "", "constructor"].filter(expandInApproval)).toEqual(["omp"]);
});

// The table's guard: work done for Claude is not left out for omp without a word.
describe("OMP_GAPS", () => {
  /** What a cell says when it says there is something. */
  const has = (v: unknown): boolean =>
    v !== null && v !== undefined && v !== false && v !== "" && !(typeof v === "object" && Object.keys(v).length === 0);

  it("each capability that Claude has and omp has not has its reason there, and nothing else has", () => {
    const { claude, omp } = CAPABILITIES;
    const gaps = (Object.keys(claude) as Array<keyof typeof claude>).filter((k) => has(claude[k]) && !has(omp[k]));
    expect(Object.keys(OMP_GAPS).sort()).toEqual([...gaps].sort());
  });

  it("each reason is a sentence", () => {
    for (const [k, why] of Object.entries(OMP_GAPS)) expect(why, k).toMatch(/^\S.{20,}\.$/);
  });
});

describe("isPlainCommand", () => {
  it("knows the commands that open no menu, with arguments too; everything else may open one", () => {
    for (const t of ["/compact", " /compact keep the plan ", "/new", "/retry"]) expect(isPlainCommand("omp", t), t).toBe(true);
    for (const t of ["/model", "/resume", "/tree", "/compacted", "/clear", "compact", "", "/compact\nrm x"]) expect(isPlainCommand("omp", t), t).toBe(false);
    expect(isPlainCommand("claude", "/clear")).toBe(true);
    for (const h of ["codex", "", "constructor"]) expect(isPlainCommand(h, "/compact"), h).toBe(false);
  });
});

describe("takesWhileWorking", () => {
  it("says it of omp alone: of the others nothing here knows it", () => {
    expect(takesWhileWorking("omp")).toMatch(/running turn/);
    for (const h of ["claude", "codex", "", "constructor"]) expect(takesWhileWorking(h), h).toBeNull();
  });
});

describe("agentName", () => {
  it("names the running agent", () => {
    expect(agentName("claude")).toBe("Claude");
    expect(agentName("omp")).toBe("omp");
    expect(agentName("codex")).toBe("The agent");
    expect(agentName("")).toBe("The agent");
    expect(agentName("constructor")).toBe("The agent");
  });
});

describe("blocked texts", () => {
  it("claude's strings are today's literals", () => {
    expect(blockedFooter("claude")).toBe("Claude is waiting for you in the terminal");
    expect(BLOCKED_FOOTER).toBe("Claude is waiting for you in the terminal");
  });
  it("omp and an unknown harness name themselves", () => {
    expect(blockedFooter("omp")).toBe("omp is waiting for you in the terminal");
    expect(blockedFooter("codex")).toBe("The agent is waiting for you in the terminal");
  });
});
