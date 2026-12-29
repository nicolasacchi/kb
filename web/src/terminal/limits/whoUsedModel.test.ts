import { describe, expect, it } from "vitest";
import type { UsageBySessionReply } from "../../api/generated/UsageBySessionReply";
import type { UsageSessionRow } from "../../api/generated/UsageSessionRow";
import { amount, costWords, nameSessions, notCovered, planChoices, tokenWords, usedWords } from "./whoUsedModel";

const tokens = (total: number) => ({ input: total, output: 0, cache_read: 0, cache_write: 0, total });
const session = (session_id: string, name: string): UsageSessionRow => ({
  session_id,
  name,
  project: "alpha",
  harness: "omp",
  models: [],
  tokens: tokens(1),
  share_pct: 1,
  cost_usd: null,
  last_at: 0,
});
const REPLY: UsageBySessionReply = {
  window: "5h",
  from: 0,
  as_of: 0,
  provider: null,
  tokens: tokens(0),
  cost_usd: null,
  providers: [],
  projects: [],
  projects_total: 0,
  sessions: [],
  sessions_total: 0,
  not_covered: { no_figures: [], waiting: 0, running: 0, older_left_out: false, unread: 0, workflow_agents_since: null, workflow_agents_waiting: 0 },
};

describe("numbers in words", () => {
  it("keeps two digits and never says a thousand of a unit", () => {
    const said = [0, 950, 1000, 9_540, 12_400, 999_400, 999_600, 1_234_567, 34_000_000, 2_100_000_000].map(amount);
    expect(said).toEqual(["0", "950", "1 k", "9.5 k", "12 k", "999 k", "1 M", "1.2 M", "34 M", "2.1 B"]);
  });

  it("says a share beside the tokens, and a small one without a false zero", () => {
    expect(usedWords(tokens(1_234_567), 34.4)).toBe("1.2 M tokens, 34%");
    expect(usedWords(tokens(1), 0)).toBe("1 token, under 1%");
    expect(tokenWords(2)).toBe("2 tokens");
    expect([costWords(1.5), costWords(0.001)]).toEqual(["cost $1.50", "cost under $0.01"]);
  });
});

describe("nameSessions", () => {
  it("tells two sessions of one name apart, by the name their terminal goes by", () => {
    const rows = [session("0001-aaaaaa", "Fix it"), session("0001-bbbbbb", "Other"), session("0001-cccccc", "Alone")];
    const got = nameSessions(rows, new Map([["0001-bbbbbb", "Fix it"]]));
    expect(got.map((s) => [s.name, s.apart])).toEqual([
      ["Fix it", "aaaaaa"],
      ["Fix it", "bbbbbb"],
      ["Alone", null],
    ]);
  });
});

describe("notCovered", () => {
  it("names everything the figures leave out", () => {
    const reply: UsageBySessionReply = {
      ...REPLY,
      providers: [{ provider: null, tokens: 1500 }],
      not_covered: { no_figures: [{ harness: "codex", sessions: 3 }], waiting: 1, running: 2, older_left_out: true, unread: 1, workflow_agents_since: 1_767_225_600, workflow_agents_waiting: 4 },
    };
    const said = notCovered(reply, "anthropic");
    expect(said[0]).toMatch(/^2 sessions at work now/);
    expect(said[1]).toBe("1 session not counted yet.");
    expect(said[2]).toMatch(/^Sessions without figures: 3 of Codex\./);
    expect(said[3]).toMatch(/^1\.5 k tokens of a plan nobody named/);
    expect(said[6]).toMatch(/^Agents of workflows are counted since .*2026\. A session last stored before then lacks them\.$/);
    expect(said[7]).toBe("4 agents of workflows not counted yet, or not to their end.");
    expect(said).toHaveLength(9);
    // Under all plans those tokens are in the list.
    expect(notCovered(reply, null)).toHaveLength(8);
    expect(notCovered(REPLY, null)).toHaveLength(1);
  });
});

describe("planChoices", () => {
  it("offers all plans, the strip's, and those only the figures name, each once", () => {
    const reply = { ...REPLY, providers: [{ provider: "xai-oauth", tokens: 3 }, { provider: null, tokens: 2 }, { provider: "anthropic", tokens: 1 }] };
    const got = planChoices(["anthropic"], reply, "a-new-one");
    expect(got.map((c) => c.name)).toEqual(["All plans", "Claude", "Grok", "a-new-one"]);
    expect(got[0]?.provider).toBeNull();
  });
});
