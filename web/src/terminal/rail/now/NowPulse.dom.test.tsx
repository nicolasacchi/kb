// @vitest-environment jsdom
//
// TERMUI — the Now tab's graphic block through the real chart kit: which
// blocks draw for which data, what each chart is called, and the one line an
// unreported session shows.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, within } from "@testing-library/react";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { SessionCard } from "../../../api/sessions";
import type { PulseSeries } from "../../pulse/pulseStore";

/** Every number formatter built since before the block's modules were imported. */
const formatters = vi.hoisted(() => {
  const built: string[] = [];
  const real = Intl.NumberFormat;
  Object.defineProperty(Intl, "NumberFormat", {
    configurable: true,
    writable: true,
    value: new Proxy(real, {
      construct(target, args, self) {
        built.push(JSON.stringify(args));
        return Reflect.construct(target, args, self) as object;
      },
    }),
  });
  return built;
});
const pulseMock = vi.hoisted(() => ({ series: null as unknown, sids: [] as (string | undefined)[] }));
vi.mock("../../pulse/usePulse", () => ({
  usePulse: (sid: string | undefined) => {
    pulseMock.sids.push(sid);
    return pulseMock.series;
  },
}));

import { NowPulse } from "./NowPulse";

const NOW = 1_700_000_000;
const SID = "sid-1";
const BLOCKS = ["ribbon", "context", "cost", "time", "tokens", "turns", "tools"] as const;

const series = (over: Partial<PulseSeries> = {}): PulseSeries => ({
  since: NOW - 600,
  spans: [
    { run: "working", from: NOW - 600, to: NOW - 150 },
    { run: "needs", from: NOW - 150, to: NOW },
  ],
  ctx: [
    { t: NOW - 300, v: 30 },
    { t: NOW, v: 42 },
  ],
  cost: [
    { t: NOW - 1800, v: 0.25 },
    { t: NOW, v: 1.25 },
  ],
  tools: [
    { name: "Read", at: NOW - 300 },
    { name: "Bash", at: NOW - 120 },
  ],
  ...over,
});

const row = (status: Record<string, unknown> = {}): LiveStatusRow =>
  ({ session_id: SID, harness: "claude", state: "working", blocked: false, since_unix: NOW - 10, status }) as unknown as LiveStatusRow;

const card = (lane: Record<string, unknown> = {}): SessionCard =>
  ({
    stats: {
      available: true,
      stats: {
        input_tokens: 1000, output_tokens: 250, cache_read_tokens: 3000, cache_write_tokens: 0, cache_hit_ratio: 0.75,
        turns: 4, tool_calls: 9, assistant_messages: 4, usage_conflicts: 0, usage_schema_unknown: 0,
        context_tokens: 20_000, cost_usd: null, cost_reported_at: null,
        time: {
          wall_secs: 5400, active_secs: 3000, turns_timed: 4, turn_mean_secs: 30, turn_median_secs: 20, turn_max_secs: 60, turn_source: "timestamps",
          wait_secs: 600, wait_gaps: 2, wait_median_secs: 300, wait_gaps_excluded: 0, pending_ask: false, clock_regressions: 0,
        },
      },
      ...lane,
    },
  }) as unknown as SessionCard;

function mount(p: { row?: LiveStatusRow | null; card?: SessionCard | null } = {}) {
  return render(<NowPulse sid={SID} row={p.row ?? null} card={p.card ?? null} nowUnix={NOW} />);
}

const shown = (): string[] => BLOCKS.filter((b) => screen.queryByTestId(`pulse-${b}`) !== null);
const img = (name: string | RegExp): HTMLElement => screen.getByRole("img", { name });

beforeEach(() => {
  pulseMock.series = null;
  pulseMock.sids = [];
});
afterEach(cleanup);

describe("NowPulse", () => {
  it("draws every block for a session with history, live status and a capture, each saying how fresh it is", () => {
    pulseMock.series = series();
    mount({ row: row({ context_pct: 42, cost_usd: 1.25 }), card: card() });
    expect(screen.getByRole("region", { name: "Session pulse" })).toBe(screen.getByTestId("now-pulse"));
    expect(shown()).toEqual([...BLOCKS]);
    expect(pulseMock.sids.every((s) => s === SID)).toBe(true);
    expect(BLOCKS.map((b) => screen.getByTestId(`pulse-fresh-${b}`).textContent)).toEqual([
      "10m, as seen by this browser",
      "live, polled 10 s",
      "live, polled 10 s",
      "as of last capture",
      "as of last capture",
      "as of last capture",
      "5m, as seen by this browser",
    ]);
    expect(screen.queryByTestId("pulse-empty")).toBeNull();
  });

  // The page is opening while this block first draws: the number tables `Intl` loads would block it.
  it("neither its modules nor its drawing build an Intl number formatter", () => {
    pulseMock.series = series();
    mount({ row: row({ context_pct: 42, cost_usd: 1.25 }), card: card() });
    expect(shown()).toEqual([...BLOCKS]);
    expect(formatters).toEqual([]);
  });

  it("the ribbon is captioned with its window and the shares of observed time", () => {
    pulseMock.series = series();
    mount();
    expect(screen.getByTestId("pulse-window").textContent).toBe("last 10m");
    // The key under the ribbon: one swatch per state in the ribbon's own `data-run` vocabulary, words and shares as text.
    const key = within(screen.getByTestId("pulse-shares")).getAllByRole("listitem");
    expect(key.map((li) => li.textContent)).toEqual(["needs you 25%", "working 75%"]);
    expect(key.map((li) => li.getAttribute("data-run"))).toEqual(["needs", "working"]);
    expect(key.every((li) => li.querySelector('.kb-chart__swatch[aria-hidden="true"]') !== null)).toBe(true);
    expect(screen.getByTestId("pulse-shares").classList.contains("kb-chart")).toBe(true);
    const ribbon = img("Run state over the last 10m: needs you 25%, working 75%");
    expect([...ribbon.querySelectorAll(".kb-chart__seg")].map((r) => r.getAttribute("data-run"))).toEqual(["working", "needs"]);
  });

  it("context is a gauge with the number inside, a trend beside it and the words above", () => {
    pulseMock.series = series();
    mount({ row: row({ context_pct: 42 }) });
    const block = screen.getByTestId("pulse-context");
    expect(within(block).getByRole("heading").textContent).toBe("Context 42%");
    const ring = img("Context 42%");
    expect(ring.getAttribute("data-tone")).toBe("accent");
    expect(ring.querySelector("svg")?.getAttribute("width")).toBe("48");
    expect(within(ring).getByText("42%")).toBeTruthy();
    expect(block.contains(img("Context trend, 30% to 42% over 5m"))).toBe(true);
    expect(screen.queryByTestId("pulse-context-limit")).toBeNull();
  });

  it("context says near the limit in words from 90%, and draws no trend from a single reading", () => {
    pulseMock.series = series({ ctx: [{ t: NOW, v: 93 }] });
    mount({ row: row({ context_pct: 93 }) });
    expect(screen.getByTestId("pulse-context-limit").textContent).toBe("near the limit");
    expect(img("Context 93%, near the limit").getAttribute("data-tone")).toBe("err");
    expect(screen.queryByRole("img", { name: /Context trend/ })).toBeNull();
  });

  it("context falls back to the last observed reading and says when it was reported", () => {
    pulseMock.series = series();
    mount({ row: row() });
    expect(within(screen.getByTestId("pulse-context")).getByRole("heading").textContent).toBe("Context 42%");
    expect(screen.getByTestId("pulse-fresh-context").textContent).toBe("last reported just now");
  });

  it("cost shows the amount, its trend and an hourly rate", () => {
    pulseMock.series = series();
    mount({ row: row({ cost_usd: 1.25 }) });
    const block = screen.getByTestId("pulse-cost");
    expect(within(block).getByRole("heading").textContent).toBe("Cost $1.25");
    expect(block.contains(img("Cost trend, $0.25 to $1.25 over 30m"))).toBe(true);
    expect(screen.getByTestId("pulse-cost-rate").textContent).toBe("about $2.00 per hour");
  });

  it("cost without a series is the amount alone", () => {
    mount({ row: row({ cost_usd: 0.4 }) });
    expect(shown()).toEqual(["cost"]);
    expect(screen.queryByRole("img")).toBeNull();
    expect(screen.queryByTestId("pulse-cost-rate")).toBeNull();
  });

  it("context and cost share a row; a lone one spans the panel", () => {
    const both = mount({ row: row({ context_pct: 10, cost_usd: 1 }) });
    expect(screen.getByTestId("pulse-context").hasAttribute("data-wide")).toBe(false);
    expect(screen.getByTestId("pulse-cost").hasAttribute("data-wide")).toBe(false);
    both.unmount();
    mount({ row: row({ context_pct: 10 }) });
    expect(screen.getByTestId("pulse-context").hasAttribute("data-wide")).toBe(true);
  });

  it("the time split is a bar whose legend words each part as a duration", () => {
    mount({ card: card() });
    const block = screen.getByTestId("pulse-time");
    expect(block.contains(img("Time split: Agent working 50m, Waiting for you 10m, Other 30m"))).toBe(true);
    const items = within(block).getAllByRole("listitem");
    expect(items.map((li) => li.textContent)).toEqual(["Agent working 50m", "Waiting for you 10m", "Other 30m"]);
    expect(items.map((li) => li.getAttribute("data-tone"))).toEqual(["ok", "warn", "mute"]);
    expect([...block.querySelectorAll(".kb-chart__seg")].map((r) => r.getAttribute("data-tone"))).toEqual(["ok", "warn", "mute"]);
  });

  it("tokens are a bar with a legend of the counted kinds and a cache hit meter", () => {
    mount({ card: card() });
    const block = screen.getByTestId("pulse-tokens");
    expect(block.contains(img("Tokens: Input 1K, Output 250, Cache read 3K"))).toBe(true);
    expect(within(block).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Input 1K", "Output 250", "Cache read 3K"]);
    const meter = img("Cache hit 75%");
    expect(meter.querySelector(".kb-chart__fill")?.getAttribute("width")).toBe("75");
    expect(screen.getByTestId("pulse-meter-cache_hit").textContent).toBe("Cache hit75%");
  });

  it("turn times are three meters scaled to the longest, with the counts in words", () => {
    mount({ card: card() });
    const fill = (name: string): string | null | undefined => img(name).querySelector(".kb-chart__fill")?.getAttribute("width");
    expect(fill("Mean turn 30s")).toBe("50");
    expect(Number(fill("Median turn 20s"))).toBeCloseTo(33.33, 1);
    expect(fill("Max turn 1m")).toBe("100");
    expect(["mean", "median", "max"].map((m) => screen.getByTestId(`pulse-meter-${m}`).textContent)).toEqual(["Mean30s", "Median20s", "Max1m"]);
    expect(screen.getByTestId("pulse-turns-counts").textContent).toBe("4 turns · 9 tool calls");
  });

  it("the tool trail has one named tick per start and names the newest in text", () => {
    pulseMock.series = series({ spans: [], ctx: [], cost: [] });
    mount();
    expect(shown()).toEqual(["tools"]);
    const trail = img("Tool trail, oldest first: 2 tool starts, latest Bash, 2m ago");
    expect([...trail.querySelectorAll("title")].map((t) => t.textContent)).toEqual(["Read, 5m ago", "Bash, 2m ago"]);
    expect(screen.getByTestId("pulse-tools-last").textContent).toBe("Last tool started: Bash, 2m ago");
  });

  it("a tool name is a text node, never markup", () => {
    const evil = '<img src=x onerror="alert(1)">';
    pulseMock.series = series({ tools: [{ name: evil, at: NOW - 120 }] });
    const { container } = mount();
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("pulse-tools-last").textContent).toBe(`Last tool started: ${evil}, 2m ago`);
  });

  it("a block with no data is absent: capture only, history only, live status only", () => {
    const capture = mount({ card: card() });
    expect(shown()).toEqual(["time", "tokens", "turns"]);
    capture.unmount();

    pulseMock.series = series();
    const history = mount({ card: card({ available: false, reason: "no capture" }) });
    expect(shown()).toEqual(["ribbon", "context", "cost", "tools"]);
    history.unmount();

    pulseMock.series = null;
    mount({ row: row({ context_pct: 5 }) });
    expect(shown()).toEqual(["context"]);
  });

  it("shows one muted line when nothing at all has been reported", () => {
    mount({ row: row(), card: card({ available: false }) });
    const pulse = screen.getByRole("region", { name: "Session pulse" });
    expect(screen.getByTestId("pulse-empty").textContent).toBe("Charts fill in as this session reports");
    expect(pulse.children).toHaveLength(1);
    expect(shown()).toEqual([]);
    expect(screen.queryByRole("img")).toBeNull();
  });
});
