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
import { FIRST_RENDER_WAIT_MS, startTerminalLink, type LinkCode } from "./openLink";
import { __resetTicketStash, mintAhead, takeTicket } from "./ticketStash";
import { termsQueryOptions } from "./useTerms";

const AGENT = mkTerm("t1", { harness: "omp", session_id: "sid-1" });
const SHELL = mkTerm("t2", { harness: "shell", session_id: null });

let client: QueryClient;
let rows: TermRow[];
let asked: string[];
let loads: string[];
let broken: boolean;
/** The list is answered only once this is done. */
let listHeld: Promise<void>;
let ticketStatus: number;

const LIST = "GET /api/terms";
const TICKET = "POST /api/terms/t1/ticket";

const chunk = (name: string) => (): Promise<unknown> => {
  loads.push(name);
  return broken ? Promise.reject(new Error("offline")) : Promise.resolve({});
};
const code: LinkCode = { route: chunk("route"), terminal: chunk("terminal"), conversation: chunk("conversation") };
const start = (url: string, from: LinkCode = code): Promise<void> | null => {
  const { pathname, search } = new URL(url, "http://kb.test");
  return startTerminalLink({ pathname, search }, client, from);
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
  listHeld = Promise.resolve();
  ticketStatus = 200;
  __resetTicketStash();
  fonts.asked = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      const { pathname } = new URL(String(input), "http://kb.test");
      asked.push(`${init?.method ?? "GET"} ${pathname}`);
      if (broken) throw new TypeError("offline");
      const isTicket = pathname.endsWith("/ticket");
      if (!isTicket) await listHeld;
      const body = isTicket ? { ticket: "early", expires_in: 30, term: "t1" } : { terms: rows };
      return new Response(JSON.stringify(body), { status: isTicket ? ticketStatus : 200, headers: { "Content-Type": "application/json" } });
    }),
  );
});
afterEach(() => {
  client.clear();
  vi.unstubAllGlobals();
});

describe("a load at a terminal's address", () => {
  it("asks for the route, the list, the ticket, the terminal's code and its fonts at once", async () => {
    start("/terminals/t1");
    expect(loads).toEqual(["route", "terminal"]);
    expect(fonts.asked).toBe(1);
    await answered();
    expect([...asked].sort()).toEqual([LIST, TICKET]);
    expect(loads).toEqual(["route", "terminal"]);
  });

  it("the ticket does not wait for the list, and the panel spends that one instead of asking again", async () => {
    let answer: () => void = () => {};
    listHeld = new Promise((r) => (answer = r));
    const tickets = (): number => asked.filter((a) => a === TICKET).length;
    start("/terminals/t1");
    await tick();
    expect(client.getQueryState(["terms"])?.fetchStatus).toBe("fetching");
    expect(tickets()).toBe(1);
    answer();
    await answered();
    await expect(mintAhead("t1")()).resolves.toMatchObject({ ticket: "early" });
    expect(tickets()).toBe(1);
  });

  it("only the terminal the address names gets a ticket, not the one beside it", async () => {
    start("/terminals/t1?beside=t2");
    await answered();
    expect(asked.filter((a) => a.endsWith("/ticket"))).toEqual([TICKET]);
  });

  it("a terminal that is gone leaves no ticket and no error", async () => {
    ticketStatus = 404;
    start("/terminals/t1");
    await answered();
    expect(asked).toContain(TICKET);
    expect(takeTicket("t1")).toBeNull();
  });

  it("the page's own read of the list is that one", async () => {
    start("/terminals/t1");
    const read = await client.fetchQuery(termsQueryOptions);
    expect(read.map((r) => r.id)).toEqual(["t1", "t2"]);
    await client.fetchQuery(termsQueryOptions);
    expect(asked.filter((a) => a === LIST)).toHaveLength(1);
  });

  it("a failure is silent, and the page asks again", async () => {
    broken = true;
    start("/terminals/t1");
    await answered();
    broken = false;
    await expect(client.fetchQuery(termsQueryOptions)).resolves.toHaveLength(2);
    expect(asked.filter((a) => a === LIST)).toHaveLength(2);
    expect(takeTicket("t1")).toBeNull();
  });

  it.each(["/", "/terminals", "/terminals/_review", "/terminals/t1/more", "/terminals/NOT%20ONE", "/sessions/t1"])("%s starts nothing", async (url) => {
    // null: the page is drawn at once.
    expect(start(url)).toBeNull();
    await tick();
    expect(asked).toEqual([]);
    expect(loads).toEqual([]);
  });

  it("safe mode starts nothing", async () => {
    localStorage.setItem(SAFE_KEY, "1");
    expect(start("/terminals/t1")).toBeNull();
    await tick();
    expect(asked).toEqual([]);
    expect(loads).toEqual([]);
  });
});

describe("the first render", () => {
  /** Whether it may start, now. */
  async function ready(p: Promise<void> | null): Promise<boolean> {
    let done = false;
    void p?.then(() => (done = true));
    await vi.advanceTimersByTimeAsync(0);
    return done;
  }
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("waits for the route's code and the terminal's", async () => {
    let arrive: (v: unknown) => void = () => {};
    const p = start("/terminals/t1", { ...code, terminal: () => new Promise((r) => (arrive = r)) });
    expect(await ready(p)).toBe(false);
    arrive({});
    expect(await ready(p)).toBe(true);
  });

  it("does not wait long, nor for code that will not come", async () => {
    const never = (): Promise<unknown> => new Promise(() => {});
    const slow = start("/terminals/t1", { ...code, route: never });
    await vi.advanceTimersByTimeAsync(FIRST_RENDER_WAIT_MS - 1);
    expect(await ready(slow)).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    expect(await ready(slow)).toBe(true);
    broken = true;
    expect(await ready(start("/terminals/t1"))).toBe(true);
  });

  it("where a conversation opens, only for the route", async () => {
    setOpenAs("conversation");
    const never = (): Promise<unknown> => new Promise(() => {});
    expect(await ready(start("/terminals/t1", { ...code, conversation: never }))).toBe(true);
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
    expect(asked).toEqual([LIST]);
  });

  it.each(["/terminals/t2", "/terminals/t1?beside=t2"])("%s shows a terminal too: its code follows as soon as the list says so, and its pane asks for the ticket", async (url) => {
    start(url);
    await answered();
    expect(asked).toEqual([LIST]);
    expect(loads).toEqual(["route", "conversation", "terminal"]);
    expect(fonts.asked).toBe(1);
  });

  it("a terminal that is not in the list needs no code", async () => {
    start("/terminals/t9");
    await answered();
    expect(loads).toEqual(["route", "conversation"]);
  });
});
