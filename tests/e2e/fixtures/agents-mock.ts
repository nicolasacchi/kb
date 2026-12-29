// The two agents routes of a terminal (`GET /api/terms/{id}/agents` and one agent's `/tail`), served from the
// daemon's own golden answers (crates/kb-server/tests/fixtures/agents). SYNTHETIC content only.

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

export interface AgentsMock {
  /** What the next list read answers; null = a daemon without the route. */
  list: Json | null;
  /** How many list reads were answered so far. */
  reads: number;
  /** The agents whose turns were asked for, in order. */
  tails: string[];
}

export async function mockAgents(page: Page, list: Json | null): Promise<AgentsMock> {
  const mock: AgentsMock = { list, reads: 0, tails: [] };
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
  return mock;
}
