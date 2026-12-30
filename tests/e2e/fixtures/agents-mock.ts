// The agents routes of a terminal. The list (`GET /api/terms/{id}/agents`) and one agent's `/tail` are the daemon's own
// golden answers (crates/kb-server/tests/fixtures/agents); `/about`, `/asked` and `/steps` are written here after the
// examples of docs/http-api.md. SYNTHETIC content only.

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { Page } from "@playwright/test";
import { SID } from "./fake-tap.mjs";

type Json = Record<string, unknown>;

const golden = (name: string): Json =>
  JSON.parse(readFileSync(resolve(__dirname, "..", "..", "..", "crates", "kb-server", "tests", "fixtures", "agents", `${name}.json`), "utf8")) as Json;

/** One golden answer, about the session of the fake terminal. A new object on every call. */
export const agentsAnswer = (name: string): Json => ({ ...golden(name), session_id: SID });

/** The agent of that name in a list. */
export function agentOf(list: Json, label: string): Json {
  const runs = list.runs as { agents: Json[] }[];
  const hit = [...runs.flatMap((r) => r.agents), ...(list.direct as Json[])].find((a) => a.label === label);
  if (!hit) throw new Error(`no agent ${label}`);
  return hit;
}

const AS_OF = 1_800_000_000;
const ok = { available: true, as_of_unix: AS_OF, partial: false };

/** An agent that finished with fields: the request is longer than its first sentence. */
export const aboutFinished = (over: Json = {}): Json => ({
  schema: "kb-agent-about/1",
  ...ok,
  rev: "71-48213-9120",
  asked: {
    first: "Check the wire of the new route against the docs. Report every field that differs.",
    text: "Check the wire of the new route against the docs. Report every field that differs.\n\n## Files\n- docs/api.md\n- src/route.rs",
    cut: false,
    chars: 121,
    operator: { text: "make the agents easier to understand", cut: false },
    later: [],
    later_more: 0,
    after: [],
  },
  did: {
    steps: 73,
    groups: [
      { kind: "changed", count: 3, calls: 7, failed: 0 },
      { kind: "check", count: 5, calls: 5, failed: 1 },
      { kind: "commit", count: 2, calls: 2, failed: 0 },
      { kind: "read", count: 12, calls: 15, failed: 0 },
      { kind: "look", count: 31, calls: 31, failed: 2 },
      { kind: "command", count: 13, calls: 13, failed: 1 },
    ],
  },
  gave: {
    at_unix: AS_OF - 100,
    times: 1,
    worked_on: false,
    first: "Two fields differ from the docs.",
    fields: [
      { name: "summary", label: "Summary", value: { kind: "text", text: "Two fields differ from the docs." } },
      { name: "ready", label: "Ready", value: { kind: "flag", on: false } },
      { name: "open_points", label: "Open points", value: { kind: "list", items: ["rename the field", "add the limit"], more: 0 } },
      {
        name: "problems",
        label: "Problems",
        value: {
          kind: "records",
          records: [[{ name: "file", label: "File", value: { kind: "text", text: "src/route.rs" } }, { name: "line", label: "Line", value: { kind: "number", text: "42" } }]],
          more: 0,
        },
      },
    ],
    cut: false,
  },
  ...over,
});

/** An agent at work. */
export const aboutAtWork = (over: Json = {}): Json => {
  const { gave: _gave, ...rest } = aboutFinished();
  return { ...rest, rev: "90-20110-0", words: { at_unix: AS_OF - 50, text: "The routes are in one file. Now the tests." }, ...over };
};

/** One that a usage limit stopped. */
export const aboutLimit = (over: Json = {}): Json => {
  const { gave: _gave, ...rest } = aboutFinished();
  return { ...rest, rev: "77-9000-0", trouble: { why: "limit", at_unix: AS_OF - 300, text: "You have hit your weekly limit." }, ...over };
};

const STEPS: Json = {
  schema: "kb-agent-steps/1",
  ...ok,
  kind: "check",
  total: 2,
  more: 0,
  steps: [
    { n: 41, at_unix: AS_OF - 500, tool: "Bash", target: "cargo test -p demo", result: "failed", note: "Exit code 101" },
    { n: 52, at_unix: AS_OF - 400, tool: "Bash", target: "cargo test -p demo", result: "ok" },
  ],
};

/** What the agent of the list would say of itself: after its state there. */
function aboutOf(list: Json | null, agent: string): Json | null {
  if (list === null) return null;
  const all = [...(list.runs as { agents: Json[] }[]).flatMap((r) => r.agents), ...(list.direct as Json[])];
  const state = all.find((a) => a.id === agent)?.state;
  if (state === undefined) return null;
  return state === "open" ? aboutAtWork() : state === "failed" ? aboutLimit() : aboutFinished();
}

export interface AgentsMock {
  /** What the next list read answers; null = a daemon without the route. */
  list: Json | null;
  /** How many list reads were answered so far. */
  reads: number;
  /** The agents whose turns were asked for, in order. */
  tails: string[];
  /** What `/about` answers; null = a daemon without the three routes of one agent. */
  about: ((agent: string) => Json | null) | null;
  /** The agents whose page was asked for, in order. */
  abouts: string[];
  /** The kinds whose steps were asked for, in order. */
  steps: string[];
}

export async function mockAgents(page: Page, list: Json | null): Promise<AgentsMock> {
  const mock: AgentsMock = { list, reads: 0, tails: [], about: (agent) => aboutOf(mock.list, agent), abouts: [], steps: [] };
  await page.route(/\/api\/terms\/[^/]+\/agents(\?.*)?$/, (route) => {
    const body = mock.list;
    mock.reads += 1;
    return body === null
      ? route.fulfill({ status: 404, contentType: "application/json", body: "{}" })
      : route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.route(/\/api\/terms\/[^/]+\/agents\/[^/]+\/tail(\?.*)?$/, (route) => {
    mock.tails.push(/\/agents\/([^/]+)\/tail/.exec(route.request().url())![1]);
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ ...golden("tail"), session_id: SID }) });
  });
  await page.route(/\/api\/terms\/[^/]+\/agents\/[^/]+\/(about|asked|steps)(\?.*)?$/, (route) => {
    const [, agent, what] = /\/agents\/([^/]+)\/(about|asked|steps)/.exec(route.request().url())!;
    const about = mock.about?.(agent) ?? null;
    if (about === null) return route.fulfill({ status: 404, contentType: "application/json", body: "{}" });
    let body: Json;
    if (what === "about") {
      mock.abouts.push(agent);
      body = about;
    } else if (what === "asked") {
      body = { schema: "kb-agent-asked/1", ...ok, text: (about.asked as Json).text, cut: false };
    } else {
      const kind = new URL(route.request().url()).searchParams.get("kind") ?? "";
      mock.steps.push(kind);
      body = { ...STEPS, kind };
    }
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  return mock;
}
