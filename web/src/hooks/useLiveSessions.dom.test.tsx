// @vitest-environment jsdom
// The live-status rows keep their identity across a poll that changed nothing
// but the server-computed `since_secs`, so no subscriber re-renders for it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { memo, type ReactNode } from "react";
import { LIVE_SESSIONS_KEY, shareLiveRows, useLiveSessions } from "./useLiveSessions";
import { resetAttentionForTest } from "./useDocumentTitle";
import { fetchLiveStatus, type LiveStatusRow } from "../api/sessions";

vi.mock("../api/sessions", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/sessions")>();
  return { ...actual, fetchLiveStatus: vi.fn() };
});

function row(sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow {
  return {
    session_id: sid,
    harness: "claude",
    holder: "agent",
    state: "waiting",
    source: "hook",
    confidence: "exact",
    since_unix: 1_800_000_000,
    since_secs: 10,
    resume: `claude -r ${sid}`,
    blocked: false,
    background: { agent: 0, shell: 1, other: 0 },
    ...o,
  } as LiveStatusRow;
}

/** The same answer one poll later: only the server-side elapsed counter moved. */
const later = (rows: LiveStatusRow[], by = 10): LiveStatusRow[] =>
  rows.map((r) => ({ ...r, background: r.background && { ...r.background }, since_secs: r.since_secs + by }) as LiveStatusRow);

describe("shareLiveRows", () => {
  it("an answer that differs only in since_secs is the previous array, rows and all", () => {
    const prev = [row("a"), row("b")];
    const out = shareLiveRows(prev, later(prev));
    expect(out).toBe(prev);
    expect(out[0]).toBe(prev[0]);
    expect(out[1]).toBe(prev[1]);
  });

  it("one changed row replaces only that row", () => {
    const prev = [row("a"), row("b"), row("c")];
    const next = later(prev);
    next[1] = { ...next[1], state: "working" } as LiveStatusRow;
    const out = shareLiveRows(prev, next);
    expect(out).not.toBe(prev);
    expect(out[0]).toBe(prev[0]);
    expect(out[2]).toBe(prev[2]);
    expect(out[1]).not.toBe(prev[1]);
    expect(out[1]).toMatchObject({ session_id: "b", state: "working", since_secs: 20 });
    // The changed row still shares what did not change inside it.
    expect(out[1].background).toBe(prev[1].background);
  });

  it("a change nested inside a row is a change", () => {
    const prev = [row("a")];
    const out = shareLiveRows(prev, [row("a", { background: { agent: 0, shell: 2, other: 0 } })]);
    expect(out[0]).not.toBe(prev[0]);
    expect(out[0].background).toEqual({ agent: 0, shell: 2, other: 0 });
  });

  it("a field that appeared or went away is a change", () => {
    const prev = [row("a"), row("b", { title: "Fix it" })];
    const out = shareLiveRows(prev, [row("a", { title: "New" }), row("b")]);
    expect(out[0].title).toBe("New");
    expect(out[1]).not.toBe(prev[1]);
    expect("title" in out[1]).toBe(false);
  });

  it("a reordered answer is a new array of the same row objects", () => {
    const prev = [row("a"), row("b"), row("c")];
    const [a, b, c] = later(prev);
    const out = shareLiveRows(prev, [c, a, b]);
    expect(out).not.toBe(prev);
    expect(out).toEqual([prev[2], prev[0], prev[1]]);
    expect(out[0]).toBe(prev[2]);
    expect(out[1]).toBe(prev[0]);
    expect(out[2]).toBe(prev[1]);
  });

  it("a row that joined or left makes a new array and keeps the rest", () => {
    const prev = [row("a"), row("b")];
    const grown = shareLiveRows(prev, [row("new"), ...later(prev)]);
    expect(grown).toHaveLength(3);
    expect(grown[1]).toBe(prev[0]);
    expect(grown[2]).toBe(prev[1]);
    const shrunk = shareLiveRows(prev, later([prev[1]]));
    expect(shrunk).not.toBe(prev);
    expect(shrunk).toEqual([prev[1]]);
    expect(shrunk[0]).toBe(prev[1]);
  });

  it("the first answer passes through", () => {
    const next = [row("a")];
    expect(shareLiveRows(undefined, next)).toBe(next);
  });
});

/**
 * Refetch, then let the query client deliver: it notifies its observers on a later timer tick, so a
 * re-render the poll caused (or wrongly caused) has happened by the time this resolves.
 */
async function poll(qc: QueryClient): Promise<void> {
  await act(async () => {
    await qc.refetchQueries({ queryKey: LIVE_SESSIONS_KEY });
    await new Promise((done) => setTimeout(done, 20));
  });
}

describe("useLiveSessions across polls", () => {
  let qc: QueryClient;
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;

  beforeEach(() => {
    qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    window.localStorage.clear();
    resetAttentionForTest();
    vi.mocked(fetchLiveStatus).mockReset();
  });
  afterEach(() => {
    cleanup();
    qc.clear();
  });

  it("a poll that changed nothing re-renders no consumer and keeps the rows", async () => {
    const first = [row("a"), row("b")];
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce(first).mockResolvedValueOnce(later(first));
    let hookRenders = 0;
    let rowRenders = 0;
    const Row = memo(function Row({ r }: { r: LiveStatusRow }) {
      rowRenders += 1;
      return <li>{r.session_id}</li>;
    });
    function List() {
      hookRenders += 1;
      const { rows } = useLiveSessions();
      return (
        <ul>
          {rows.map((r) => (
            <Row key={r.session_id} r={r} />
          ))}
        </ul>
      );
    }
    const view = render(<List />, { wrapper });
    await waitFor(() => expect(view.container.querySelectorAll("li")).toHaveLength(2));
    const held = qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY);
    const [hookBefore, rowBefore] = [hookRenders, rowRenders];

    await poll(qc);
    expect(fetchLiveStatus).toHaveBeenCalledTimes(2);
    expect(qc.getQueryData(LIVE_SESSIONS_KEY)).toBe(held);
    expect(hookRenders).toBe(hookBefore);
    expect(rowRenders).toBe(rowBefore);
  });

  it("a poll that changed one row re-renders that row only", async () => {
    const first = [row("a"), row("b")];
    const second = later(first);
    second[0] = { ...second[0], blocked: true } as LiveStatusRow;
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce(first).mockResolvedValueOnce(second);
    let rowRenders: string[] = [];
    const Row = memo(function Row({ r }: { r: LiveStatusRow }) {
      rowRenders.push(r.session_id);
      return <li>{r.session_id}</li>;
    });
    let seen: LiveStatusRow[] = [];
    function List() {
      const { rows } = useLiveSessions();
      seen = rows;
      return (
        <ul>
          {rows.map((r) => (
            <Row key={r.session_id} r={r} />
          ))}
        </ul>
      );
    }
    const view = render(<List />, { wrapper });
    await waitFor(() => expect(view.container.querySelectorAll("li")).toHaveLength(2));
    const before = seen;
    rowRenders = [];

    await poll(qc);
    expect(fetchLiveStatus).toHaveBeenCalledTimes(2);
    // The cache holds a new array with one new row, and the consumer was handed it.
    expect(qc.getQueryData(LIVE_SESSIONS_KEY)).toBe(seen);
    expect(seen).not.toBe(before);
    expect(seen[0]).not.toBe(before[0]);
    expect(seen[0].blocked).toBe(true);
    expect(seen[1]).toBe(before[1]);
    expect(rowRenders).toEqual(["a"]);
  });

  it("a nested field that changed (the pending request) is a new row and a new array", async () => {
    const asking = row("a", { blocked: true, request: { kind: "permission", tool: "Bash", summary: "first" } } as Partial<LiveStatusRow>);
    const first = [asking, row("b")];
    const second = later(first);
    second[0] = { ...second[0], request: { kind: "permission", tool: "Bash", summary: "second" } } as LiveStatusRow;
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce(first).mockResolvedValueOnce(second);
    const { result } = renderHook(() => useLiveSessions(), { wrapper });
    await waitFor(() => expect(result.current.rows).toHaveLength(2));
    const before = result.current.rows;

    await poll(qc);
    expect(result.current.rows).not.toBe(before);
    expect(result.current.rows[0].request).toMatchObject({ summary: "second" });
    expect(result.current.rows[1]).toBe(before[1]);
  });
  const settle = () => act(async () => void (await new Promise((done) => setTimeout(done, 20))));

  it("the page is in front again: one read, whatever the age of the rows; none while it is hidden", async () => {
    const asks = [row("a", { blocked: true })];
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce(asks).mockResolvedValue([row("a")]);
    const { result } = renderHook(() => [useLiveSessions(), useLiveSessions()] as const, { wrapper });
    await waitFor(() => expect(result.current[0].rows).toHaveLength(1));
    const hidden = (v: boolean) => Object.defineProperty(document, "hidden", { configurable: true, get: () => v });
    try {
      hidden(true);
      act(() => void document.dispatchEvent(new Event("visibilitychange")));
      await settle();
      expect(fetchLiveStatus).toHaveBeenCalledTimes(1);
      hidden(false);
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
        window.dispatchEvent(new Event("focus"));
      });
      await waitFor(() => expect(result.current[1].rows[0].blocked).toBe(false));
      expect(fetchLiveStatus).toHaveBeenCalledTimes(2);
    } finally {
      Reflect.deleteProperty(document, "hidden");
    }
  });

  it("a read that failed keeps the rows", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([row("a", { blocked: true })]).mockRejectedValue(new Error("live-status: 503"));
    const { result } = renderHook(() => useLiveSessions(), { wrapper });
    await waitFor(() => expect(result.current.rows).toHaveLength(1));
    await poll(qc);
    expect(result.current.rows[0].blocked).toBe(true);
    expect(qc.getQueryState(LIVE_SESSIONS_KEY)?.status).toBe("error");
  });
});
