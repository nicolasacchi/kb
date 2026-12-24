// TERMUI — the pulse store's accumulation rules, bounds and snapshot contract.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { __resetPulse, getPulse, recordLive, subscribePulse } from "./pulseStore";

/** The clock of the first poll in every test (Unix seconds). */
const T = 1_000_000;

/** A waiting (idle) hook row whose state began 10 s before `T`. */
const lv = (sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state: "waiting",
  source: "hook",
  confidence: "observed",
  since_unix: T - 10,
  since_secs: 10,
  resume: "r",
  blocked: false,
  ...o,
});
const working = (sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow => lv(sid, { state: "working", ...o });

function pulse(sid: string) {
  const p = getPulse(sid);
  if (p === null) throw new Error(`no pulse held for ${sid}`);
  return p;
}

/** Counts notifications until the returned `stop` is called. */
function listen(): { calls: () => number; stop: () => void } {
  const l = vi.fn();
  const stop = subscribePulse(l);
  return { calls: () => l.mock.calls.length, stop };
}

afterEach(() => __resetPulse());

describe("pulse spans", () => {
  it("an unknown session has no pulse", () => {
    expect(getPulse("nope")).toBeNull();
    recordLive([], T);
    expect(getPulse("nope")).toBeNull();
  });

  it("the first span reaches back to when the daemon says the state began", () => {
    recordLive([working("a", { since_unix: T - 1200 })], T);
    expect(pulse("a").spans).toEqual([{ run: "working", from: T - 1200, to: T }]);
    expect(pulse("a").since).toBe(T - 1200);
  });

  it("the first span reaches back one hour at most", () => {
    recordLive([working("a", { since_unix: T - 90_000 })], T);
    expect(pulse("a").spans).toEqual([{ run: "working", from: T - 3600, to: T }]);
    expect(pulse("a").since).toBe(T - 3600);
  });

  it("a first span with a future or non-finite start begins now", () => {
    recordLive(
      [
        working("future", { since_unix: T + 5 }),
        working("nan", { since_unix: Number.NaN }),
        working("inf", { since_unix: Number.NEGATIVE_INFINITY }),
      ],
      T,
    );
    for (const sid of ["future", "nan", "inf"]) {
      expect(pulse(sid).spans).toEqual([{ run: "working", from: T, to: T }]);
    }
  });

  it("the same run on the next poll extends the open span", () => {
    recordLive([working("a")], T);
    recordLive([working("a", { since_unix: T + 3 })], T + 10);
    recordLive([working("a")], T + 20);
    expect(pulse("a").spans).toEqual([{ run: "working", from: T - 10, to: T + 20 }]);
  });

  it("a new run opens a span at the daemon's start time and closes the previous one there", () => {
    recordLive([working("a")], T);
    recordLive([lv("a", { since_unix: T + 4 })], T + 10);
    expect(pulse("a").spans).toEqual([
      { run: "working", from: T - 10, to: T + 4 },
      { run: "idle", from: T + 4, to: T + 10 },
    ]);
    expect(pulse("a").since).toBe(T - 10);
  });

  it("a new run with a future, non-finite or already-covered start begins now", () => {
    const cases: [string, number][] = [
      ["future", T + 11],
      ["nan", Number.NaN],
      ["covered", T - 300],
      ["edge", T],
    ];
    recordLive(
      cases.map(([sid]) => working(sid)),
      T,
    );
    recordLive(
      cases.map(([sid, since]) => lv(sid, { state: "stalled", since_unix: since })),
      T + 10,
    );
    for (const [sid] of cases) {
      expect(pulse(sid).spans).toEqual([
        { run: "working", from: T - 10, to: T + 10 },
        { run: "stalled", from: T + 10, to: T + 10 },
      ]);
    }
  });

  it("a blocked row is a needs span that begins when the block was raised", () => {
    recordLive([working("a", { since_unix: T - 1200, blocked: true, blocked_since_unix: T - 30 })], T);
    expect(pulse("a").spans).toEqual([{ run: "needs", from: T - 30, to: T }]);
    // Unblocked: the working state's own start is long covered, so the span begins now.
    recordLive([working("a", { since_unix: T - 1200 })], T + 10);
    // Blocked again between two polls.
    recordLive([working("a", { since_unix: T - 1200, blocked: true, blocked_since_unix: T + 16 })], T + 20);
    expect(pulse("a").spans).toEqual([
      { run: "needs", from: T - 30, to: T + 10 },
      { run: "working", from: T + 10, to: T + 16 },
      { run: "needs", from: T + 16, to: T + 20 },
    ]);
  });

  it("every live state maps through the shared run vocabulary", () => {
    recordLive([lv("a", { state: "finished" })], T);
    recordLive([lv("a", { state: "stalled" })], T + 10);
    recordLive([lv("a", { state: "working" })], T + 20);
    recordLive([lv("a", { state: "waiting" })], T + 30);
    expect(pulse("a").spans.map((s) => s.run)).toEqual(["idle", "stalled", "working", "idle"]);
  });

  it("a clock that steps back never shrinks a span or opens one that ends before it starts", () => {
    recordLive([working("a")], T);
    recordLive([working("a")], T - 50);
    expect(pulse("a").spans).toEqual([{ run: "working", from: T - 10, to: T }]);
    recordLive([lv("a")], T - 40);
    expect(pulse("a").spans).toEqual([
      { run: "working", from: T - 10, to: T },
      { run: "idle", from: T, to: T },
    ]);
  });
});

describe("pulse context and cost", () => {
  const withStatus = (ctx: number | undefined, cost: number | undefined) =>
    working("a", { status: { context_pct: ctx, cost_usd: cost } });

  it("records a point only when the value changes", () => {
    recordLive([withStatus(40, 1.5)], T);
    recordLive([withStatus(40, 1.5)], T + 10);
    recordLive([withStatus(41, 1.5)], T + 20);
    recordLive([withStatus(41, 1.75)], T + 30);
    expect(pulse("a").ctx).toEqual([
      { t: T, v: 40 },
      { t: T + 20, v: 41 },
    ]);
    expect(pulse("a").cost).toEqual([
      { t: T, v: 1.5 },
      { t: T + 30, v: 1.75 },
    ]);
  });

  it("repeats an unchanged value once the last point is 60 s old, and not before", () => {
    recordLive([withStatus(40, 2)], T);
    recordLive([withStatus(40, 2)], T + 59);
    expect(pulse("a").ctx).toEqual([{ t: T, v: 40 }]);
    expect(pulse("a").cost).toEqual([{ t: T, v: 2 }]);
    recordLive([withStatus(40, 2)], T + 60);
    expect(pulse("a").ctx).toEqual([
      { t: T, v: 40 },
      { t: T + 60, v: 40 },
    ]);
    expect(pulse("a").cost).toEqual([
      { t: T, v: 2 },
      { t: T + 60, v: 2 },
    ]);
    // The heartbeat counts from the newest point, not the first.
    recordLive([withStatus(40, 2)], T + 119);
    expect(pulse("a").ctx).toHaveLength(2);
  });

  it("ignores absent and non-finite values, each series on its own", () => {
    recordLive([working("a")], T);
    recordLive([withStatus(undefined, 3)], T + 10);
    recordLive([withStatus(Number.NaN, Number.POSITIVE_INFINITY)], T + 20);
    expect(pulse("a").ctx).toEqual([]);
    expect(pulse("a").cost).toEqual([{ t: T + 10, v: 3 }]);
  });

  it("zero is a value", () => {
    recordLive([withStatus(0, 0)], T);
    expect(pulse("a").ctx).toEqual([{ t: T, v: 0 }]);
    expect(pulse("a").cost).toEqual([{ t: T, v: 0 }]);
  });
});

describe("pulse tools", () => {
  it("records a tool once per start time", () => {
    recordLive([working("a", { last_tool: "Bash", last_tool_at: T - 5 })], T);
    recordLive([working("a", { last_tool: "Bash", last_tool_at: T - 5 })], T + 10);
    // The same tool started again is a new entry; a different name at the same start is not.
    recordLive([working("a", { last_tool: "Bash", last_tool_at: T + 12 })], T + 20);
    recordLive([working("a", { last_tool: "Edit", last_tool_at: T + 12 })], T + 30);
    expect(pulse("a").tools).toEqual([
      { name: "Bash", at: T - 5 },
      { name: "Bash", at: T + 12 },
    ]);
  });

  it("needs both the name and the start time", () => {
    recordLive([working("a", { last_tool: "Bash" })], T);
    recordLive([working("a", { last_tool_at: T + 5 })], T + 10);
    recordLive([working("a", { last_tool: "", last_tool_at: T + 15 })], T + 20);
    expect(pulse("a").tools).toEqual([]);
  });

  it("a tool that drops off the row and returns is not recorded twice", () => {
    recordLive([working("a", { last_tool: "Read", last_tool_at: T - 5 })], T);
    recordLive([working("a")], T + 10);
    recordLive([working("a", { last_tool: "Read", last_tool_at: T - 5 })], T + 20);
    expect(pulse("a").tools).toEqual([{ name: "Read", at: T - 5 }]);
  });
});

describe("pulse bounds", () => {
  it("holds 120 spans per session and drops the oldest", () => {
    for (let i = 0; i < 130; i++) recordLive([i % 2 === 0 ? working("a") : lv("a")], T + i);
    const p = pulse("a");
    expect(p.spans).toHaveLength(120);
    // Span k began at T + k (the first at T - 10); ten were dropped.
    expect(p.spans[0]).toEqual({ run: "working", from: T + 10, to: T + 11 });
    expect(p.spans[119]).toEqual({ run: "idle", from: T + 129, to: T + 129 });
    expect(p.since).toBe(T + 10);
  });

  it("holds 240 context points and 240 cost points per session and drops the oldest", () => {
    for (let i = 0; i < 250; i++) {
      recordLive([working("a", { status: { context_pct: i, cost_usd: i * 2 } })], T + i);
    }
    const p = pulse("a");
    expect(p.ctx).toHaveLength(240);
    expect(p.ctx[0]).toEqual({ t: T + 10, v: 10 });
    expect(p.ctx[239]).toEqual({ t: T + 249, v: 249 });
    expect(p.cost).toHaveLength(240);
    expect(p.cost[0]).toEqual({ t: T + 10, v: 20 });
    expect(p.cost[239]).toEqual({ t: T + 249, v: 498 });
  });

  it("holds 32 tools per session and drops the oldest", () => {
    for (let i = 0; i < 40; i++) recordLive([working("a", { last_tool: `t${i}`, last_tool_at: T + i })], T + i);
    const p = pulse("a");
    expect(p.tools).toHaveLength(32);
    expect(p.tools[0]).toEqual({ name: "t8", at: T + 8 });
    expect(p.tools[31]).toEqual({ name: "t39", at: T + 39 });
  });

  it("keeps a session that left the rows, then drops it after two untouched hours", () => {
    recordLive([working("gone"), working("here")], T);
    recordLive([working("here")], T + 7199);
    expect(pulse("gone").spans).toEqual([{ run: "working", from: T - 10, to: T }]);
    const l = listen();
    recordLive([], T + 7200);
    l.stop();
    expect(getPulse("gone")).toBeNull();
    expect(getPulse("here")).not.toBeNull();
    expect(l.calls()).toBe(1);
  });

  it("a session that returns before the two hours keeps its history", () => {
    recordLive([working("a")], T);
    recordLive([], T + 7000);
    recordLive([working("a")], T + 7100);
    recordLive([], T + 14_000);
    expect(pulse("a").spans).toEqual([{ run: "working", from: T - 10, to: T + 7100 }]);
  });

  it("holds 64 sessions and drops the least recently touched first", () => {
    for (let i = 0; i < 64; i++) recordLive([working(`s${i}`)], T + i);
    // s0 is seen again, so s1 is now the least recently touched.
    recordLive([working("s0")], T + 64);
    recordLive([working("s64")], T + 65);
    expect(getPulse("s1")).toBeNull();
    expect(getPulse("s0")).not.toBeNull();
    expect(getPulse("s2")).not.toBeNull();
    expect(getPulse("s64")).not.toBeNull();
    recordLive([working("s65"), working("s66")], T + 66);
    expect(getPulse("s2")).toBeNull();
    expect(getPulse("s3")).toBeNull();
    expect(getPulse("s4")).not.toBeNull();
  });

  it("a live list longer than the cap keeps the same sessions' history from poll to poll", () => {
    const rows = Array.from({ length: 70 }, (_, i) => working(`s${i}`));
    recordLive(rows, T);
    recordLive(rows, T + 10);
    recordLive(rows, T + 20);
    const held = rows.filter((r) => getPulse(r.session_id) !== null).map((r) => r.session_id);
    expect(held).toHaveLength(64);
    for (const sid of held) expect(pulse(sid).spans).toEqual([{ run: "working", from: T - 10, to: T + 20 }]);
  });
});

describe("pulse snapshots", () => {
  it("returns the same object until that session's data changes", () => {
    recordLive([working("a"), working("b")], T);
    const a1 = pulse("a");
    expect(getPulse("a")).toBe(a1);
    // The identical answer at the same second changes nothing.
    recordLive([working("a"), working("b")], T);
    expect(getPulse("a")).toBe(a1);
    // Another session changing does not disturb this one.
    recordLive([lv("b")], T + 10);
    expect(getPulse("a")).toBe(a1);
    recordLive([working("a")], T + 20);
    const a2 = pulse("a");
    expect(a2).not.toBe(a1);
    expect(getPulse("a")).toBe(a2);
  });

  it("a span that only grows past what is drawn keeps the snapshot; anything else renews it", () => {
    const row = working("a", { status: { context_pct: 10 } });
    recordLive([row], T);
    const drawn = getPulse("a", T);
    recordLive([row], T + 10);
    recordLive([row], T + 20);
    expect(getPulse("a", T)).toBe(drawn);
    // The window's end moved past the snapshot: it catches up, and stands again from there.
    const later = getPulse("a", T + 5);
    expect(later?.spans).toEqual([{ run: "working", from: T - 10, to: T + 20 }]);
    recordLive([row], T + 30);
    expect(getPulse("a", T + 5)).toBe(later);
    // A reader that names no end always gets the whole of it.
    expect(pulse("a").spans.at(-1)?.to).toBe(T + 30);

    // A new value is drawn at once, and brings the grown span along.
    recordLive([working("a", { status: { context_pct: 11 } })], T + 40);
    const value = getPulse("a", T);
    expect(value?.ctx.at(-1)).toEqual({ t: T + 40, v: 11 });
    expect(value?.spans.at(-1)?.to).toBe(T + 40);
    // So is a new state, also one that began after polls which only grew the span.
    recordLive([working("a", { status: { context_pct: 11 } })], T + 50);
    recordLive([lv("a", { since_unix: T + 55, status: { context_pct: 11 } })], T + 60);
    expect(getPulse("a", T)?.spans).toEqual([
      { run: "working", from: T - 10, to: T + 55 },
      { run: "idle", from: T + 55, to: T + 60 },
    ]);
  });

  it("a snapshot already handed out is never altered", () => {
    recordLive([working("a", { status: { context_pct: 10 }, last_tool: "Bash", last_tool_at: T - 1 })], T);
    const first = pulse("a");
    recordLive([working("a", { status: { context_pct: 20 }, last_tool: "Edit", last_tool_at: T + 5 })], T + 10);
    recordLive([lv("a")], T + 20);
    expect(first).toEqual({
      since: T - 10,
      spans: [{ run: "working", from: T - 10, to: T }],
      ctx: [{ t: T, v: 10 }],
      cost: [],
      tools: [{ name: "Bash", at: T - 1 }],
    });
    expect(pulse("a").spans).toHaveLength(2);
    expect(pulse("a").ctx).toHaveLength(2);
    expect(pulse("a").tools).toHaveLength(2);
  });

  it("a series that did not change keeps its array across snapshots", () => {
    recordLive([working("a", { status: { context_pct: 10, cost_usd: 1 }, last_tool: "Bash", last_tool_at: T - 1 })], T);
    const p1 = pulse("a");
    recordLive(
      [working("a", { status: { context_pct: 10, cost_usd: 2 }, last_tool: "Bash", last_tool_at: T - 1 })],
      T + 10,
    );
    const p2 = pulse("a");
    expect(p2.spans).not.toBe(p1.spans);
    expect(p2.cost).not.toBe(p1.cost);
    expect(p2.ctx).toBe(p1.ctx);
    expect(p2.tools).toBe(p1.tools);
  });

  it("changes folded in before the first read are all in the first snapshot", () => {
    recordLive([working("a", { status: { context_pct: 10 } })], T);
    recordLive([working("a", { status: { context_pct: 30 } })], T + 10);
    expect(pulse("a")).toEqual({
      since: T - 10,
      spans: [{ run: "working", from: T - 10, to: T + 10 }],
      ctx: [
        { t: T, v: 10 },
        { t: T + 10, v: 30 },
      ],
      cost: [],
      tools: [],
    });
  });

  it("a reset forgets every session", () => {
    recordLive([working("a")], T);
    __resetPulse();
    expect(getPulse("a")).toBeNull();
    recordLive([lv("a")], T + 10);
    expect(pulse("a").spans).toEqual([{ run: "idle", from: T - 10, to: T + 10 }]);
  });
});

describe("pulse notifications", () => {
  it("notifies once for a call that changed several sessions and series", () => {
    const l = listen();
    recordLive(
      [
        working("a", { status: { context_pct: 10, cost_usd: 1 }, last_tool: "Bash", last_tool_at: T - 1 }),
        working("b"),
        lv("c"),
      ],
      T,
    );
    expect(l.calls()).toBe(1);
    recordLive([working("a"), lv("b")], T + 10);
    expect(l.calls()).toBe(2);
    l.stop();
  });

  it("stays silent when nothing changed", () => {
    const rows = [working("a", { status: { context_pct: 10, cost_usd: 1 }, last_tool: "Bash", last_tool_at: T - 1 })];
    recordLive(rows, T);
    const l = listen();
    recordLive(rows, T);
    recordLive([], T);
    recordLive([], T + 10);
    expect(l.calls()).toBe(0);
    l.stop();
  });

  it("the same data at a later second is a change (the open span grew)", () => {
    const rows = [working("a")];
    recordLive(rows, T);
    const l = listen();
    recordLive(rows, T + 10);
    expect(l.calls()).toBe(1);
    l.stop();
  });

  it("notifies every listener, and none after it unsubscribed", () => {
    const one = listen();
    const two = listen();
    recordLive([working("a")], T);
    one.stop();
    recordLive([working("a")], T + 10);
    expect(one.calls()).toBe(1);
    expect(two.calls()).toBe(2);
    two.stop();
  });

  it("a snapshot read inside a listener already holds the change", () => {
    let seen: number | undefined;
    const stop = subscribePulse(() => {
      seen = getPulse("a")?.spans.at(-1)?.to;
    });
    recordLive([working("a")], T);
    recordLive([working("a")], T + 10);
    stop();
    expect(seen).toBe(T + 10);
  });
});
