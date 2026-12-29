import { afterEach, describe, expect, it, vi } from "vitest";
import { decodeUsageBySession, fetchUsageBySession, fetchUsageOfDay } from "./usageBySession";

const tokens = { input: 1, output: 2, cache_read: 3, cache_write: 4, total: 10 };
const reply = {
  window: "5h",
  from: 100,
  as_of: 200,
  provider: "anthropic",
  tokens,
  cost_usd: null,
  providers: [{ provider: null, tokens: 5 }],
  projects: [{ project: "-w-alpha", label: "alpha", sessions: 1, tokens, share_pct: 100, cost_usd: 0.5 }],
  projects_total: 1,
  sessions: [
    {
      session_id: "s-1",
      name: "One",
      project: "alpha",
      harness: "omp",
      models: [{ model: "m", provider: null, tokens: 10 }],
      tokens,
      share_pct: 100,
      cost_usd: null,
      last_at: 150,
    },
  ],
  sessions_total: 3,
  not_covered: { no_figures: [{ harness: "grok", sessions: 2 }], waiting: 1, running: 2, older_left_out: true, unread: 0, workflow_agents_since: 1_767_225_600, workflow_agents_waiting: 4 },
};

afterEach(() => vi.unstubAllGlobals());

describe("decodeUsageBySession", () => {
  it("keeps a whole reply as it is", () => {
    expect(decodeUsageBySession(reply)).toEqual(reply);
  });

  it("reads the answer for one day", () => {
    expect(decodeUsageBySession({ ...reply, window: "day" })?.window).toBe("day");
  });

  it("drops a row it cannot show and keeps the rest", () => {
    const got = decodeUsageBySession({ ...reply, sessions: [{ name: "no id" }, reply.sessions[0], 7], not_covered: undefined });
    expect(got?.sessions).toEqual(reply.sessions);
    expect(got?.not_covered).toEqual({ no_figures: [], waiting: 0, running: 0, older_left_out: false, unread: 0, workflow_agents_since: null, workflow_agents_waiting: 0 });
  });

  it("is null for a body that is no reply", () => {
    for (const bad of [null, [], {}, { ...reply, window: "1y" }, { ...reply, tokens: 7 }]) expect(decodeUsageBySession(bad)).toBeNull();
  });
});

describe("fetchUsageBySession", () => {
  it("names the plan only when one is asked for, and is null on a daemon without the route", async () => {
    const asked: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      asked.push(url);
      return new Response("", { status: 404 });
    });
    expect(await fetchUsageBySession("5h", null)).toBeNull();
    expect(await fetchUsageBySession("7d", "openai-codex")).toBeNull();
    expect(await fetchUsageOfDay(100, 86_500)).toBeNull();
    expect(asked).toEqual([
      "/api/usage-by-session?window=5h",
      "/api/usage-by-session?window=7d&provider=openai-codex",
      "/api/usage-by-session?window=day&from=100&until=86500",
    ]);
  });
});
