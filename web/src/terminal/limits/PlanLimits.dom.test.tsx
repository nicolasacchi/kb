// @vitest-environment jsdom
//
// The plan limits as they are drawn: the strip in each of its states, the launch dialog's line, and
// what the terminal header asks for.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import type { UsageLimitsReply } from "../../api/generated/UsageLimitsReply";
import type { UsageWindow } from "../../api/generated/UsageWindow";
import { LaunchPlanLimit, PlanLimitsStrip } from "./PlanLimits";
import { LIMITS_STALE_MS, useLimitChip } from "./useUsageLimits";

const NOW_MS = Math.floor(Date.now() / 1000) * 1000;
const NOW = NOW_MS / 1000;
const win = (o: Partial<UsageWindow> = {}): UsageWindow => ({
  window: "5h",
  label: "Claude 5 Hour",
  shared: true,
  used_pct: 40,
  resets_at: NOW + 3 * 3600,
  fetched_at: NOW,
  source: "omp",
  status: "ok",
  ...o,
});
const ALL: UsageLimitsReply = {
  checked_at: NOW,
  reason: null,
  plans: [
    { provider: "anthropic", account: null, windows: [win(), win({ window: "7d", label: "Claude 7 Day", used_pct: 84 })] },
    { provider: "openai-codex", account: null, windows: [win({ window: "7d", label: "7 days", used_pct: 100, status: "exhausted" })] },
    { provider: "a-new-one", account: null, windows: [win({ used_pct: 5, fetched_at: NOW - 3600 })] },
  ],
};

let answer: { status: number; body: unknown } | "hang";
let reads: number;

beforeEach(() => {
  localStorage.clear();
  reads = 0;
  answer = { status: 200, body: ALL };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL) => {
      expect(String(input)).toBe("/api/usage-limits");
      reads += 1;
      if (answer === "hang") return new Promise<Response>(() => {});
      return new Response(JSON.stringify(answer.body), { status: answer.status });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function wrapper(): (p: { children: ReactNode }) => ReactNode {
  const qc = new QueryClient();
  return ({ children }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}
const strip = () => render(<PlanLimitsStrip now={NOW_MS} />, { wrapper: wrapper() });
const lines = (within_: HTMLElement) =>
  within(within_)
    .getAllByTestId("plan-limit")
    .map((l) => [l.dataset.level, l.textContent]);

describe("PlanLimitsStrip", () => {
  it("shows each plan's fullest window: the level as a mark and in words, and the age of an old figure", async () => {
    strip();
    const got = lines(await screen.findByTestId("plan-limits"));
    expect(got.slice(0, 2)).toEqual([
      ["nearly", "Claude84% used, nearly fullresets in 3 h"],
      ["used-up", "Codexused upresets in 3 h"],
    ]);
    expect(got[2]?.[0]).toBe("ok");
    expect(got[2]?.[1]).toMatch(/^a-new-one5% usedresets in 3 has of /);
  });

  it("opens to all windows, each with its time, and reads again on Refresh", async () => {
    strip();
    const toggle = await screen.findByTestId("plan-limits-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    const all = screen.getByTestId("plan-limits-all");
    expect(toggle.getAttribute("aria-controls")).toBe(all.id);
    const got = lines(all);
    expect(got).toHaveLength(4);
    for (const [, text] of got) expect(text).toMatch(/as of .*\d\d:\d\d$/);
    expect(reads).toBe(1);
    fireEvent.click(within(all).getByTestId("plan-limits-refresh"));
    await waitFor(() => expect(reads).toBe(2));
  });

  it("says why there is nothing, and still shows what is known without omp", async () => {
    answer = { status: 200, body: { checked_at: null, reason: "not-installed", plans: [] } };
    strip();
    await waitFor(() => expect(screen.getByTestId("plan-limits").dataset.state).toBe("unavailable"));
    expect(screen.getByTestId("plan-limits").textContent).toContain("not installed on the host");
    cleanup();
    answer = { status: 200, body: { ...ALL, reason: "runner-too-old", plans: [ALL.plans[0]] } };
    strip();
    fireEvent.click(await screen.findByTestId("plan-limits-toggle"));
    expect(screen.getByTestId("plan-limits-all").textContent).toContain("Update kb-termd.");
    cleanup();
    answer = { status: 503, body: {} };
    strip();
    await waitFor(() => expect(screen.getByTestId("plan-limits").textContent).toContain("The daemon did not answer."));
  });

  it("draws nothing on an older daemon or when it is switched off", async () => {
    for (const a of [
      { status: 404, body: {} },
      { status: 200, body: { checked_at: null, reason: "off", plans: [] } },
    ]) {
      answer = a;
      reads = 0;
      const { container } = strip();
      await waitFor(() => expect(reads).toBe(1));
      await waitFor(() => expect(localStorage.length).toBe(0));
      expect(container.childElementCount).toBe(0);
      cleanup();
    }
  });

  it("keeps its place while it reads, once this browser has seen it", async () => {
    answer = "hang";
    const first = strip();
    expect(first.container.childElementCount).toBe(0);
    cleanup();
    answer = { status: 200, body: ALL };
    strip();
    await screen.findByTestId("plan-limits-toggle");
    cleanup();
    answer = "hang";
    strip();
    expect(screen.getByTestId("plan-limits").dataset.state).toBe("loading");
  });
});

describe("LaunchPlanLimit", () => {
  it("shows only the chosen agent's plan, and an empty line where nobody knows it", async () => {
    const view = render(<LaunchPlanLimit harness="claude" />, { wrapper: wrapper() });
    const line = await screen.findByTestId("launch-limit");
    expect(line.textContent).toMatch(/^Claude84% used, nearly full/);
    view.rerender(<LaunchPlanLimit harness="codex" />);
    expect(screen.getByTestId("launch-limit").textContent).toMatch(/^Codexused up/);
    view.rerender(<LaunchPlanLimit harness="omp" />);
    expect(screen.getByTestId("launch-limit").textContent).toBe("");
  });
});

describe("useLimitChip", () => {
  it("asks nothing while the plan is not known, then speaks for the provider the session names", async () => {
    const { result, rerender } = renderHook(({ p }: { p: string | undefined }) => useLimitChip("omp", p), {
      wrapper: wrapper(),
      initialProps: { p: undefined as string | undefined },
    });
    expect(result.current).toBeNull();
    expect(reads).toBe(0);
    rerender({ p: "openai-codex" });
    await waitFor(() => expect(result.current?.label).toMatch(/^Codex limit used up, resets /));
    rerender({ p: "a-new-one" });
    expect(result.current).toBeNull();
    expect(reads).toBe(1);
  });

  it("never reads again while the page is hidden", async () => {
    vi.useFakeTimers();
    let seen: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => seen });
    renderHook(() => useLimitChip("claude", undefined), { wrapper: wrapper() });
    await vi.advanceTimersByTimeAsync(10);
    expect(reads).toBe(1);
    seen = "hidden";
    await vi.advanceTimersByTimeAsync(3 * LIMITS_STALE_MS);
    expect(reads).toBe(1);
    seen = "visible";
    await vi.advanceTimersByTimeAsync(LIMITS_STALE_MS);
    expect(reads).toBe(2);
    Reflect.deleteProperty(document, "visibilityState");
  });
});
