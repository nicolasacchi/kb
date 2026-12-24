// TERMUI — the Now tab's graphic model: the ribbon's window and shares, the
// fallback order of the context and cost readings, the capture-backed bars and
// meters, and the rule that nothing unknown or unusable reaches a chart.
import { describe, expect, it } from "vitest";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { SessionCard } from "../../../api/sessions";
import type { PulseSeries, PulseSpan } from "../../pulse/pulseStore";
import { CAPTURE_FRESH, LIVE_FRESH } from "./nowModel";
import { buildPulseView, type PulseView } from "./pulseView";

const NOW = 1_700_000_000;

const pulse = (over: Partial<PulseSeries> = {}): PulseSeries => ({ since: NOW - 600, spans: [], ctx: [], cost: [], tools: [], ...over });

const row = (status: Record<string, unknown> = {}): LiveStatusRow =>
  ({ session_id: "s", harness: "claude", state: "working", blocked: false, since_unix: NOW - 10, status }) as unknown as LiveStatusRow;

const TIME = {
  wall_secs: 100, active_secs: 50, turns_timed: 1, turn_mean_secs: 5, turn_median_secs: 4, turn_max_secs: 10, turn_source: "timestamps",
  wait_secs: 20, wait_gaps: 1, wait_median_secs: 20, wait_gaps_excluded: 0, pending_ask: false, clock_regressions: 0,
};
const STATS = {
  input_tokens: 12_345, output_tokens: 20, cache_read_tokens: 1_200_000, cache_write_tokens: 40, cache_hit_ratio: 0.5,
  turns: 2, tool_calls: 3, assistant_messages: 4, usage_conflicts: 0, usage_schema_unknown: 0,
  context_tokens: 20_000, cost_usd: null, cost_reported_at: null, time: TIME,
};

const card = (stats: Record<string, unknown> = {}, time: Record<string, unknown> = {}, lane: Record<string, unknown> = {}): SessionCard =>
  ({ stats: { available: true, stats: { ...STATS, ...stats, time: { ...TIME, ...time } }, ...lane } }) as unknown as SessionCard;

const view = (i: { pulse?: PulseSeries | null; row?: LiveStatusRow | null; card?: SessionCard | null }): PulseView =>
  buildPulseView({ pulse: i.pulse ?? null, row: i.row ?? null, card: i.card ?? null, nowUnix: NOW });

const sum = (ns: readonly number[]): number => ns.reduce((a, b) => a + b, 0);

describe("the state ribbon", () => {
  it("shows at most the last 30 minutes and counts only the time inside that window", () => {
    const v = view({
      pulse: pulse({
        since: NOW - 3600,
        spans: [
          { run: "idle", from: NOW - 3600, to: NOW - 900 },
          { run: "working", from: NOW - 900, to: NOW },
        ],
      }),
    });
    expect(v.ribbon).toMatchObject({ from: NOW - 1800, to: NOW, window: "last 30m", fresh: "30m, as seen by this browser" });
    expect(v.ribbon?.shares.map((s) => s.text)).toEqual(["working 50%", "idle 50%"]);
    expect(v.ribbon?.label).toBe("Run state over the last 30m: working 50%, idle 50%");
  });

  it("starts where the observation began when that is inside the 30 minutes", () => {
    const v = view({ pulse: pulse({ since: NOW - 720, spans: [{ run: "working", from: NOW - 720, to: NOW }] }) });
    expect(v.ribbon).toMatchObject({ from: NOW - 720, to: NOW, window: "last 12m" });
  });

  it("is never narrower than 5 minutes, and a share is of the OBSERVED time", () => {
    const v = view({ pulse: pulse({ since: NOW - 60, spans: [{ run: "working", from: NOW - 60, to: NOW }] }) });
    expect(v.ribbon).toMatchObject({ from: NOW - 300, to: NOW, window: "last 5m" });
    expect(v.ribbon?.shares).toEqual([{ run: "working", pct: 100, text: "working 100%" }]);
  });

  it("says how much time is drawn, not how wide the window is: a gap and the empty start are not covered", () => {
    const short = view({ pulse: pulse({ since: NOW - 40, spans: [{ run: "working", from: NOW - 40, to: NOW }] }) });
    expect(short.ribbon).toMatchObject({ window: "last 5m", fresh: "40s, as seen by this browser" });
    const gap = view({
      pulse: pulse({
        since: NOW - 1200,
        spans: [
          { run: "idle", from: NOW - 1200, to: NOW - 900 },
          { run: "working", from: NOW - 300, to: NOW },
        ],
      }),
    });
    expect(gap.ribbon).toMatchObject({ window: "last 20m", fresh: "10m, as seen by this browser" });
  });

  it("rounds shares so they sum to 100, in attention order", () => {
    const v = view({
      pulse: pulse({
        since: NOW - 300,
        spans: [
          { run: "working", from: NOW - 300, to: NOW - 200 },
          { run: "idle", from: NOW - 200, to: NOW - 100 },
          { run: "needs", from: NOW - 100, to: NOW },
        ],
      }),
    });
    const shares = v.ribbon?.shares ?? [];
    expect(shares.map((s) => s.run)).toEqual(["needs", "working", "idle"]);
    expect(sum(shares.map((s) => s.pct))).toBe(100);
    expect(shares.map((s) => s.text)).toEqual(["needs you 34%", "working 33%", "idle 33%"]);
  });

  it("sums to 100 for awkward splits", () => {
    for (const cuts of [[7, 11, 13], [1, 1, 1, 4], [977, 13, 7, 3], [333, 333, 334], [1, 999]]) {
      const runs = ["working", "idle", "needs", "stalled"] as const;
      let at = NOW - sum(cuts);
      const spans = cuts.map((d, i) => {
        const span: PulseSpan = { run: runs[i] ?? "idle", from: at, to: at + d };
        at += d;
        return span;
      });
      const shares = view({ pulse: pulse({ since: NOW - sum(cuts), spans }) }).ribbon?.shares ?? [];
      expect(sum(shares.map((s) => s.pct)), cuts.join("/")).toBe(100);
      expect(shares.every((s) => Number.isInteger(s.pct) && s.pct >= 0), cuts.join("/")).toBe(true);
    }
  });

  it("a state that was observed never reads 0%", () => {
    const v = view({
      pulse: pulse({
        since: NOW - 1000,
        spans: [
          { run: "working", from: NOW - 1000, to: NOW - 3 },
          { run: "needs", from: NOW - 3, to: NOW },
        ],
      }),
    });
    expect(v.ribbon?.shares).toEqual([
      { run: "needs", pct: 1, text: "needs you 1%" },
      { run: "working", pct: 99, text: "working 99%" },
    ]);
  });

  it("is absent with no span, or with none inside the window", () => {
    expect(view({ pulse: pulse() }).ribbon).toBeNull();
    expect(view({ pulse: pulse({ since: NOW - 7200, spans: [{ run: "idle", from: NOW - 7200, to: NOW - 3600 }] }) }).ribbon).toBeNull();
    expect(view({}).ribbon).toBeNull();
  });
});

describe("context", () => {
  const seen = pulse({
    ctx: [
      { t: NOW - 300, v: 30 },
      { t: NOW - 120, v: 55 },
    ],
  });

  it("prefers the live reading, then the last observed point, and is otherwise absent", () => {
    const live = view({ row: row({ context_pct: 42 }), pulse: seen }).context;
    expect(live).toMatchObject({ pct: 42, text: "Context 42%", inside: "42%", fresh: LIVE_FRESH, nearLimit: false, tone: "accent" });

    const fallback = view({ row: row({ context_pct: Number.NaN }), pulse: seen }).context;
    expect(fallback).toMatchObject({ pct: 55, text: "Context 55%", fresh: "last reported 2m ago" });
    expect(view({ row: row({ context_pct: -4 }), pulse: seen }).context?.pct).toBe(55);

    // The card's token count is not turned into a percentage here.
    expect(view({ row: row(), card: card() }).context).toBeNull();
  });

  it("draws a trend only from two or more usable points", () => {
    expect(view({ pulse: seen }).context).toMatchObject({ spark: [30, 55], sparkLabel: "Context trend, 30% to 55% over 3m" });
    expect(view({ pulse: pulse({ ctx: [{ t: NOW - 5, v: 30 }] }) }).context?.spark).toBeNull();
    const dirty = pulse({
      ctx: [
        { t: NOW - 90, v: Number.NaN },
        { t: NOW - 60, v: 10 },
        { t: NOW - 30, v: -5 },
        { t: NOW, v: 20 },
      ],
    });
    expect(view({ pulse: dirty }).context?.spark).toEqual([10, 20]);
  });

  it("says near the limit from 90 up, and warns before that", () => {
    expect(view({ row: row({ context_pct: 90 }) }).context).toMatchObject({ nearLimit: true, tone: "err", label: "Context 90%, near the limit" });
    expect(view({ row: row({ context_pct: 89 }) }).context).toMatchObject({ nearLimit: false, tone: "warn", label: "Context 89%" });
  });
});

describe("cost", () => {
  it("prefers the live figure, then the captured one from an available stats lane", () => {
    expect(view({ row: row({ cost_usd: 1.25 }), card: card({ cost_usd: 9 }) }).cost).toMatchObject({ text: "Cost $1.25", fresh: LIVE_FRESH });
    expect(view({ row: row(), card: card({ cost_usd: 0.5 }) }).cost).toMatchObject({ text: "Cost $0.50", fresh: CAPTURE_FRESH });
    expect(view({ row: row(), card: card({ cost_usd: 0.5 }, {}, { available: false }) }).cost).toBeNull();
    expect(view({ row: row(), card: card({ cost_usd: Number.NaN }) }).cost).toBeNull();
    expect(view({ row: row(), card: card() }).cost).toBeNull();
  });

  const series = (points: [number, number][]): PulseSeries => pulse({ cost: points.map(([t, v]) => ({ t, v })) });

  it("extrapolates an hourly rate only from a series of a minute or more that grew", () => {
    const grew = view({ row: row({ cost_usd: 2 }), pulse: series([[NOW - 1800, 1], [NOW - 900, 1.2], [NOW, 2]]) }).cost;
    expect(grew).toMatchObject({ rate: "about $2.00 per hour", spark: [1, 1.2, 2], sparkLabel: "Cost trend, $1.00 to $2.00 over 30m" });

    const short = view({ row: row({ cost_usd: 2 }), pulse: series([[NOW - 30, 1], [NOW, 2]]) }).cost;
    expect(short?.rate).toBeNull();
    expect(short?.spark).toEqual([1, 2]);

    expect(view({ row: row({ cost_usd: 1 }), pulse: series([[NOW - 600, 1], [NOW, 1]]) }).cost?.rate).toBeNull();
    expect(view({ row: row({ cost_usd: 1 }), pulse: series([[NOW - 600, 2], [NOW, 1]]) }).cost?.rate).toBeNull();
    expect(view({ row: row({ cost_usd: 1 }), pulse: series([[NOW, 1]]) }).cost).toMatchObject({ rate: null, spark: null });
  });
});

describe("the capture-backed blocks", () => {
  it("splits wall time into working, waiting and the rest, worded as durations", () => {
    const t = view({ card: card({}, { wall_secs: 5400, active_secs: 3000, wait_secs: 600 }) }).time;
    expect(t?.segments.map((s) => [s.id, s.value, s.tone, s.word, s.text])).toEqual([
      ["active", 3000, "ok", "Agent working", "50m"],
      ["wait", 600, "warn", "Waiting for you", "10m"],
      ["other", 1800, "mute", "Other", "30m"],
    ]);
    expect(t?.label).toBe("Time split: Agent working 50m, Waiting for you 10m, Other 30m");
    expect(t?.fresh).toBe(CAPTURE_FRESH);
  });

  it("the rest is never negative, and unknown figures are left out", () => {
    const over = view({ card: card({}, { wall_secs: 100, active_secs: 80, wait_secs: 40 }) }).time;
    expect(over?.segments.map((s) => s.id)).toEqual(["active", "wait"]);
    const noWall = view({ card: card({}, { wall_secs: null, active_secs: 80, wait_secs: null }) }).time;
    expect(noWall?.segments.map((s) => [s.id, s.value])).toEqual([["active", 80]]);
    expect(view({ card: card({}, { wall_secs: null, active_secs: null, wait_secs: null }) }).time).toBeNull();
    expect(view({ card: card({}, { wall_secs: -50, active_secs: Number.NaN, wait_secs: -1 }) }).time).toBeNull();
  });

  it("lists the token kinds that were counted and the cache hit ratio", () => {
    const t = view({ card: card() }).tokens;
    expect(t?.segments.map((s) => [s.id, s.value, s.tone, s.word, s.text])).toEqual([
      ["input", 12_345, "accent", "Input", "12.3K"],
      ["output", 20, "ok", "Output", "20"],
      ["cache_read", 1_200_000, "mute", "Cache read", "1.2M"],
      ["cache_write", 40, "warn", "Cache write", "40"],
    ]);
    expect(t?.cacheHit).toMatchObject({ value: 50, label: "Cache hit 50%" });
    const bare = view({ card: card({ output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0, cache_hit_ratio: null }) }).tokens;
    expect(bare?.segments.map((s) => s.id)).toEqual(["input"]);
    expect(bare?.cacheHit).toBeNull();
  });

  it("scales turn times to the longest and counts turns and tool calls", () => {
    const t = view({ card: card() }).turns;
    expect(t?.meters.map((m) => [m.id, m.value, m.text, m.label])).toEqual([
      ["mean", 50, "5s", "Mean turn 5s"],
      ["median", 40, "4s", "Median turn 4s"],
      ["max", 100, "10s", "Max turn 10s"],
    ]);
    expect(t?.counts).toBe("2 turns · 3 tool calls");
    const one = view({ card: card({ turns: 1, tool_calls: 1 }, { turn_mean_secs: null, turn_median_secs: null, turn_max_secs: null }) }).turns;
    expect(one).toMatchObject({ meters: [], counts: "1 turn · 1 tool call" });
  });

  it("are absent when the stats lane is unavailable or the card is missing", () => {
    for (const c of [card({}, {}, { available: false, reason: "no capture" }), card({}, {}, { stats: undefined }), null]) {
      const v = view({ card: c });
      expect([v.time, v.tokens, v.turns]).toEqual([null, null, null]);
    }
  });
});

describe("the tool trail", () => {
  it("names every start with its age and the newest in words", () => {
    const v = view({
      pulse: pulse({
        tools: [
          { name: "Read", at: NOW - 300 },
          { name: "Bash", at: NOW - 120 },
        ],
      }),
    });
    expect(v.tools?.ticks.map((t) => t.label)).toEqual(["Read, 5m ago", "Bash, 2m ago"]);
    expect(v.tools?.last).toBe("Last tool started: Bash, 2m ago");
    expect(v.tools?.label).toBe("Tool trail, oldest first: 2 tool starts, latest Bash, 2m ago");
    // From the oldest tick drawn to now.
    expect(v.tools?.fresh).toBe("5m, as seen by this browser");
  });

  it("keeps tick ids unique and words a start under a minute old as just now", () => {
    const v = view({
      pulse: pulse({
        tools: [
          { name: "Bash", at: NOW - 5 },
          { name: "Read", at: NOW - 6 },
          { name: "Bash", at: NOW - 5 },
        ],
      }),
    });
    const ids = v.tools?.ticks.map((t) => t.id) ?? [];
    expect(new Set(ids).size).toBe(3);
    expect(v.tools?.last).toBe("Last tool started: Bash, just now");
    expect(v.tools?.fresh).toBe("6s, as seen by this browser");
  });

  it("a trail that starts this second names no span", () => {
    expect(view({ pulse: pulse({ tools: [{ name: "Bash", at: NOW }] }) }).tools?.fresh).toBe("seen by this browser");
  });

  it("is absent with no tool start", () => {
    expect(view({ pulse: pulse() }).tools).toBeNull();
  });
});

describe("the whole view", () => {
  it("is empty when nothing reported anything", () => {
    const blank: PulseView = { ribbon: null, context: null, cost: null, time: null, tokens: null, turns: null, tools: null, empty: true };
    expect(view({})).toEqual(blank);
    expect(view({ pulse: pulse(), row: row(), card: card({}, {}, { available: false }) })).toEqual(blank);
  });

  it("is not empty once any one block has data", () => {
    expect(view({ row: row({ context_pct: 1 }) }).empty).toBe(false);
    expect(view({ card: card() }).empty).toBe(false);
  });

  it("hands the charts only finite, non-negative numbers whatever it is given", () => {
    const bad = [Number.NaN, Number.POSITIVE_INFINITY, -3];
    for (const x of bad) {
      const v = view({
        row: row({ context_pct: x, cost_usd: x }),
        card: card(
          { input_tokens: x, output_tokens: x, cache_read_tokens: 5, cache_write_tokens: x, cache_hit_ratio: x, cost_usd: x, turns: x, tool_calls: x },
          { wall_secs: x, active_secs: 9, wait_secs: x, turn_mean_secs: x, turn_median_secs: 2, turn_max_secs: x },
        ),
        pulse: pulse({
          ctx: [{ t: NOW - 60, v: x }, { t: NOW - 30, v: 10 }, { t: NOW, v: 20 }],
          cost: [{ t: NOW - 60, v: x }, { t: NOW, v: 1 }],
          tools: [{ name: "Bash", at: x }, { name: "Read", at: NOW - 1 }],
        }),
      });
      const numbers = [
        v.context?.pct,
        ...(v.context?.spark ?? []),
        ...(v.cost?.spark ?? []),
        ...(v.time?.segments.map((s) => s.value) ?? []),
        ...(v.tokens?.segments.map((s) => s.value) ?? []),
        v.tokens?.cacheHit?.value,
        ...(v.turns?.meters.map((m) => m.value) ?? []),
      ].filter((n): n is number => n !== undefined);
      expect(numbers.length, String(x)).toBeGreaterThan(0);
      expect(numbers.every((n) => Number.isFinite(n) && n >= 0), String(x)).toBe(true);
      expect(v.context?.pct, String(x)).toBe(20);
      expect(v.cost?.text, String(x)).toBe("Cost $1.00");
      expect(v.tools?.ticks.map((t) => t.label), String(x)).toEqual(["Read, just now"]);
    }
  });
});
