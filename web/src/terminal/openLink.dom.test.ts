// @vitest-environment jsdom
// A page load at a terminal's own address: what is asked for before the first render, and what never is.

import { QueryClient } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermRow } from "../api/terms";

const fonts = vi.hoisted(() => ({ asked: 0 }));
vi.mock("./fonts", () => ({ fontGate: () => void (fonts.asked += 1) }));

import { SAFE_KEY } from "../lib/safeMode";
import { mkTerm } from "./hub/switchTestKit";
import { resetOpenAsForTest, setOpenAs } from "./openAs";
import { startTerminalLink, type LinkCode } from "./openLink";
import { termsQueryOptions } from "./useTerms";

const AGENT = mkTerm("t1", { harness: "omp", session_id: "sid-1" });
const SHELL = mkTerm("t2", { harness: "shell", session_id: null });

let client: QueryClient;
let rows: TermRow[];
let asked: string[];
let loads: string[];
let broken: boolean;

const chunk = (name: string) => (): Promise<unknown> => {
  loads.push(name);
  return broken ? Promise.reject(new Error("offline")) : Promise.resolve({});
};
const code: LinkCode = { route: chunk("route"), terminal: chunk("terminal"), conversation: chunk("conversation") };
const start = (url: string): void => {
  const { pathname, search } = new URL(url, "http://kb.test");
  startTerminalLink({ pathname, search }, client, code);
};
const tick = (): Promise<void> => new Promise((r) => setTimeout(r, 0));
/** The list was read, and what follows from it has been done. */
async function answered(): Promise<void> {
  await vi.waitFor(() => expect(client.getQueryState(["terms"])?.fetchStatus).toBe("idle"));
  await tick();
}

beforeEach(() => {
  localStorage.clear();
  resetOpenAsForTest();
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  rows = [AGENT, SHELL];
  asked = [];
  loads = [];
  broken = false;
  fonts.asked = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      asked.push(`${init?.method ?? "GET"} ${new URL(String(input), "http://kb.test").pathname}`);
      if (broken) throw new TypeError("offline");
      return new Response(JSON.stringify({ terms: rows }), { status: 200, headers: { "Content-Type": "application/json" } });
    }),
  );
});
afterEach(() => {
  client.clear();
  vi.unstubAllGlobals();
});

describe("a load at a terminal's address", () => {
  it("asks for the route, the list, the terminal's code and its fonts at once", async () => {
    start("/terminals/t1");
    expect(loads).toEqual(["route", "terminal"]);
    expect(fonts.asked).toBe(1);
    await answered();
    expect(asked).toEqual(["GET /api/terms"]);
    expect(loads).toEqual(["route", "terminal"]);
  });

  it("the page's own read of the list is that one", async () => {
    start("/terminals/t1");
    const read = await client.fetchQuery(termsQueryOptions);
    expect(read.map((r) => r.id)).toEqual(["t1", "t2"]);
    await client.fetchQuery(termsQueryOptions);
    expect(asked).toEqual(["GET /api/terms"]);
  });

  it("a failure is silent, and the page asks again", async () => {
    broken = true;
    start("/terminals/t1");
    await answered();
    broken = false;
    await expect(client.fetchQuery(termsQueryOptions)).resolves.toHaveLength(2);
    expect(asked).toHaveLength(2);
  });

  it.each(["/", "/terminals", "/terminals/_review", "/terminals/t1/more", "/terminals/NOT%20ONE", "/sessions/t1"])("%s starts nothing", async (url) => {
    start(url);
    await tick();
    expect(asked).toEqual([]);
    expect(loads).toEqual([]);
  });

  it("safe mode starts nothing", async () => {
    localStorage.setItem(SAFE_KEY, "1");
    start("/terminals/t1");
    await tick();
    expect(asked).toEqual([]);
    expect(loads).toEqual([]);
  });
});

describe("where agents open as conversations", () => {
  beforeEach(() => setOpenAs("conversation"));

  it("an agent's address loads the conversation's code and nothing of a terminal, and asks for no ticket", async () => {
    start("/terminals/t1");
    expect(loads).toEqual(["route", "conversation"]);
    await answered();
    expect(loads).toEqual(["route", "conversation"]);
    expect(fonts.asked).toBe(0);
    expect(asked).toEqual(["GET /api/terms"]);
  });

  it.each(["/terminals/t2", "/terminals/t1?beside=t2"])("%s shows a terminal too: its code follows as soon as the list says so", async (url) => {
    start(url);
    await answered();
    expect(loads).toEqual(["route", "conversation", "terminal"]);
    expect(fonts.asked).toBe(1);
  });

  it("a terminal that is not in the list needs no code", async () => {
    start("/terminals/t9");
    await answered();
    expect(loads).toEqual(["route", "conversation"]);
  });
});
