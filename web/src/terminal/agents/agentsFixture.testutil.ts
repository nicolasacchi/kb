// AGENTSUI - the daemon's own golden answers (`crates/kb-server/tests/fixtures/agents`), and a fetch stub that
// serves them. What the page's tests read is then what the daemon really sends. The fixtures are written by hand.

import { vi } from "vitest";
import { parseAgents } from "../../api/termAgents";
import type { TermAgentsAnswer } from "../../api/generated/TermAgentsAnswer";

// Node's fs without Node typings, from the app's folder (as components/chrome/Header.dom.test.tsx reads a source).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
  readdirSync(path: string): string[];
};
const DIR = "../crates/kb-server/tests/fixtures/agents";

/** The session every fixture is about, and its moment. */
export const FIXTURE_SID = "0a1b2c3d-0000-4000-8000-000000000000";
export const FIXTURE_AS_OF = 1_800_000_000;

/** One fixture as it goes over the wire: a new object on every call. */
export const wire = (name: string): Record<string, unknown> =>
  JSON.parse(fs.readFileSync(`${DIR}/${name}.json`, "utf8")) as Record<string, unknown>;

export const wireNames = (): string[] => fs.readdirSync(DIR).map((f) => f.replace(/\.json$/, ""));

export function answer(name: string): TermAgentsAnswer {
  const a = parseAgents(wire(name));
  if (a === null) throw new Error(`${name} is no list`);
  return a;
}

export interface FakeAgentsDaemon {
  /** The body of the list; null = a daemon without the route. */
  list: unknown;
  /** The body for `?run=`; null = 404. */
  run: unknown;
  tail: unknown;
  /** The bodies of the three routes of one agent, or what makes one of the address; null = a daemon without them. */
  about: unknown;
  request: unknown;
  steps: unknown;
  /** The bodies of other routes, by path. */
  other: Record<string, unknown>;
  /** Every request, without the origin. */
  asked: string[];
}

/** Stubs `fetch` with the routes of the agents and `other`, and nothing else. */
export function stubAgents(over: Partial<FakeAgentsDaemon> = {}): FakeAgentsDaemon {
  const d: FakeAgentsDaemon = { list: null, run: null, tail: wire("tail"), about: null, request: null, steps: null, other: {}, asked: [], ...over };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input).replace(/^https?:\/\/[^/]+/, "");
      d.asked.push(url);
      const one = /\/agents\/[^/?]+\/(tail|about|asked|steps)(\?|$)/.exec(url)?.[1];
      let body: unknown;
      if (one !== undefined) body = one === "tail" ? d.tail : one === "about" ? d.about : one === "asked" ? d.request : d.steps;
      else if (/[?&]run=/.test(url)) body = d.run;
      else body = /\/agents$/.test(url) ? d.list : (d.other[url.replace(/\?.*$/, "")] ?? null);
      if (typeof body === "function") body = (body as (url: string) => unknown)(url);
      if (body === null) return new Response("", { status: 404 });
      return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
    }),
  );
  return d;
}

export const isAbout = (url: string): boolean => /\/about(\?|$)/.test(url);
export const isTail = (url: string): boolean => /\/tail(\?|$)/.test(url);
