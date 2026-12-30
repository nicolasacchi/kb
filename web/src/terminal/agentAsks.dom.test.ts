// @vitest-environment jsdom
// Whether a question is still there, before something acts on it. Only fetch is faked.

import { QueryClient } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";
import { readLiveSessions } from "../lib/liveSessionsRead";
import { __resetToasts, peekToasts } from "../lib/toast";
import { ANSWERED_COPY, agentAsks, toQuestion } from "./agentAsks";

const live = (blocked: boolean) => ({ session_id: "s1", harness: "claude", term: "t1", state: "working", blocked });
const client = (blocked: boolean): QueryClient => {
  const qc = new QueryClient();
  qc.setQueryData(LIVE_SESSIONS_KEY, [live(blocked)]);
  return qc;
};

let urls: string[];
/** What each read answers: a status, or the rows' question; "never" does not answer. */
let screen: number | "never";
let rows: boolean | number;

beforeEach(() => {
  vi.useFakeTimers();
  urls = [];
  screen = 200;
  rows = false;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      urls.push(url);
      if (url.endsWith("/read")) {
        if (screen === "never") await new Promise(() => undefined);
        return new Response(JSON.stringify({ text: "x", truncated: false }), { status: screen as number });
      }
      return typeof rows === "number" ? new Response("", { status: rows }) : new Response(JSON.stringify({ sessions: [live(rows)] }), { status: 200 });
    }),
  );
});
afterEach(() => {
  __resetToasts();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("agentAsks", () => {
  it("a row that asks nothing, no row and no client: no, and nothing is read", async () => {
    expect(await agentAsks(client(false), "t1")).toBe(false);
    expect(await agentAsks(new QueryClient(), "t1")).toBe(false);
    expect(await agentAsks(undefined, "t1")).toBe(false);
    expect(urls).toEqual([]);
  });

  it("the daemon looks at the screen first, then its rows decide, for every reader of the page", async () => {
    const qc = client(true);
    expect(await agentAsks(qc, "t1")).toBe(false);
    expect(urls).toEqual(["/api/terms/t1/read", "/api/sessions/live-status"]);
    expect(qc.getQueryData(LIVE_SESSIONS_KEY)).toEqual([live(false)]);
    rows = true;
    expect(await agentAsks(client(true), "t1")).toBe(true);
  });

  it("what cannot be read leaves the question", async () => {
    screen = 503;
    expect(await agentAsks(client(true), "t1")).toBe(true);
    screen = 200;
    rows = 502;
    const qc = client(true);
    expect(await agentAsks(qc, "t1")).toBe(true);
    expect(qc.getQueryData(LIVE_SESSIONS_KEY)).toEqual([live(true)]);
  });
});

describe("a read that began while the check was running", () => {
  it("told of a new question: the check neither cancels it nor lands on top of it", async () => {
    const qc = client(true);
    let answer = (_: Response): void => undefined;
    const slow = new Promise<Response>((done) => (answer = done));
    const wire = vi.mocked(fetch);
    const usual = wire.getMockImplementation()!;
    wire.mockImplementation((url, init) => (String(url).endsWith("/live-status") ? slow : usual(url, init)));
    const checked = agentAsks(qc, "t1");
    await vi.waitFor(() => expect(wire).toHaveBeenCalledTimes(2));
    // An event of the next question has the page read again, and that read is faster.
    wire.mockImplementation(async () => new Response(JSON.stringify({ sessions: [{ ...live(true), blocked_since_unix: 9 }] }), { status: 200 }));
    await qc.fetchQuery({ queryKey: LIVE_SESSIONS_KEY, queryFn: () => readLiveSessions() });
    answer(new Response(JSON.stringify({ sessions: [live(false)] }), { status: 200 }));
    await checked;
    expect(qc.getQueryData(LIVE_SESSIONS_KEY)).toEqual([{ ...live(true), blocked_since_unix: 9 }]);
  });
});

describe("toQuestion", () => {
  const says = (): string[] => peekToasts().map((t) => t.msg);
  const tap = async (qc: QueryClient | undefined, ms = 0) => {
    const go = vi.fn();
    toQuestion(qc, "t1", go);
    await vi.advanceTimersByTimeAsync(ms);
    return go;
  };

  it("goes where the question is", async () => {
    rows = true;
    expect(await tap(client(true), 10)).toHaveBeenCalledTimes(1);
    expect(says()).toEqual([]);
  });

  it("answered since: goes nowhere, and says so once", async () => {
    expect(await tap(client(true), 5_000)).not.toHaveBeenCalled();
    expect(urls).toHaveLength(2);
    __resetToasts();
    expect(await tap(client(false), 10)).not.toHaveBeenCalled();
    expect(says()).toEqual([ANSWERED_COPY]);
  });

  it("the rows of a page that slept say no: they are read again, and the new question is gone to", async () => {
    rows = true;
    expect(await tap(client(false), 10)).toHaveBeenCalledTimes(1);
    expect(urls).toEqual(["/api/sessions/live-status"]);
    rows = 503;
    expect(await tap(client(false), 10)).toHaveBeenCalledTimes(1);
    expect(says()).toEqual([]);
  });

  it("a login page in place of the rows is no answer: goes", async () => {
    vi.mocked(fetch).mockImplementation(async () => new Response("<html>", { status: 200 }));
    expect(await tap(client(false), 10)).toHaveBeenCalledTimes(1);
  });

  it("a terminal nobody knows of, and a page without a client: goes at once", () => {
    const go = vi.fn();
    toQuestion(new QueryClient(), "t1", go);
    toQuestion(undefined, "t1", go);
    expect(go).toHaveBeenCalledTimes(2);
  });

  it("no answer within a second: goes, once", async () => {
    screen = "never";
    const go = vi.fn();
    toQuestion(client(true), "t1", go);
    await vi.advanceTimersByTimeAsync(999);
    expect(go).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(go).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(go).toHaveBeenCalledTimes(1);
  });
});
