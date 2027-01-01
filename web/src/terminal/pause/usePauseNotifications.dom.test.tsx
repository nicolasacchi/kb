// @vitest-environment jsdom
//
// `[terminal.pause] notify`: off silences every pause toast, and turning it on again replays nothing.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { TermMemoryView } from "../../api/generated/TermMemoryView";
import type { TermRow } from "../../api/terms";

const info = vi.hoisted(() => vi.fn<(text: string) => void>());
vi.mock("../../lib/toast", () => ({ toast: { info, ok: vi.fn(), err: vi.fn() } }));

import { PAUSE_BATCH_MS, PauseNotifier } from "./usePauseNotifications";
import { TERM_MEMORY_KEY } from "./usePause";
import { endedOf } from "./pauseTestKit";
import { FakeLocks, installLocks } from "../notify/pageLocksKit";
import { notePlaces } from "../notify/places";
import { __resetPages, sayPage } from "../notify/windows";

const mem = (o: Partial<TermMemoryView>): TermMemoryView => ({
  mode: "on",
  notify: true,
  state: "calm",
  brake: false,
  nothing_idle: false,
  psi_full_avg10: 0,
  swap_pct: 0,
  mem_available_bytes: 1,
  mem_total_bytes: 2,
  sessions: 1,
  candidates: [],
  last_acts: [],
  would_pause_7d: 0,
  ...o,
});
const row = (id: string, paused: boolean): TermRow => ({
  id,
  harness: "claude",
  cwd: "/w/a",
  started_unix: 100,
  resume_sid: null,
  pane_pid: null,
  cols: null,
  rows: null,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: `sid-${id}`,
  ...(paused ? { ended: endedOf() } : {}),
});

let qc: QueryClient;
let rerender: (ui: React.ReactElement) => void;
const page = (terms: TermRow[]) => (
  <QueryClientProvider client={qc}>
    <MemoryRouter>
      <PauseNotifier settled terms={terms} live={[]} />
    </MemoryRouter>
  </QueryClientProvider>
);
const show = (terms: TermRow[]): void => act(() => rerender(page(terms)));
const setMem = async (o: Partial<TermMemoryView>): Promise<void> => {
  await act(async () => {
    qc.setQueryData(TERM_MEMORY_KEY, mem(o));
    await vi.advanceTimersByTimeAsync(1);
  });
};
const batch = (): Promise<void> => act(async () => void (await vi.advanceTimersByTimeAsync(PAUSE_BATCH_MS)));

beforeEach(() => {
  vi.useFakeTimers();
  info.mockReset();
  qc = new QueryClient();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function start(notify: boolean): void {
  qc.setQueryData(TERM_MEMORY_KEY, mem({ notify }));
  ({ rerender } = render(page([row("a", false), row("b", false)])));
}

describe("PauseNotifier", () => {
  it("on: a pause and `nothing idle` are said", async () => {
    start(true);
    show([row("a", true), row("b", false)]);
    await batch();
    expect(info).toHaveBeenCalledTimes(1);
    await setMem({ state: "tight", nothing_idle: true });
    expect(info).toHaveBeenCalledTimes(2);
  });

  it("off: nothing is said, and turning it on replays nothing", async () => {
    start(false);
    show([row("a", true), row("b", false)]);
    await batch();
    await setMem({ notify: false, state: "tight", nothing_idle: true });
    await setMem({ notify: true, state: "tight", nothing_idle: true });
    await batch();
    expect(info).not.toHaveBeenCalled();
    show([row("a", true), row("b", true)]);
    await batch();
    expect(info).toHaveBeenCalledTimes(1);
  });

  it("turned off while a pause waits for its batch: it is dropped", async () => {
    start(true);
    show([row("a", true), row("b", false)]);
    await setMem({ notify: false });
    await batch();
    expect(info).not.toHaveBeenCalled();
  });

  it("with a window for each project, each says its own pauses, and one of them that memory is short", async () => {
    const locks = new FakeLocks();
    const uninstall = installLocks(locks);
    notePlaces([
      { term: { id: "a" }, project: "alpha", group: null },
      { term: { id: "b" }, project: "beta", group: null },
    ]);
    sayPage({ here: false, hub: true, terms: [], scope: "project:alpha", covers: false, seen: true });
    locks.open({ id: "0", hub: true, scope: "project:beta", covers: false, seen: true });
    start(true);
    show([row("a", true), row("b", true)]);
    await batch();
    expect(info).toHaveBeenCalledTimes(1);
    await setMem({ state: "tight", nothing_idle: true });
    expect(info).toHaveBeenCalledTimes(1);
    __resetPages();
    uninstall();
    notePlaces([]);
  });
});
