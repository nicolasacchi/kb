import { describe, expect, it } from "vitest";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { Conversation } from "../../../api/generated/Conversation";
import type { SessionStats } from "../../../api/generated/SessionStats";
import type { SessionCard } from "../../../api/sessions";
import type { TermRow } from "../../../api/terms";
import { card as slateCard, who } from "./boardRows.testkit";
import { captureMtime } from "../../needs/needsYou";
import { NOW_SECTION_ORDER, buildNow, deriveStats, nowBadge, type NowInput, type NowSection } from "./nowModel";

const NOW = 1_700_000_000;
const SID = "sid-1";

const row = (over: Partial<LiveStatusRow> = {}): LiveStatusRow =>
  ({
    session_id: SID,
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: NOW - 100,
    since_secs: 100,
    resume: "claude -r x",
    blocked: false,
    ...over,
  }) as LiveStatusRow;

const timeStats = {
  wall_secs: 3600,
  active_secs: 1200,
  turns_timed: 3,
  turn_mean_secs: 60,
  turn_median_secs: 50,
  turn_max_secs: 120,
  turn_source: "harness_reported",
  wait_secs: 300,
  wait_gaps: 2,
  wait_median_secs: 100,
  wait_gaps_excluded: 1,
  pending_ask: false,
  clock_regressions: 0,
} as const;

const stats = (over: Partial<SessionStats> = {}): SessionStats => ({
  input_tokens: 1234,
  output_tokens: 5678,
  cache_read_tokens: 9000,
  cache_write_tokens: 100,
  cache_hit_ratio: 0.9,
  turns: 3,
  tool_calls: 12,
  assistant_messages: 6,
  usage_conflicts: 0,
  usage_schema_unknown: 0,
  context_tokens: 100_000,
  cost_usd: null,
  cost_reported_at: null,
  time: { ...timeStats },
  ...over,
});

const card = (over: Record<string, unknown> = {}): SessionCard =>
  ({
    schema: "kb-session-card/1",
    session_id: SID,
    outcome: { available: true, last_assistant_text: "All done." },
    children: { available: true, total: 0 },
    stats: { available: true, model: "claude-opus-4-8", stats: stats() },
    ...over,
  }) as unknown as SessionCard;

const conv = (gen: string, pending = true, kind = "ask"): Conversation => ({
  schema: "x",
  total: 1,
  from: 0,
  next_cursor: null,
  capture_gen: gen,
  unchanged: false,
  rows: [
    {
      n: 1,
      id: "t1",
      ts: null,
      prompt: "p",
      answer: null,
      asks: [{ kind, q: "Which database?", options: [], answer: null, pending }],
      commits: [],
      files_touched: 0,
      errors: 0,
      subagents: { total: 0 } as never,
    },
  ],
});

const term = (id: string, over: Partial<TermRow> = {}): TermRow =>
  ({
    id,
    harness: "claude",
    cwd: "/work/proj",
    started_unix: NOW - 500,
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
    session_id: null,
    ...over,
  }) as TermRow;

const base = (over: Partial<NowInput> = {}): NowInput => ({ termId: "t1", sid: SID, row: row(), card: card(), terms: [term("t1")], nowUnix: NOW, ...over });
const sec = <K extends NowSection["id"]>(m: ReturnType<typeof buildNow>, id: K): Extract<NowSection, { id: K }> | undefined =>
  m.sections.find((s) => s.id === id) as Extract<NowSection, { id: K }> | undefined;

describe("buildNow sections", () => {
  it("emits every section in the fixed order with a freshness label", () => {
    const m = buildNow(base({ row: row({ blocked: true, blocked_since_unix: NOW - 60 }), terms: [term("t1"), term("t2")], notes: true }));
    expect(m.sections.map((s) => s.id)).toEqual([...NOW_SECTION_ORDER]);
    for (const s of m.sections.filter((x) => x.id !== "queue" && x.id !== "notes")) expect(s.fresh).not.toBe("");
  });

  it("omits needs-you when the session is not blocked", () => {
    const m = buildNow(base());
    expect(sec(m, "needs")).toBeUndefined();
    expect(m.sections.map((s) => s.id)).not.toContain("needs");
  });

  it("an unbound terminal derives only siblings and the queue seam", () => {
    const m = buildNow(base({ sid: undefined, row: null, card: null, terms: [term("t1"), term("t2")] }));
    expect(m.linked).toBe(false);
    expect(m.sections.map((s) => s.id)).toEqual(["siblings", "queue"]);
  });
});

describe("needs-you", () => {
  const blocked = row({ blocked: true, blocked_since_unix: NOW - 120, detail_reason: "Needs a go-ahead", last_line: "last words" });

  it("takes the pending question only from a capture at least as new as the block", () => {
    const fresh = buildNow(base({ row: blocked, conv: conv(`${NOW - 60}-4`) }));
    const n = sec(fresh, "needs")!.needs;
    expect(n.kind).toBe("question");
    expect(n.text).toBe("Which database?");
    expect(n.textSource).toBe("question");
    expect(n.since).toBe("2m ago");
    expect(n.lastLine).toBe("last words");
    const exact = buildNow(base({ row: blocked, conv: conv(`${NOW - 120}-4`) }));
    expect(sec(exact, "needs")!.needs.textSource).toBe("question");
  });

  it("rejects a stale capture and falls back to the live detail reason", () => {
    const stale = buildNow(base({ row: blocked, conv: conv(`${NOW - 300}-4`) }));
    const n = sec(stale, "needs")!.needs;
    expect(n.textSource).toBe("reason");
    expect(n.text).toBe("Needs a go-ahead");
    expect(n.kind).toBe("waiting");
  });

  it("rejects an unparsable capture_gen and an unknown block time", () => {
    expect(captureMtime("nope")).toBeNull();
    expect(captureMtime("17-3")).toBe(17);
    const bad = buildNow(base({ row: blocked, conv: conv("garbage") }));
    expect(sec(bad, "needs")!.needs.textSource).toBe("reason");
    const noSince = buildNow(base({ row: row({ blocked: true }), conv: conv(`${NOW}-4`) }));
    expect(sec(noSince, "needs")!.needs.textSource).toBe("default");
    expect(sec(noSince, "needs")!.needs.text).toBe("Waiting for you");
  });

  it("says what the bar says: unsure and more ride along, and a snoozed or ended session has no section", () => {
    const r = { ...blocked, asks_unsure: true, asks_more: 1 } as LiveStatusRow;
    expect(sec(buildNow(base({ row: r })), "needs")!.needs).toMatchObject({ unsure: true, more: 1 });
    expect(sec(buildNow(base({ row: blocked, needsRow: null })), "needs")).toBeUndefined();
    const ended = row({ blocked: true, state: "presumed_ended" });
    expect(sec(buildNow(base({ row: ended })), "needs")).toBeUndefined();
    expect(nowBadge(ended)).toBeUndefined();
  });

  it("ignores an answered ask and the last_line is never the question", () => {
    const m = buildNow(base({ row: row({ blocked: true, blocked_since_unix: NOW - 10, last_line: "SECRET LINE" }), conv: conv(`${NOW}-1`, false) }));
    const n = sec(m, "needs")!.needs;
    expect(n.text).toBe("Waiting for you");
    expect(n.text).not.toContain("SECRET");
    expect(n.lastLine).toBe("SECRET LINE");
  });

  it("shows the live row's request, ahead of the reason, until a capture knows the question", () => {
    const request = { kind: "question" as const, tool: "AskUserQuestion", question: "Which\ndb?" };
    const r = row({ blocked: true, blocked_tool: "AskUserQuestion", blocked_since_unix: NOW - 120, detail_reason: "reason", request });
    const stale = buildNow(base({ row: r, conv: conv(`${NOW - 300}-4`) }));
    expect(sec(stale, "needs")!.needs).toMatchObject({ kind: "question", tool: null, text: "Which db?", textSource: "request" });
    const fresh = buildNow(base({ row: r, conv: conv(`${NOW - 60}-4`) }));
    expect(sec(fresh, "needs")!.needs).toMatchObject({ kind: "question", text: "Which database?", textSource: "question" });
  });

  it("a permission request names its tool even when the row does not, and a captured question never replaces it", () => {
    const request = { kind: "permission" as const, tool: "Bash", summary: "Run cargo test" };
    const m = buildNow(base({ row: row({ blocked: true, blocked_since_unix: NOW - 120, request }), conv: conv(`${NOW}-4`) }));
    expect(sec(m, "needs")!.needs).toMatchObject({ kind: "permission", tool: "Bash", text: "Run cargo test", textSource: "request" });
  });

  it("a permission prompt names the tool and plan asks are labelled plan", () => {
    const perm = buildNow(base({ row: row({ blocked: true, blocked_tool: "Bash", blocked_since_unix: NOW - 5 }) }));
    expect(sec(perm, "needs")!.needs).toMatchObject({ kind: "permission", tool: "Bash" });
    const plan = buildNow(base({ row: blocked, conv: conv(`${NOW}-1`, true, "plan") }));
    expect(sec(plan, "needs")!.needs.kind).toBe("plan");
  });
});

describe("activity", () => {
  it("omits absent fields and never invents zeros", () => {
    const a = sec(buildNow(base()), "activity")!.activity;
    expect(a).toEqual({ lastTool: null, background: null, savedAgents: 0 });
  });

  it("carries last tool (started), background counts and how many agents the last save has", () => {
    const m = buildNow(
      base({
        row: row({ last_tool: "Edit", last_tool_at: NOW - 30, background: { agent: 1, shell: 0, other: 2 } }),
        card: card({ children: { available: true, total: 4 } }),
      }),
    );
    expect(sec(m, "activity")!.activity).toEqual({
      lastTool: { name: "Edit", since: "just now" },
      background: { agent: 1, shell: 0, other: 2 },
      savedAgents: 4,
    });
  });
});

describe("the agents of the last save", () => {
  const child = (over: Record<string, unknown> = {}) => ({
    session_id: "child-0001-aaaa",
    display_name: "explorer",
    started_at: 100,
    ended_at: 200,
    harness: "claude",
    files_edited_count: 3,
    tool_calls: 7,
    error_count: 2,
    ...over,
  });
  const saved = (c: SessionCard): number => sec(buildNow(base({ card: c })), "activity")!.activity.savedAgents;

  it("counts all of them, also those the wire did not list", () => {
    expect(saved(card({ children: { available: true, total: 80, items: [child()] } }))).toBe(80);
  });

  it("an unavailable lane or none is 0", () => {
    for (const children of [{ available: false, reason: "x", total: 0, items: [] }, { available: true, total: 0, items: [] }]) {
      expect(saved(card({ children }))).toBe(0);
    }
  });

  it("never folds child counts into the parent's stats", () => {
    const withKids = card({ children: { available: true, total: 1, items: [child({ tool_calls: 999, files_edited_count: 99 })] } });
    const without = card({ children: { available: true, total: 0, items: [] } });
    expect(sec(buildNow(base({ card: withKids })), "stats")).toEqual(sec(buildNow(base({ card: without })), "stats"));
  });
});

describe("answer", () => {
  it("is the card outcome, clamped, and absent when the lane is unavailable", () => {
    const long = "x".repeat(2000);
    const m = buildNow(base({ card: card({ outcome: { available: true, last_assistant_text: long } }) }));
    expect(sec(m, "answer")!.text.length).toBeLessThan(700);
    const none = buildNow(base({ card: card({ outcome: { available: false, reason: "no capture yet" } }) }));
    expect(sec(none, "answer")).toBeUndefined();
  });
});

describe("siblings", () => {
  const terms = [
    term("t1", { cwd: "/a/proj" }),
    term("t2", { cwd: "/b/proj", harness: "omp", state: "working" }),
    term("t3", { cwd: "/c/other" }),
    term("t4", { cwd: "/d/proj", pane_dead: true }),
  ];
  it("excludes self, ended terminals and other projects", () => {
    const m = buildNow(base({ terms, marks: { t2: { asks: true, finishedUnseen: false } } }));
    const s = sec(m, "siblings")!.siblings;
    expect(s.rows.map((x) => x.id)).toEqual(["t2"]);
    expect(s.rows[0]).toMatchObject({ mark: "asks", state: "waiting for you", tone: "wait", line: "omp", lineTone: "calm" });
    expect([s.more, s.project]).toEqual([0, "proj"]);
  });
  it("a stale terminal (its holder does not answer) is not a live sibling, blocked or not", () => {
    const withStale = [
      ...terms,
      term("t5", { cwd: "/e/proj", stale: true, state: "working" }),
      term("t6", { cwd: "/f/proj", stale: true, blocked: true }),
      term("t7", { cwd: "/g/proj", blocked: true }),
    ];
    const s = sec(buildNow(base({ terms: withStale })), "siblings")!.siblings;
    expect(s.rows.map((x) => [x.id, x.state])).toEqual([["t2", "working"], ["t7", "waiting for you"]]);
  });
  it("is dropped when the terminal list could not be read", () => {
    expect(sec(buildNow(base({ terms, termsOk: false })), "siblings")).toBeUndefined();
  });
  it("is dropped when nobody else is there", () => {
    expect(sec(buildNow(base()), "siblings")).toBeUndefined();
  });

  const at = (sid: string, over: Record<string, unknown> = {}) => slateCard(3, "take", { line: "the total", subject: "order.ts", age_secs: 7_200, who: who({ session_id: sid }), ...over });
  const lines = (over: Partial<NowInput>) => sec(buildNow(base({ terms: [term("t1"), term("t2", { session_id: "s-2" })], boardUnix: NOW, ...over })), "siblings")!.siblings.rows.map((r) => [r.line, r.lineTone]);

  it("the second line: a question first, then what it took, then its program", () => {
    const asks = [slateCard(9, "ask", { to: "you", who: who({ session_id: "s-2" }) })];
    expect(lines({})).toEqual([["Claude Code", "calm"]]);
    expect(lines({ takes: [at("s-2")] })).toEqual([["Took 2 h ago: the total", "calm"]]);
    expect(lines({ takes: [at("s-2", { contested: true })] })).toEqual([["Taken twice: order.ts", "wait"]]);
    expect(lines({ takes: [at("s-2")], waits: asks })).toEqual([["Has a question for you", "wait"]]);
  });

  it("a take is matched by the whole session id, and only while it is held", () => {
    for (const other of [at("s-22"), at("s-2", { liveness: "expired" }), slateCard(4, "take", { who: who({ session_short: "s-2" }) })]) {
      expect(lines({ takes: [other] })).toEqual([["Claude Code", "calm"]]);
    }
  });

  it("a session outside kb with a take has a row at the end, only while it is known to run there and has no terminal", () => {
    const outside = { session_id: "s-9", harness: "omp", state: "working", blocked: false, since_unix: 1, place: "outside", name: "Prices" } as unknown as LiveStatusRow;
    const rowsOf = (over: Partial<NowInput>) => sec(buildNow(base({ takes: [at("s-9")], live: [outside], boardUnix: NOW, terms: [term("t1"), term("t2")], ...over })), "siblings")!.siblings.rows;
    expect(rowsOf({}).at(-1)).toMatchObject({ id: null, sid: "s-9", title: "Prices", state: "outside kb", line: "Took 2 h ago: the total" });
    const paused = { reason: "paused_manual", at_unix: 1, resume: { resume_sid: "s-9" } } as unknown as TermRow["ended"];
    const none: Partial<NowInput>[] = [
      { live: [] },
      { takes: [] },
      { live: [{ ...outside, state: "finished" }] },
      { live: [{ ...outside, place: "terminal" }] },
      { terms: [term("t1"), term("t2"), term("t3", { stale: true, ended: paused })] },
    ];
    for (const over of none) expect(rowsOf(over).map((r) => r.id)).toEqual(["t2"]);
  });

  it("shows eight and says how many more there are", () => {
    const many = Array.from({ length: 12 }, (_, i) => term(`t${i + 1}`));
    const s = sec(buildNow(base({ terms: many })), "siblings")!.siblings;
    expect([s.rows.length, s.more, s.project]).toEqual([8, 3, "proj"]);
  });
});

describe("stats", () => {
  it("shows n/a for null figures instead of zeros", () => {
    const s = deriveStats(
      card({
        stats: {
          available: true,
          stats: stats({ cache_hit_ratio: null, context_tokens: null, time: { ...timeStats, wall_secs: null, active_secs: null, turn_mean_secs: null, turn_median_secs: null, turn_max_secs: null, turn_source: null, wait_secs: null } }),
        },
      }),
      null,
    );
    const by = (id: string) => s.rows.find((r) => r.id === id)!.value;
    expect(by("cache")).toContain("hit n/a");
    expect(by("time")).toBe("n/a / n/a");
    expect(by("turn")).toBe("n/a / n/a / n/a");
    expect(by("wait")).toContain("n/a in");
    expect(by("context")).toBe("n/a");
  });

  it("omits cost unless the harness reported one", () => {
    expect(deriveStats(card(), row()).rows.find((r) => r.id === "cost")).toBeUndefined();
    const fromCapture = deriveStats(card({ stats: { available: true, model: "claude-opus-4-8", stats: stats({ cost_usd: 1.234 }) } }), row());
    expect(fromCapture.rows.find((r) => r.id === "cost")!.value).toBe("$1.23");
    const live = deriveStats(card(), row({ status: { cost_usd: 0.5 } }));
    expect(live.rows.find((r) => r.id === "cost")).toMatchObject({ value: "$0.50", source: "harness-reported, live" });
  });

  it("labels a captured Claude cost with when it was reported, else the last-capture fallback", () => {
    const withCost = (at: string | null, over = {}) =>
      card({ stats: { available: true, model: "claude-opus-4-8", stats: stats({ cost_usd: 1.234, cost_reported_at: at, ...over }) } });
    const c = deriveStats(withCost("2026-01-01T00:01:10Z"), row()).rows.find((r) => r.id === "cost")!;
    expect(c.value).toBe("$1.23");
    expect(c.source).toContain("as reported at");
    for (const bad of [null, "not a time"]) {
      expect(deriveStats(withCost(bad), row()).rows.find((x) => x.id === "cost")!.source).toBe("harness-reported, last capture");
    }
    const live = deriveStats(withCost("2026-01-01T00:01:10Z"), row({ status: { cost_usd: 0.5 } }));
    expect(live.rows.find((r) => r.id === "cost")).toMatchObject({ value: "$0.50", source: "harness-reported, live" });
  });

  it("computes a context percentage only with a known window, preferring the live figure", () => {
    const known = deriveStats(card(), row());
    expect(known.rows.find((r) => r.id === "context")!.value).toBe("~50% (100,000 tokens)");
    expect(known.rows.find((r) => r.id === "context")!.source).toMatch(/approximate/);
    const oneM = deriveStats(card({ stats: { available: true, model: "claude-opus-4-8[1m]", stats: stats({ context_tokens: 400_000 }) } }), row());
    expect(oneM.rows.find((r) => r.id === "context")!.value).toBe("40% (400,000 tokens)");
    // A Claude id with no 1M marker above 200k tokens must not clamp to a fake 100%.
    const over = deriveStats(card({ stats: { available: true, model: "claude-opus-4-8", stats: stats({ context_tokens: 400_000 }) } }), row());
    expect(over.rows.find((r) => r.id === "context")).toMatchObject({ value: "400,000 tokens", source: expect.stringMatching(/window unknown/) });
    const unknown = deriveStats(card({ stats: { available: true, model: "mystery", stats: stats() } }), row());
    expect(unknown.rows.find((r) => r.id === "context")!.value).toBe("100,000 tokens");
    const live = deriveStats(card(), row({ status: { context_pct: 41.6 } }));
    expect(live.rows.find((r) => r.id === "context")).toMatchObject({ value: "42%", source: "harness-reported, live" });
  });

  it("an unavailable lane carries its reason and no rows", () => {
    const s = deriveStats(card({ stats: { available: false, reason: "capture unreadable" } }), null);
    expect(s).toEqual({ available: false, reason: "capture unreadable", rows: [] });
  });
});

describe("badge", () => {
  it("badges 1 only for a blocked row", () => {
    expect(nowBadge(row({ blocked: true }))).toBe(1);
    expect(nowBadge(row())).toBeUndefined();
    expect(nowBadge(null)).toBeUndefined();
  });
});

describe("BINDFIX: presumed and capture-pending sessions", () => {
  const pendingCard = { capture_pending: true, outcome: { available: false }, stats: { available: false, reason: "no capture" }, children: { available: false } } as unknown as SessionCard;

  it("a presumed binding never derives a needs-you section, whatever the guessed row says", () => {
    const r = row({ blocked: true, blocked_since_unix: NOW - 10 });
    expect(buildNow({ termId: "t1", sid: SID, row: r, nowUnix: NOW, presumed: true }).sections.map((s) => s.id)).not.toContain("needs");
    expect(buildNow({ termId: "t1", sid: SID, row: r, nowUnix: NOW }).sections.map((s) => s.id)).toContain("needs");
  });

  it("a live-only card says the answer and the stats appear after the first capture", () => {
    const m = buildNow({ termId: "t1", sid: SID, row: row(), card: pendingCard, nowUnix: NOW });
    const answer = m.sections.find((s) => s.id === "answer");
    expect(answer && answer.id === "answer" ? [answer.text, answer.pending] : null).toEqual(["Appears after the first capture", true]);
    const st = m.sections.find((s) => s.id === "stats");
    expect(st && st.id === "stats" ? st.stats.pending : null).toBe(true);
  });

  it("a captured card never carries the pending marks", () => {
    const m = buildNow({ termId: "t1", sid: SID, row: row(), card: card({ outcome: { available: false, reason: "x" } }), nowUnix: NOW });
    expect(m.sections.some((s) => s.id === "answer")).toBe(false);
    const st = m.sections.find((s) => s.id === "stats");
    expect(st && st.id === "stats" ? "pending" in st.stats : null).toBe(false);
  });
});
