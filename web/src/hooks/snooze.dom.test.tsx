// @vitest-environment jsdom
// SNOOZE - a snoozed session leaves the header chip and the tab title count; it comes back by time, by a
// changed state, or by a new request, and a woken session does not re-snooze when the old view returns.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import WaitingChip from "../components/chrome/WaitingChip";
import { LIVE_SESSIONS_KEY } from "./useLiveSessions";
import { resetAttentionForTest, useDocumentTitle } from "./useDocumentTitle";
import { fetchLiveStatus, type LiveStatusRow } from "../api/sessions";
import { makeSnooze, snoozeBaseline } from "../lib/snooze";
import { __resetSnoozes, addSnooze, peekSnoozes, removeSnooze } from "../lib/snoozeStore";

vi.mock("../api/sessions", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/sessions")>();
  return { ...actual, fetchLiveStatus: vi.fn() };
});

function row(o: Partial<LiveStatusRow> & Pick<LiveStatusRow, "session_id">): LiveStatusRow {
  return {
    harness: "claude",
    holder: "human",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: 1_800_000_000,
    since_secs: 0,
    resume: `claude -r ${o.session_id}`,
    blocked: true,
    blocked_since_unix: 1_800_000_000,
    request: { kind: "permission", tool: "Bash", summary: "first" },
    ...o,
  } as LiveStatusRow;
}

function Page() {
  useDocumentTitle("Sessions");
  return null;
}

let qc: QueryClient;
beforeEach(() => {
  localStorage.clear();
  __resetSnoozes();
  resetAttentionForTest();
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  Object.defineProperty(navigator, "setAppBadge", { configurable: true, value: vi.fn(() => Promise.resolve()) });
  Object.defineProperty(navigator, "clearAppBadge", { configurable: true, value: vi.fn(() => Promise.resolve()) });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  delete (navigator as unknown as Record<string, unknown>).setAppBadge;
  delete (navigator as unknown as Record<string, unknown>).clearAppBadge;
  document.title = "kb";
});

function mount() {
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <Page />
        <WaitingChip />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
const setRows = (rows: LiveStatusRow[]) =>
  act(() => {
    qc.setQueryData(LIVE_SESSIONS_KEY, rows);
  });

describe("snooze and the attention surfaces", () => {
  it("snoozing the one blocked session clears the title count and the chip; unsnoozing restores both", async () => {
    const a = row({ session_id: "a" });
    vi.mocked(fetchLiveStatus).mockResolvedValue([a]);
    mount();
    await waitFor(() => expect(document.title).toBe("(1) Sessions · kb"));
    expect(screen.getByTestId("header-waiting")).toBeTruthy();
    act(() => addSnooze(makeSnooze(a, "15m", Date.now())));
    await waitFor(() => expect(document.title).toBe("Sessions · kb"));
    expect(screen.queryByTestId("header-waiting")).toBeNull();
    act(() => removeSnooze("a"));
    await waitFor(() => expect(document.title).toBe("(1) Sessions · kb"));
    expect(screen.getByTestId("header-waiting")).toBeTruthy();
  });

  it("wakes by time with no poll: a short snooze lapses by itself", async () => {
    // The clock is the only thing that moves, and it is moved by hand. The chip and the title wake on separate
    // timers (the chip's own `useSnoozedRows` and the one inside `useLiveSessions`), and the title is written by
    // an effect after the chip is in the DOM, so both are read only once `act` has flushed a clock step.
    vi.useFakeTimers();
    try {
      const advance = (ms: number) =>
        act(async () => {
          await vi.advanceTimersByTimeAsync(ms);
        });
      const a = row({ session_id: "a" });
      vi.mocked(fetchLiveStatus).mockResolvedValue([a]);
      addSnooze({ ...makeSnooze(a, "15m", Date.now()), until: Date.now() + 600 });
      mount();
      await advance(0);
      expect(qc.getQueryState(LIVE_SESSIONS_KEY)?.status).toBe("success");
      expect(screen.queryByTestId("header-waiting")).toBeNull();
      expect(document.title).toBe("Sessions · kb");
      await advance(599);
      expect(screen.queryByTestId("header-waiting")).toBeNull();
      expect(document.title).toBe("Sessions · kb");
      await advance(101);
      expect(screen.getByTestId("header-waiting")).toBeTruthy();
      expect(document.title).toBe("(1) Sessions · kb");
      expect(fetchLiveStatus).toHaveBeenCalledTimes(1);
    } finally {
      // Unmount on the fake clock that armed the timers, then hand the real one back to the tests that wait on it.
      cleanup();
      vi.useRealTimers();
    }
  });

  it("wakes by state change and stays awake when the old state returns", async () => {
    const waiting = row({ session_id: "a", blocked: false, state: "waiting", request: undefined, blocked_since_unix: undefined });
    vi.mocked(fetchLiveStatus).mockResolvedValue([waiting]);
    mount();
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    act(() => addSnooze(makeSnooze(waiting, "change", Date.now())));
    await waitFor(() => expect(screen.queryByTestId("header-waiting")).toBeNull());
    setRows([{ ...waiting, state: "working", holder: "agent" }]);
    await waitFor(() => expect(peekSnoozes()).toHaveLength(0));
    setRows([waiting]);
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
  });

  it("a new blocked request wakes a 1 h snooze; the same request does not", async () => {
    const a = row({ session_id: "a" });
    vi.mocked(fetchLiveStatus).mockResolvedValue([a]);
    mount();
    await waitFor(() => expect(document.title).toBe("(1) Sessions · kb"));
    act(() => addSnooze({ ...makeSnooze(a, "1h", Date.now()), baseline: snoozeBaseline(a) }));
    await waitFor(() => expect(document.title).toBe("Sessions · kb"));
    // The same request, a poll later. `since_secs` alone is not a new row any more (the shared live rows keep
    // their identity across it), so a field outside the snoozed view moves too: the snooze is judged against a new row.
    setRows([{ ...a, since_secs: 30, last_line: "still asking" }]);
    await waitFor(() => expect(qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.[0].last_line).toBe("still asking"));
    expect(screen.queryByTestId("header-waiting")).toBeNull();
    setRows([{ ...a, request: { kind: "permission", tool: "Bash", summary: "second" } }]);
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    expect(document.title).toBe("(1) Sessions · kb");
    expect(peekSnoozes()).toHaveLength(0);
  });
});
