import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { endedOf } from "../pause/pauseTestKit";
import { describeActivity, finishedSince, isUnplaced } from "./activity";

function term(o: Partial<TermRow> = {}): TermRow {
  return {
    id: "a",
    harness: "claude",
    cwd: "/work/a",
    started_unix: 1000,
    resume_sid: null,
    pane_pid: 1,
    cols: 80,
    rows: 24,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: "s-a",
    state: null,
    blocked: false,
    ...o,
  };
}

function live(o: Partial<LiveStatusRow> = {}): LiveStatusRow {
  return {
    session_id: "s-a",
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

const said = (a: { headline: string; source: string }): [string, string] => [a.headline, a.source];

describe("background agents (BGDONE)", () => {
  const busy = { agent: 1, shell: 0, other: 0 };
  const turn = (background?: { agent: number; shell: number; other: number }) =>
    live({ state: "waiting", holder: "human", since_unix: 500, last_line: "started them", background });

  it("says work is running, not the last line", () => {
    expect(said(describeActivity(term(), turn(busy), "idle", null))).toEqual(["Background work running", "state"]);
    expect(said(describeActivity(term(), turn({ agent: 0, shell: 2, other: 0 }), "idle", null))).toEqual(["started them", "last_line"]);
  });

  it("is not finished for an hour; shells and an unknown count never hold it", () => {
    expect(finishedSince("idle", turn(busy), 0, 501)).toBeNull();
    expect(finishedSince("idle", turn(busy), 0, 500 + 3599)).toBeNull();
    expect(finishedSince("idle", turn(busy), 0, 500 + 3600)).toBe(500);
    expect(finishedSince("idle", turn({ agent: 0, shell: 1, other: 0 }), 0, 501)).toBe(500);
    expect(finishedSince("idle", turn(), 0, 501)).toBe(500);
  });
});

describe("describeActivity: ended", () => {
  it("words the exit code", () => {
    const of = (exit_code: number | null) => describeActivity(term({ pane_dead: true, exit_code }), null, "ended", null);
    expect(said(of(0))).toEqual(["Exited cleanly", "exit"]);
    expect(said(of(137))).toEqual(["Exited with code 137", "exit"]);
    expect(said(of(null))).toEqual(["Ended", "exit"]);
    expect(of(137).exitCode).toBe(137);
    expect(of(0).exitCode).toBe(0);
    expect(of(null).exitCode).toBeNull();
  });

  it("has no start time, even with a live row still listed", () => {
    const a = describeActivity(term({ pane_dead: true, exit_code: 1 }), live({ last_line: "done" }), "ended", null);
    expect(a.since).toBeNull();
    expect(said(a)).toEqual(["Exited with code 1", "exit"]);
  });
});

describe("describeActivity: not answering", () => {
  it("a terminal whose holder does not answer is ended, with no exit to report", () => {
    const a = describeActivity(term({ stale: true, blocked: true }), live({ state: "working", last_tool: "Edit" }), "ended", 42);
    expect(said(a)).toEqual(["Not answering", "state"]);
    expect(a.exitCode).toBeNull();
    expect(a.since).toBeNull();
    expect(a.run).toBe("ended");
  });

  it("one whose folder nobody learned says so instead: its heading already says it is not answering", () => {
    const a = describeActivity(term({ stale: true, cwd: "", harness: "", started_unix: 0 }), null, "ended", null);
    expect(said(a)).toEqual(["Nothing else is known about this terminal", "state"]);
    // The folder is what decides: a known one keeps the plain line, whatever else is missing.
    const known = describeActivity(term({ stale: true, harness: "" }), null, "ended", null);
    expect(known.headline).toBe("Not answering");
  });

  it("a dead pane reports its exit even when the holder is also gone", () => {
    const a = describeActivity(term({ stale: true, pane_dead: true, exit_code: 2 }), null, "ended", null);
    expect(said(a)).toEqual(["Exited with code 2", "exit"]);
    expect(a.exitCode).toBe(2);
  });
});

describe("describeActivity: a row with an `ended` fact is over, not out of reach", () => {
  // The daemon marks every such row stale.
  const at = Math.floor(new Date(2026, 11, 23, 14, 20).getTime() / 1000);
  const of = (o: Parameters<typeof endedOf>[0], t: Partial<TermRow> = {}) =>
    describeActivity(term({ stale: true, ended: endedOf({ at_unix: at, ...o }), ...t }), null, "ended", null, at * 1000);

  it("paused", () => {
    expect(of({ reason: "paused_manual", idle_secs: null, freed_bytes_est: null }).headline).toBe("Paused 14:20");
  });

  it("killed", () => {
    expect(of({ reason: "oom_kill", memory: null }).headline).toBe("Stopped by the out-of-memory killer 14:20");
  });

  it("restarted", () => {
    expect(of({ reason: "host_restart" }).headline).toBe("Ended when the machine restarted, 14:20");
  });

  it("ended: the exit line, by the row's code or the fact's", () => {
    expect(said(of({ reason: "exited", exit_status: 0 }))).toEqual(["Exited cleanly", "exit"]);
    expect(said(of({ reason: "failed", exit_status: 2 }))).toEqual(["Exited with code 2", "exit"]);
    expect(said(of({ reason: "signal", exit_status: null }))).toEqual(["Ended", "exit"]);
  });

  it("is never filed as not answering, even with no folder", () => {
    expect(isUnplaced(term({ stale: true, cwd: null, ended: endedOf({}) }))).toBe(false);
    expect(isUnplaced(term({ stale: true, cwd: null }))).toBe(true);
  });
});

describe("describeActivity: needs", () => {
  const needs = (l: LiveStatusRow | null) => describeActivity(term({ blocked: true }), l, "needs", 42);
  const full = live({
    blocked: true,
    request: { kind: "permission", summary: "Run cargo test", question: "Allow Bash?" },
    blocked_tool: "Bash",
    detail_reason: "permission prompt",
  });

  it("prefers the request summary, then the question, then the tool, then the reason", () => {
    expect(said(needs(full))).toEqual(["Run cargo test", "request"]);
    expect(said(needs({ ...full, request: { kind: "permission", question: "Allow Bash?" } }))).toEqual([
      "Allow Bash?",
      "request",
    ]);
    expect(said(needs({ ...full, request: undefined }))).toEqual(["Permission needed: Bash", "request"]);
    expect(said(needs({ ...full, request: undefined, blocked_tool: undefined }))).toEqual([
      "permission prompt",
      "request",
    ]);
    expect(said(needs(live({ blocked: true })))).toEqual(["Waiting for you", "request"]);
    expect(said(needs(null))).toEqual(["Waiting for you", "request"]);
  });

  it("treats a blank string as absent", () => {
    const blank = { ...full, request: { kind: "permission" as const, summary: "  \n ", question: "" } };
    expect(needs(blank).headline).toBe("Permission needed: Bash");
  });

  it("counts from the moment the block began, not the turn", () => {
    expect(needs(full).since).toBe(42);
  });
});

describe("describeActivity: working and stalled", () => {
  it("working names the last tool started, else just says so", () => {
    const withTool = describeActivity(term(), live({ state: "working", last_tool: "Edit" }), "working", null);
    expect(said(withTool)).toEqual(["Last tool started: Edit", "tool"]);
    expect(withTool.tool).toBe("Edit");
    expect(withTool.since).toBe(500);
    const bare = describeActivity(term(), live({ state: "working" }), "working", null);
    expect(said(bare)).toEqual(["Working", "state"]);
    expect(bare.tool).toBeNull();
  });

  it("stalled names the tool it went quiet after, else just says so", () => {
    const withTool = describeActivity(term(), live({ state: "stalled", last_tool: "Bash" }), "stalled", null);
    expect(said(withTool)).toEqual(["Quiet since Bash", "tool"]);
    expect(said(describeActivity(term(), live({ state: "stalled" }), "stalled", null))).toEqual([
      "Working, but quiet for a while",
      "state",
    ]);
  });

  it("a working term row with no live row has no start time", () => {
    const a = describeActivity(term({ state: "working" }), null, "working", null);
    expect(said(a)).toEqual(["Working", "state"]);
    expect(a.since).toBeNull();
  });
});

describe("describeActivity: idle and starting", () => {
  it("idle shows the last line of the turn", () => {
    const a = describeActivity(term(), live({ last_line: "All 212 tests pass." }), "idle", null);
    expect(said(a)).toEqual(["All 212 tests pass.", "last_line"]);
    expect(a.since).toBe(500);
  });

  it("idle without a last line says what the session waits for", () => {
    expect(said(describeActivity(term(), live({ state: "waiting", last_line: "  " }), "idle", null))).toEqual([
      "Waiting for your next prompt",
      "state",
    ]);
    expect(said(describeActivity(term(), live({ state: "cold" }), "idle", null))).toEqual(["Idle", "state"]);
    expect(said(describeActivity(term(), null, "idle", null))).toEqual(["Idle", "state"]);
  });

  it("starting counts from the terminal's launch", () => {
    const a = describeActivity(term({ session_id: null, started_unix: 77 }), null, "starting", null);
    expect(said(a)).toEqual(["Waiting for the session to report in", "state"]);
    expect(a.since).toBe(77);
    expect(describeActivity(term({ session_id: null, started_unix: 0 }), null, "starting", null).since).toBeNull();
  });
});

describe("describeActivity: facts", () => {
  const facts = (o: Partial<LiveStatusRow>) => describeActivity(term(), live(o), "idle", null);

  it("is all-absent without a live row", () => {
    expect(describeActivity(term(), null, "idle", null)).toEqual({
      run: "idle",
      headline: "Idle",
      source: "state",
      since: null,
      tool: null,
      model: null,
      branch: null,
      contextPct: null,
      costUsd: null,
      background: 0,
      exitCode: null,
    });
  });

  it("prefers the status beat's model over the lifecycle model", () => {
    expect(facts({ model: "opus", status: { model: "sonnet" } }).model).toBe("sonnet");
    expect(facts({ model: "opus", status: { model: "  " } }).model).toBe("opus");
    expect(facts({ model: "opus" }).model).toBe("opus");
    expect(facts({}).model).toBeNull();
  });

  it("carries the branch and the cost", () => {
    const a = facts({ status: { branch: "termui/redesign", cost_usd: 1.25 } });
    expect(a.branch).toBe("termui/redesign");
    expect(a.costUsd).toBe(1.25);
    expect(facts({ status: { cost_usd: Number.NaN } }).costUsd).toBeNull();
    expect(facts({ status: { cost_usd: Number.POSITIVE_INFINITY } }).costUsd).toBeNull();
    expect(facts({ status: { cost_usd: 0 } }).costUsd).toBe(0);
  });

  it("clamps the context percentage to 0..100 and drops a non-number", () => {
    expect(facts({ status: { context_pct: 63.5 } }).contextPct).toBe(63.5);
    expect(facts({ status: { context_pct: 140 } }).contextPct).toBe(100);
    expect(facts({ status: { context_pct: -3 } }).contextPct).toBe(0);
    expect(facts({ status: { context_pct: 0 } }).contextPct).toBe(0);
    expect(facts({ status: { context_pct: Number.NaN } }).contextPct).toBeNull();
    expect(facts({ status: {} }).contextPct).toBeNull();
  });

  it("sums the background buckets", () => {
    expect(facts({ background: { agent: 2, shell: 1, other: 3 } }).background).toBe(6);
    expect(facts({ background: { agent: 0, shell: 0, other: 0 } }).background).toBe(0);
    expect(facts({}).background).toBe(0);
  });

  it("only an ended pane reports an exit code", () => {
    expect(describeActivity(term({ exit_code: 2 }), null, "idle", null).exitCode).toBeNull();
  });

  it("collapses every string to one trimmed line", () => {
    const a = describeActivity(
      term(),
      live({
        last_line: "  line one\r\n\tline two\u0007  ",
        last_tool: " Edit\n",
        status: { model: "son\nnet", branch: " main " },
      }),
      "idle",
      null,
    );
    expect(a.headline).toBe("line one line two");
    expect(a.tool).toBe("Edit");
    expect(a.model).toBe("son net");
    expect(a.branch).toBe("main");
  });
});

describe("finishedSince", () => {
  const LOOKED = 5_000_000;

  it("is the end of a turn that came after the look, also once the session has gone cold", () => {
    expect(finishedSince("idle", live({ state: "waiting", since_unix: 5001 }), LOOKED)).toBe(5001);
    expect(finishedSince("idle", live({ state: "cold", since_unix: 5001 }), LOOKED)).toBe(5001);
  });

  it("says nothing when it is not known: seen already, never looked at, no live row, still running, asking", () => {
    expect(finishedSince("idle", live({ state: "waiting", since_unix: 5000 }), LOOKED)).toBeNull();
    expect(finishedSince("idle", live({ state: "waiting", since_unix: 5001 }), null)).toBeNull();
    expect(finishedSince("idle", null, LOOKED)).toBeNull();
    expect(finishedSince("idle", live({ state: "presumed_ended", since_unix: 5001 }), LOOKED)).toBeNull();
    expect(finishedSince("working", live({ state: "working", since_unix: 5001 }), LOOKED)).toBeNull();
    expect(finishedSince("needs", live({ state: "waiting", since_unix: 5001 }), LOOKED)).toBeNull();
  });
});
