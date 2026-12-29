// @vitest-environment jsdom
//
// "Who used it" as it is drawn: what each switch asks the daemon for, the words of a row, and where
// its name leads.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { UsageBySessionReply } from "../../api/generated/UsageBySessionReply";
import type { UsageLimitsReply } from "../../api/generated/UsageLimitsReply";
import type { HubRow } from "../hub/termHub";
import { PlanLimitsStrip } from "./PlanLimits";

const NOW = Math.floor(Date.now() / 1000);
const plan = (provider: string) => ({
  provider,
  account: null,
  windows: [
    { window: "5h", label: "5 hours", shared: true, used_pct: 40, resets_at: NOW + 3600, fetched_at: NOW, source: "omp" as const, status: "ok" as const },
  ],
});
const limits = (...providers: string[]): UsageLimitsReply => ({ checked_at: NOW, reason: null, plans: providers.map(plan) });
const tokens = (total: number) => ({ input: 0, output: total, cache_read: 0, cache_write: 0, total });
const USED: UsageBySessionReply = {
  window: "5h",
  from: NOW - 18_000,
  as_of: NOW,
  provider: null,
  tokens: tokens(3_000_000),
  cost_usd: 2,
  providers: [{ provider: "anthropic", tokens: 3_000_000 }],
  projects: [{ project: "-w-alpha", label: "alpha", sessions: 2, tokens: tokens(3_000_000), share_pct: 100, cost_usd: 2 }],
  projects_total: 1,
  sessions: [
    { session_id: "s-live", name: "Stored name", project: "alpha", harness: "omp", models: [{ model: "m-1", provider: "anthropic", tokens: 2_000_000 }], tokens: tokens(2_000_000), share_pct: 66.7, cost_usd: 2, last_at: NOW },
    { session_id: "s-done", name: "Done one", project: "alpha", harness: "claude", models: [], tokens: tokens(1_000_000), share_pct: 33.3, cost_usd: null, last_at: NOW },
  ],
  sessions_total: 5,
  not_covered: { no_figures: [], waiting: 0, running: 1, older_left_out: false, unread: 0, workflow_agents_since: null, workflow_agents_waiting: 0 },
};
// The strip reads a terminal's id, session, name and whether it has ended; the rest is not its business.
const TERMS = [{ term: { id: "abcd1234", session_id: "s-live", pane_dead: false }, tier: "idle", title: "My name" }] as unknown as HubRow[];

let asked: string[];
let strip: UsageLimitsReply;
let used: { status: number; body: unknown };

beforeEach(() => {
  localStorage.clear();
  asked = [];
  strip = limits("anthropic", "openai-codex");
  used = { status: 200, body: USED };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL) => {
      const url = String(input);
      if (url === "/api/usage-limits") return new Response(JSON.stringify(strip), { status: 200 });
      asked.push(url.replace("/api/usage-by-session?", ""));
      return new Response(JSON.stringify(used.body), { status: used.status });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const show = () =>
  render(
    <MemoryRouter>
      <QueryClientProvider client={new QueryClient()}>
        <PlanLimitsStrip now={NOW * 1000} rows={TERMS} />
      </QueryClientProvider>
    </MemoryRouter>,
  );
const pick = (name: string): boolean => fireEvent.click(within(screen.getByTestId("who-used")).getByRole("button", { name }));

describe("WhoUsed", () => {
  it("asks for nothing until it is opened, then for the plan it was opened from", async () => {
    show();
    const door = await screen.findByTestId("plan-limits-who");
    expect(asked).toEqual([]);
    fireEvent.click(door);
    await screen.findByTestId("who-used-rows");
    expect(asked).toEqual(["window=5h"]);
    expect(screen.getByTestId("who-used").textContent).toContain("The shares are a guide.");
    // The list of all limits has a door per plan.
    fireEvent.click(screen.getByTestId("plan-limits-toggle"));
    fireEvent.click(screen.getAllByTestId("plan-limits-who-plan")[1]);
    await waitFor(() => expect(asked).toEqual(["window=5h", "window=5h&provider=openai-codex"]));
    await screen.findByTestId("who-used-rows");
    pick("7 days");
    await waitFor(() => expect(asked[2]).toBe("window=7d&provider=openai-codex"));
    pick("All plans");
    await waitFor(() => expect(asked[3]).toBe("window=7d"));
  });

  it("opens on the one plan of a strip that has one", async () => {
    strip = limits("anthropic");
    show();
    fireEvent.click(await screen.findByTestId("plan-limits-who"));
    await waitFor(() => expect(asked).toEqual(["window=5h&provider=anthropic"]));
  });

  it("says a session's tokens in words and leads to its terminal, or to its page", async () => {
    show();
    fireEvent.click(await screen.findByTestId("plan-limits-who"));
    await screen.findByTestId("who-used-rows");
    const [live, done] = screen.getAllByTestId("who-used-row");
    expect(within(live).getByRole("link", { name: "My name" }).getAttribute("href")).toBe("/terminals/abcd1234");
    expect(live.textContent).toContain("2 M tokens, 67%");
    expect(live.textContent).toContain("cost $2.00");
    expect(within(done).getByRole("link", { name: "Done one" }).getAttribute("href")).toBe("/sessions/s-done");
    expect(done.textContent).not.toContain("cost $");
    expect(screen.getByTestId("who-used").textContent).toContain("And 3 sessions with less.");
    expect(screen.getByTestId("who-used-left-out").textContent).toContain("1 session at work now");
    pick("Projects");
    expect(screen.getAllByTestId("who-used-row").map((r) => r.dataset.project)).toEqual(["-w-alpha"]);
    expect(asked).toEqual(["window=5h"]);
  });

  it("says why there is nothing, and gives the focus back when it closes", async () => {
    used = { status: 404, body: {} };
    show();
    const door = await screen.findByTestId("plan-limits-who");
    fireEvent.click(door);
    await waitFor(() => expect(screen.getByTestId("who-used-answer").textContent).toContain("older than this page"));
    fireEvent.click(screen.getByTestId("who-used-close"));
    expect(screen.queryByTestId("who-used")).toBeNull();
    expect(document.activeElement).toBe(door);
  });
});
