// A question that was answered on this page, against a real cache.

import { QueryClient } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";
import { HOLD_MS, TRUTH_AFTER_MS, __resetAnswered, markAnswered, withoutAnswered } from "./answeredHere";
import { LIVE_SESSIONS_KEY } from "./liveSessionsKey";

const row = (sid: string, over: Partial<LiveStatusRow> = {}): LiveStatusRow =>
  ({ session_id: sid, harness: "claude", state: "working", blocked: false, ...over }) as LiveStatusRow;
const asks = (sid = "a", since = 100): LiveStatusRow =>
  row(sid, { blocked: true, blocked_since_unix: since, blocked_tool: "Bash", request: { kind: "permission", tool: "Bash", summary: "x" } } as Partial<LiveStatusRow>);

let qc: QueryClient;
const cached = (): LiveStatusRow[] => qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)!;
const blocked = (rows: LiveStatusRow[]): string[] => rows.filter((r) => r.blocked).map((r) => r.session_id);

beforeEach(() => {
  vi.useFakeTimers();
  qc = new QueryClient();
  qc.setQueryData(LIVE_SESSIONS_KEY, [asks("a"), asks("b"), row("c")]);
});
afterEach(() => {
  __resetAnswered();
  qc.clear();
  vi.useRealTimers();
});

describe("markAnswered", () => {
  it("takes that question off the cached rows at once, and nothing else", () => {
    const [, b, c] = cached();
    markAnswered(qc, asks("a"));
    expect(cached()[0]).toEqual(row("a"));
    expect(cached()[1]).toBe(b);
    expect(cached()[2]).toBe(c);
  });

  it("keeps the age and the error of the cached read: nothing newer was heard", () => {
    const before = qc.getQueryState(LIVE_SESSIONS_KEY)!.dataUpdatedAt;
    vi.advanceTimersByTime(5_000);
    markAnswered(qc, asks("a"));
    expect(qc.getQueryState(LIVE_SESSIONS_KEY)!.dataUpdatedAt).toBe(before);
  });

  it("without a client, or for a row that asks nothing, does nothing", () => {
    markAnswered(undefined, asks("a"));
    markAnswered(qc, row("c"));
    expect(withoutAnswered([asks("a")], Date.now())).toEqual([asks("a")]);
  });
});

describe("a session with more than one open question", () => {
  it("keeps its row: it waits still, and the page cannot tell which question the answer was for", () => {
    const two = { ...asks("a"), asks_more: 1 } as LiveStatusRow;
    qc.setQueryData(LIVE_SESSIONS_KEY, [two]);
    markAnswered(qc, two);
    expect(blocked(cached())).toEqual(["a"]);
    expect(blocked(withoutAnswered([two], Date.now()))).toEqual(["a"]);
  });
});

describe("a read after the answer", () => {
  it("that began too early to know has not that question; another one of the session is shown", () => {
    markAnswered(qc, asks("a"));
    const early = Date.now() + TRUTH_AFTER_MS - 1;
    expect(blocked(withoutAnswered([asks("a"), asks("b")], early))).toEqual(["b"]);
    expect(blocked(withoutAnswered([asks("a", 160)], early))).toEqual(["a"]);
  });

  it("that began late enough is the truth, also when the question is still there", () => {
    markAnswered(qc, asks("a"));
    const late = [asks("a")];
    expect(withoutAnswered(late, Date.now() + TRUTH_AFTER_MS)).toBe(late);
    expect(withoutAnswered(late, Date.now())).toBe(late);
  });

  it("is asked for by itself", () => {
    const spy = vi.spyOn(qc, "invalidateQueries");
    markAnswered(qc, asks("a"));
    vi.advanceTimersByTime(TRUTH_AFTER_MS);
    expect(spy).not.toHaveBeenCalled();
    vi.advanceTimersByTime(100);
    expect(spy).toHaveBeenCalledExactlyOnceWith({ queryKey: LIVE_SESSIONS_KEY });
  });

  it("none comes through: the question is back, for the daemon's last word stands", () => {
    markAnswered(qc, asks("a"));
    vi.advanceTimersByTime(HOLD_MS - 1);
    expect(blocked(cached())).toEqual(["b"]);
    vi.advanceTimersByTime(1);
    expect(blocked(cached())).toEqual(["a", "b"]);
    expect(cached()[0]).toEqual(asks("a"));
  });

  it("an earlier read said that nothing is asked, and then none came through: it stays away", () => {
    markAnswered(qc, asks("a"));
    vi.advanceTimersByTime(300);
    withoutAnswered([row("a"), asks("b")], Date.now());
    vi.advanceTimersByTime(HOLD_MS);
    expect(blocked(cached())).toEqual(["b"]);
  });

  it("came through: nothing is given back later", () => {
    markAnswered(qc, asks("a"));
    qc.setQueryData(LIVE_SESSIONS_KEY, withoutAnswered([row("a"), row("b")], Date.now() + TRUTH_AFTER_MS));
    vi.advanceTimersByTime(HOLD_MS * 2);
    expect(blocked(cached())).toEqual([]);
  });
});
