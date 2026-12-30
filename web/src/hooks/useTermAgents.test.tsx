// @vitest-environment jsdom
// AGENTSUI - the polls of the Agents panel: how often, when not, and the last read after the end. The two fetchers
// are faked; every answer is synthetic.

import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({
  /** What the next list read answers; "throw" = the daemon is in trouble. */
  list: null as unknown,
  lists: [] as (string | undefined)[],
  tail: null as unknown,
  cursors: [] as (string | undefined)[],
}));

vi.mock("../api/termAgents", () => ({
  fetchTermAgents: vi.fn(async (_term: string, run?: string) => {
    fake.lists.push(run);
    if (fake.list === "throw") throw new Error("agents 503");
    return fake.list;
  }),
  fetchAgentTail: vi.fn(async (_term: string, _agent: string, _run: string | undefined, cursor: string | undefined) => {
    fake.cursors.push(cursor);
    return fake.tail;
  }),
}));

import type { TailAnswer, TailTurnWire } from "../api/convTail";
import type { TermAgentsAnswer } from "../api/generated/TermAgentsAnswer";
import { useAgentTail, useTermAgentRun, useTermAgents, type TermAgentsOpts } from "./useTermAgents";

const SID = "sid-1";
const listOf = (open: number, over: Partial<TermAgentsAnswer> = {}): TermAgentsAnswer => ({
  schema: "kb-agents/1",
  available: true,
  as_of_unix: 1000,
  session_id: SID,
  open,
  partial: false,
  more: 0,
  runs: [],
  direct: [],
  ...over,
});
const turn = (id: string, provisional: boolean): TailTurnWire => ({
  id,
  ordinal: 0,
  role: "assistant",
  ts: null,
  sidechain: true,
  agent_id: "a1",
  raw_lines: [],
  items: [{ item: "Prose", text: id }],
  provisional,
  stable: true,
});
const tailOf = (turns: TailTurnWire[], over: Partial<TailAnswer> = {}): TailAnswer => ({
  available: true,
  sessionId: SID,
  turns,
  captureNewestTurnId: null,
  nextFrom: 1,
  size: 1,
  gap: false,
  asOfUnix: 1000,
  requestedAfter: null,
  cursor: "c1",
  ...over,
});

function wrapper() {
  const qc = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity } } });
  return ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}
const agents = (o: TermAgentsOpts, sid: string | undefined = SID) =>
  renderHook((p: TermAgentsOpts) => useTermAgents("term-1", sid, p), { wrapper: wrapper(), initialProps: o });

/** The query client tells its readers on a timer of its own: a little more than the pace. */
const BIT = 20;
async function advance(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}
function setVisibility(v: "visible" | "hidden"): void {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => v });
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  fake.list = listOf(1);
  fake.lists.length = 0;
  fake.tail = tailOf([turn("t-1", false)]);
  fake.cursors.length = 0;
  setVisibility("visible");
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("useTermAgents", () => {
  it("reads every 10 s for the line", async () => {
    const { result } = agents({ working: true });
    await advance(BIT);
    expect(fake.lists).toHaveLength(1);
    expect(result.current.answer?.open).toBe(1);
    await advance(9_900);
    expect(fake.lists).toHaveLength(1);
    await advance(200);
    expect(fake.lists).toHaveLength(2);
  });

  it("reads every 3 s while the list is on screen", async () => {
    agents({ working: true, list: true });
    await advance(BIT);
    await advance(3_000 + BIT);
    expect(fake.lists).toHaveLength(2);
    await advance(3_000 + BIT);
    expect(fake.lists).toHaveLength(3);
  });

  it("an idle session whose agents run is read on: it waits for them", async () => {
    agents({ working: false });
    await advance(BIT);
    await advance(10_000 + BIT);
    expect(fake.lists).toHaveLength(2);
  });

  it("an idle session with no open agent is read once", async () => {
    fake.list = listOf(0);
    agents({ working: false });
    await advance(120_000);
    expect(fake.lists).toHaveLength(1);
  });

  it("reads once more after the end, for the last states, and then stops", async () => {
    const { rerender } = agents({ working: true });
    await advance(BIT);
    rerender({ working: false });
    fake.list = listOf(0);
    await advance(10_000 + BIT);
    expect(fake.lists).toHaveLength(2);
    await advance(3_000 + BIT);
    expect(fake.lists).toHaveLength(3);
    await advance(120_000);
    expect(fake.lists).toHaveLength(3);
  });

  it("does not read while the page is hidden, and reads at once when it is back", async () => {
    agents({ working: true });
    await advance(BIT);
    setVisibility("hidden");
    await advance(60_000);
    expect(fake.lists).toHaveLength(1);
    setVisibility("visible");
    await advance(BIT);
    expect(fake.lists).toHaveLength(2);
  });

  it("a daemon without the route shows nothing and is asked again only after a minute", async () => {
    fake.list = null;
    const { result } = agents({ working: true });
    await advance(BIT);
    expect(result.current).toEqual({ answer: null, tooOld: false, receivedAt: 0, failed: true });
    await advance(59_000);
    expect(fake.lists).toHaveLength(1);
    await advance(1_100);
    expect(fake.lists).toHaveLength(2);
  });

  it("an old runner is told apart from no agents", async () => {
    fake.list = listOf(0, { available: false, reason: "runner-too-old" });
    const { result } = agents({ working: true });
    await advance(BIT);
    expect(result.current.tooOld).toBe(true);
    expect(result.current.answer).toBeNull();
  });

  it("an answer about another session is not shown", async () => {
    fake.list = listOf(3, { session_id: "sid-2" });
    const { result } = agents({ working: true });
    await advance(BIT);
    expect(result.current.answer).toBeNull();
  });

  it("a read that fails leaves what was read, with its own time", async () => {
    const { result } = agents({ working: true });
    await advance(BIT);
    const before = result.current;
    fake.list = "throw";
    await advance(10_000 + BIT);
    expect(fake.lists).toHaveLength(2);
    expect(result.current.answer).toBe(before.answer);
    expect(result.current.receivedAt).toBe(before.receivedAt);
  });

  it("a runner that does not answer for a moment ends nothing: the list stays and is read again", async () => {
    const { result } = agents({ working: false });
    await advance(BIT);
    const before = result.current;
    fake.list = listOf(0, { available: false, reason: "unavailable", session_id: undefined });
    await advance(10_000 + BIT);
    expect(fake.lists).toHaveLength(2);
    expect(result.current).toEqual({ ...before, stale: true });
    fake.list = listOf(2);
    await advance(10_000 + BIT);
    expect(fake.lists).toHaveLength(3);
    expect(result.current.answer?.open).toBe(2);
  });

  it("an answer without a list does not end the poll of agents that were open", async () => {
    const { result } = agents({ working: false });
    await advance(BIT);
    fake.list = listOf(0, { available: false, reason: "unbound", session_id: undefined });
    await advance(10_000 + BIT);
    expect(result.current.answer).toBeNull();
    fake.list = listOf(1);
    await advance(60_000 + BIT);
    expect(fake.lists).toHaveLength(3);
    expect(result.current.answer?.open).toBe(1);
  });

  it("reads once more at the end of a turn, also after an answer without a list", async () => {
    fake.list = listOf(0, { available: false, reason: "not-found", session_id: undefined });
    const { result, rerender } = agents({ working: true });
    await advance(BIT);
    fake.list = listOf(3);
    rerender({ working: false });
    await advance(3_000 + BIT);
    expect(fake.lists).toHaveLength(2);
    expect(result.current.answer?.open).toBe(3);
  });

  it("a daemon without the route is not asked once more at the end of a turn", async () => {
    fake.list = null;
    const { rerender } = agents({ working: true });
    await advance(BIT);
    rerender({ working: false });
    await advance(120_000);
    expect(fake.lists).toHaveLength(1);
  });

  it("an idle session with background agents that the list does not have is read every minute", async () => {
    fake.list = listOf(0, { available: false, reason: "not-found", session_id: undefined });
    agents({ working: false, background: 1 });
    await advance(BIT);
    await advance(60_000 + BIT);
    expect(fake.lists).toHaveLength(2);
    fake.list = listOf(0);
    await advance(60_000 + BIT);
    await advance(60_000 + BIT);
    expect(fake.lists).toHaveLength(4);
  });

  it("goes on while files are still to be read", async () => {
    fake.list = listOf(0, { partial: true });
    agents({ working: false });
    await advance(BIT);
    await advance(10_000 + BIT);
    expect(fake.lists).toHaveLength(2);
    fake.list = listOf(0);
    await advance(10_000 + BIT);
    await advance(120_000);
    expect(fake.lists).toHaveLength(3);
  });

  it("a guessed session is not read at the end of a turn either", async () => {
    const { rerender } = renderHook((p: TermAgentsOpts) => useTermAgents("term-1", undefined, p), { wrapper: wrapper(), initialProps: { working: true } });
    rerender({ working: false });
    await advance(60_000);
    expect(fake.lists).toHaveLength(0);
  });

  it("asks nothing without a verified session, and nothing without a query client", async () => {
    renderHook(() => useTermAgents("term-1", undefined, { working: true }), { wrapper: wrapper() });
    renderHook(() => useTermAgents("term-1", SID, { working: true }));
    await advance(60_000);
    expect(fake.lists).toHaveLength(0);
  });
});

describe("useTermAgentRun", () => {
  it("reads an older run once, and only when it is opened", async () => {
    fake.list = listOf(0);
    const { result, rerender } = renderHook((on: boolean) => useTermAgentRun("term-1", SID, "wf-1", on), { wrapper: wrapper(), initialProps: false });
    await advance(60_000);
    expect(fake.lists).toHaveLength(0);
    rerender(true);
    await advance(60_000);
    expect(fake.lists).toEqual(["wf-1"]);
    expect(result.current.failed).toBe(false);
    expect(result.current.answer).not.toBeNull();
  });

  it("says when it could not be read", async () => {
    fake.list = null;
    const { result } = renderHook(() => useTermAgentRun("term-1", SID, "wf-1", true), { wrapper: wrapper() });
    await advance(BIT);
    expect(result.current).toEqual({ answer: null, failed: true });
  });
});

describe("useAgentTail", () => {
  const tail = (open: boolean) => renderHook((o: boolean) => useAgentTail("term-1", SID, "wf-1", "a1", o), { wrapper: wrapper(), initialProps: open });

  it("reads every 3 s while the agent runs, and only what is new", async () => {
    fake.tail = tailOf([turn("t-1", false), turn("t-2", true)]);
    const { result } = tail(true);
    await advance(BIT);
    const first = result.current?.turns[0];
    fake.tail = tailOf([turn("t-2", false), turn("t-3", true)], { part: "delta", cursor: "c2" });
    await advance(3_000 + BIT);
    expect(fake.cursors).toEqual([undefined, "c1"]);
    expect(result.current?.turns.map((t) => [t.id, t.provisional])).toEqual([["t-1", false], ["t-2", false], ["t-3", true]]);
    // A turn that did not change is the same object: its row is not drawn again.
    expect(result.current?.turns[0]).toBe(first);
  });

  it("reads once more when the agent ends, then never", async () => {
    const { rerender } = tail(true);
    await advance(BIT);
    rerender(false);
    await advance(BIT);
    expect(fake.cursors).toHaveLength(2);
    await advance(120_000);
    expect(fake.cursors).toHaveLength(2);
  });

  const FAILED = tailOf([], { available: false, reason: "tail-unavailable", sessionId: null, cursor: undefined });

  it("a read that fails leaves the turns on screen, and the next one goes on from them", async () => {
    const { result } = tail(true);
    await advance(BIT);
    const before = result.current;
    fake.tail = FAILED;
    await advance(3_000 + BIT);
    expect(fake.cursors).toHaveLength(2);
    expect(result.current).toBe(before);
    fake.tail = tailOf([turn("t-2", false)], { part: "delta", cursor: "c2" });
    await advance(10_000 + BIT);
    expect(fake.cursors).toEqual([undefined, "c1", "c1"]);
    expect(result.current?.turns.map((t) => t.id)).toEqual(["t-1", "t-2"]);
  });

  it("a last read that fails is tried again", async () => {
    const { result, rerender } = tail(true);
    await advance(BIT);
    fake.tail = FAILED;
    rerender(false);
    await advance(BIT);
    expect(fake.cursors).toHaveLength(2);
    fake.tail = tailOf([turn("t-1", false), turn("t-2", false)], { cursor: "c2" });
    await advance(10_000 + BIT);
    expect(result.current?.turns).toHaveLength(2);
    await advance(120_000);
    expect(fake.cursors).toHaveLength(3);
  });

  it("says so when the turns could never be read", async () => {
    fake.tail = FAILED;
    const { result } = tail(false);
    await advance(BIT);
    expect(result.current?.available).toBe(false);
  });

  it("reads an agent that has ended once", async () => {
    tail(false);
    await advance(120_000);
    expect(fake.cursors).toHaveLength(1);
  });

  it("does not read while the page is hidden", async () => {
    tail(true);
    await advance(BIT);
    setVisibility("hidden");
    await advance(30_000);
    expect(fake.cursors).toHaveLength(1);
  });
});
