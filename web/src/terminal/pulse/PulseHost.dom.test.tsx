// @vitest-environment jsdom
//
// TERMUI — the pulse host and usePulse through the real components over a
// real query cache: every successful live-status answer flows into the
// store (an unchanged one too), and readers follow the store.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { LIVE_SESSIONS_KEY, shareLiveRows } from "../../hooks/useLiveSessions";
import { PulseHost } from "./PulseHost";
import { __resetPulse, getPulse, recordLive, type PulseSeries } from "./pulseStore";
import { usePulse } from "./usePulse";

/** The wall clock of the first answer (Unix seconds). */
const T = 1_000_000;

const lv = (sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state: "working",
  source: "hook",
  confidence: "observed",
  since_unix: T - 30,
  since_secs: 30,
  resume: "r",
  blocked: false,
  ...o,
});

/** Pin the wall clock `ms` milliseconds past `unix`. */
function clock(unix: number, ms = 0): void {
  vi.spyOn(Date, "now").mockReturnValue(unix * 1000 + ms);
}

let qc: QueryClient;

/** A successful answer lands in the live-status cache entry. */
function answer(rows: LiveStatusRow[]): void {
  act(() => {
    qc.setQueryData(LIVE_SESSIONS_KEY, rows);
  });
}

function mount(children?: ReactNode) {
  return render(
    <QueryClientProvider client={qc}>
      <PulseHost />
      {children}
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  qc = new QueryClient();
  clock(T);
});
afterEach(() => {
  cleanup();
  qc.clear();
  act(() => __resetPulse());
  vi.restoreAllMocks();
});

describe("PulseHost", () => {
  it("renders nothing and records an answer already cached, at the current whole second", () => {
    qc.setQueryData(LIVE_SESSIONS_KEY, [
      lv("s1", { status: { context_pct: 42, cost_usd: 0.5 }, last_tool: "Bash", last_tool_at: T - 3 }),
      lv("s2"),
    ]);
    clock(T, 900);
    const r = mount();
    expect(r.container.innerHTML).toBe("");
    expect(getPulse("s1")).toEqual({
      since: T - 30,
      spans: [{ run: "working", from: T - 30, to: T }],
      ctx: [{ t: T, v: 42 }],
      cost: [{ t: T, v: 0.5 }],
      tools: [{ name: "Bash", at: T - 3 }],
    });
    expect(getPulse("s2")?.spans).toEqual([{ run: "working", from: T - 30, to: T }]);
  });

  it("records an answer that arrives after mount", () => {
    mount();
    expect(getPulse("s1")).toBeNull();
    clock(T + 10);
    answer([lv("s1", { since_unix: T + 4 })]);
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T + 4, to: T + 10 }]);
  });

  it("the same answer again still advances the open span and the heartbeat", () => {
    const rows = [lv("s1", { status: { context_pct: 42 } })];
    mount();
    answer(rows);
    clock(T + 10);
    answer(rows);
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T - 30, to: T + 10 }]);
    clock(T + 60);
    answer(rows);
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T - 30, to: T + 60 }]);
    expect(getPulse("s1")?.ctx).toEqual([
      { t: T, v: 42 },
      { t: T + 60, v: 42 },
    ]);
  });

  it("a fetched answer that keeps the cached rows' identity is recorded too", async () => {
    const first = [lv("s1")];
    qc.setQueryData(LIVE_SESSIONS_KEY, first);
    mount();
    clock(T + 10);
    await act(async () => {
      await qc.fetchQuery({
        queryKey: LIVE_SESSIONS_KEY,
        // What the daemon sends 10 s on: the same row, only `since_secs` moved.
        queryFn: async () => [lv("s1", { since_secs: 40 })],
        structuralSharing: (prev, next) =>
          shareLiveRows(prev as LiveStatusRow[] | undefined, next as LiveStatusRow[]),
      });
    });
    expect(qc.getQueryData(LIVE_SESSIONS_KEY)).toBe(first);
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T - 30, to: T + 10 }]);
  });

  it("a failed fetch records nothing, though the cache still holds the last rows", async () => {
    mount();
    answer([lv("s1")]);
    clock(T + 10);
    await act(async () => {
      await qc
        .fetchQuery({ queryKey: LIVE_SESSIONS_KEY, queryFn: () => Promise.reject(new Error("down")) })
        .catch(() => undefined);
    });
    expect(qc.getQueryState(LIVE_SESSIONS_KEY)?.status).toBe("error");
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T - 30, to: T }]);
  });

  it("another query's answer is not a live-status answer", () => {
    mount();
    answer([lv("s1")]);
    clock(T + 10);
    act(() => {
      qc.setQueryData(["sessions", "live", "other"], [lv("s9")]);
      qc.setQueryData(["terms"], [lv("s8")]);
    });
    expect(getPulse("s9")).toBeNull();
    expect(getPulse("s8")).toBeNull();
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T - 30, to: T }]);
  });

  it("a session that left the answer keeps its history", () => {
    mount();
    answer([lv("s1"), lv("s2")]);
    clock(T + 10);
    answer([lv("s2")]);
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T - 30, to: T }]);
    expect(getPulse("s2")?.spans).toEqual([{ run: "working", from: T - 30, to: T + 10 }]);
  });

  it("stops recording once unmounted", () => {
    const r = mount();
    answer([lv("s1")]);
    r.unmount();
    clock(T + 10);
    answer([lv("s1"), lv("s2")]);
    expect(getPulse("s1")?.spans).toEqual([{ run: "working", from: T - 30, to: T }]);
    expect(getPulse("s2")).toBeNull();
  });
});

describe("usePulse", () => {
  let seen: PulseSeries | null = null;
  let renders = 0;
  function Probe({ sid, drawnTo }: { sid: string | undefined; drawnTo?: number }) {
    seen = usePulse(sid, drawnTo);
    renders += 1;
    return null;
  }
  beforeEach(() => {
    seen = null;
    renders = 0;
  });

  it("is null without a session id or before anything was recorded", () => {
    const r = render(<Probe sid={undefined} />);
    expect(seen).toBeNull();
    r.rerender(<Probe sid="s1" />);
    expect(seen).toBeNull();
  });

  it("follows the store: what the host records reaches a mounted reader", () => {
    mount(<Probe sid="s1" />);
    expect(seen).toBeNull();
    answer([lv("s1")]);
    expect(seen).toBe(getPulse("s1"));
    expect(seen).toMatchObject({ since: T - 30, spans: [{ run: "working", from: T - 30, to: T }] });
    clock(T + 10);
    answer([lv("s1")]);
    expect(seen).toMatchObject({ spans: [{ run: "working", from: T - 30, to: T + 10 }] });
  });

  it("re-renders for its own session only", () => {
    act(() => recordLive([lv("s1"), lv("s2")], T));
    render(<Probe sid="s1" />);
    const before = renders;
    const held = seen;
    act(() => recordLive([lv("s2", { state: "stalled" })], T + 10));
    expect(renders).toBe(before);
    expect(seen).toBe(held);
    act(() => recordLive([lv("s1")], T + 20));
    expect(renders).toBe(before + 1);
    expect(seen).toMatchObject({ spans: [{ run: "working", from: T - 30, to: T + 20 }] });
  });

  it("a poll that changes nothing renders nothing in a reader that draws up to a fixed moment", () => {
    const rows = [lv("s1", { status: { context_pct: 42 } })];
    const tree = (drawnTo: number) => (
      <QueryClientProvider client={qc}>
        <PulseHost />
        <Probe sid="s1" drawnTo={drawnTo} />
      </QueryClientProvider>
    );
    const r = render(tree(T));
    answer(rows);
    const before = renders;
    clock(T + 10);
    answer(rows);
    clock(T + 20);
    answer(rows);
    expect(renders).toBe(before);
    // The reader's own tick moves the window on: what the quiet polls recorded is all there.
    r.rerender(tree(T + 20));
    expect(seen).toMatchObject({ spans: [{ run: "working", from: T - 30, to: T + 20 }] });
    // A poll that changes a value is drawn at once.
    const held = renders;
    clock(T + 30);
    answer([lv("s1", { status: { context_pct: 50 } })]);
    expect(renders).toBe(held + 1);
    expect(seen?.ctx.at(-1)).toEqual({ t: T + 30, v: 50 });
  });

  it("switching the session id switches the series; a forgotten session reads null", () => {
    act(() => recordLive([lv("s1"), lv("s2", { state: "waiting" })], T));
    const r = render(<Probe sid="s1" />);
    expect(seen).toMatchObject({ spans: [{ run: "working" }] });
    r.rerender(<Probe sid="s2" />);
    expect(seen).toMatchObject({ spans: [{ run: "idle" }] });
    act(() => __resetPulse());
    expect(seen).toBeNull();
  });
});
