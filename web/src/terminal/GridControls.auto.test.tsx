// @vitest-environment jsdom
// FUTERMFIT — entering or leaving full screen fits the grid to the window by
// itself: the same Fit action, once the host box has settled, that never asks,
// never toasts and never sends a take that would not change the grid.

import { StrictMode, act } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  AUTO_FIT_SETTLE_MS,
  CLOSE_EXIT_WAIT_MS,
  CLOSE_TAKE_WAIT_MS,
  FONT_STEP_MS,
  OWNER_WAIT_MS,
  OPEN_FIT_FRESH_S,
  WINDOW_SETTLE_MS,
  useGridActions,
  type GridActions,
  type GridControlsProps,
} from "./GridControls";
import { ELSEWHERE_OWNER, trustedOwner } from "./gridOwner";
import { announceLayout } from "./layoutSignal";
import { resetKeyboardBaselineForTests } from "./phone/keyboardOpen";
import { TERM_FONT_KEY, __resetTermFont, readTermFont } from "./termFont";
import { STALE_CONFIRM_MS, useTerms } from "./useTerms";
import type { ConfirmFn } from "./phone/driveApi";
import { mount, rigFetch, settle, type FetchRig, type Mounted } from "./phone/driveTestkit";

const confirmMock = vi.fn<ConfirmFn>(async () => true);
const toastErr = vi.fn();
vi.mock("../lib/toast", () => ({ toast: { err: (m: string) => toastErr(m), ok: vi.fn(), info: vi.fn() } }));
// What the daemon answers to the real list read (`useTerms`), for the tests that use it.
const wire = vi.hoisted(() => ({ reads: 0, answer: async (): Promise<unknown[]> => [] }));
vi.mock("../api/terms", async (orig) => ({
  ...(await orig<typeof import("../api/terms")>()),
  listTerms: () => {
    wire.reads += 1;
    return wire.answer();
  },
}));

// The host box as the panel would measure it, and the cell xterm renders at the reference font.
const NORMAL = { w: 862, h: 614 };
const FULL = { w: 1264, h: 676 };
const CELL = { w: 8, h: 18, dpr: 1 };
const dimsOf = (b: { w: number; h: number }) => ({ cols: Math.floor(b.w / CELL.w), rows: Math.floor(b.h / CELL.h) });
/** The cell at a text size, as the panel would measure it: CELL at the default 14 px. */
const cellAt = (px: number) => ({ w: Math.round(px * 0.6), h: Math.round(px * 1.32), dpr: 1 });
const dimsAt = (b: { w: number; h: number }, px: number) => ({ cols: Math.floor(b.w / cellAt(px).w), rows: Math.floor(b.h / cellAt(px).h) });

let m: Mounted | null = null;
let rig: FetchRig;
let qc: QueryClient;
let box: { w: number; h: number } | null;
let clock: number;
let frames: Array<() => void>;
const said: string[] = [];
const order: string[] = [];

interface Over {
  fullscreen?: boolean;
  barHidden?: boolean;
  covered?: boolean;
  owner?: string | null;
  /** The list cannot vouch for the grid's owner (the panel passes `undefined`). */
  ownerUnknown?: boolean;
  /** Another browser chose the size; false: it is gone since. */
  elsewhere?: boolean;
  termId?: string;
  live?: boolean;
  streamGrid?: { cols: number; rows: number } | null;
  fitOnOpen?: boolean;
  /** The stream's phase as the panel passes it (`live` above is what `canAutoFit` answers). */
  streamLive?: boolean;
  startedUnix?: number;
  phone?: boolean;
  /** React's development check: every effect runs, is cleaned up and runs again. */
  strict?: boolean;
}
let over: Over;

let acts: GridActions;
function Probe(props: GridControlsProps) {
  acts = useGridActions(props, confirmMock);
  return null;
}

/** The list as the daemon would answer it for `over`: a row for another grid size when it cannot vouch for this one. */
function listRows(): unknown[] {
  const grid = over.streamGrid === undefined ? { cols: 120, rows: 40 } : over.streamGrid;
  return [
    {
      id: over.termId ?? "abcd1234",
      cols: (grid?.cols ?? 0) + (over.ownerUnknown ? 1 : 0),
      rows: grid?.rows ?? 0,
      grid_owner: over.owner ?? null,
      ...(over.elsewhere === undefined ? {} : { grid_browser: { id: "phone000phone000", here: over.elsewhere } }),
      stale: false,
    },
  ];
}

function render(): void {
  // The rows the panel is rendered with are the ones in the cache, as old as they were.
  qc.setQueryData(["terms"], listRows(), { updatedAt: qc.getQueryState(["terms"])?.dataUpdatedAt });
  const el = (
    <QueryClientProvider client={qc}>
      <Probe
        termId={over.termId ?? "abcd1234"}
        harness="omp"
        viewer="ws-abc1234567"
        owner={over.ownerUnknown ? undefined : over.elsewhere ? ELSEWHERE_OWNER : (over.owner ?? null)}
        measureWindow={(font) => {
          order.push("measure");
          const px = font ?? readTermFont();
          return box ? { width: box.w, height: box.h, font: px, cellW: 0.6, cellH: 1.32, cell: cellAt(px) } : null;
        }}
        onBeforeFit={() => order.push("before")}
        say={(s) => said.push(s)}
        fullscreen={over.fullscreen}
        barHidden={over.barHidden}
        covered={over.covered}
        fitOnOpen={over.fitOnOpen}
        live={over.streamLive}
        phone={over.phone}
        startedUnix={over.startedUnix}
        canAutoFit={() => over.live !== false && over.phone !== true}
        streamGrid={() => (over.streamGrid === undefined ? { cols: 120, rows: 40 } : over.streamGrid)}
      />
    </QueryClientProvider>
  );
  const tree = over.strict ? <StrictMode>{el}</StrictMode> : el;
  if (m) act(() => m!.root.render(tree));
  else m = mount(tree);
}

const set = (patch: Over): void => {
  over = { ...over, ...patch };
  render();
};

/** Run `n` animation frames, each followed by what it scheduled in React and in promises. */
async function frame(n = 1): Promise<void> {
  for (let i = 0; i < n; i += 1) {
    clock += 16;
    const due = frames;
    frames = [];
    await act(async () => {
      for (const f of due) f();
      await Promise.resolve();
    });
    await settle(4);
  }
}

const takes = (): unknown[] => rig.calls.filter((c) => c.url.endsWith("/take-size")).map((c) => c.json);

// The terminal list as the hook reads it (`["terms"]`): how often it was read, what a read does, and
// when the data in hand was read. By default it was read "after" anything a test does, so only the
// tests about that read have to make it old.
let listReads = 0;
let onListRead: (() => void) | null = null;
let listRead: (() => Promise<void>) | null = null;
const listIsOld = (): void => void qc.setQueryData(["terms"], listRows(), { updatedAt: 1 });

beforeEach(() => {
  rig = rigFetch();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  toastErr.mockReset();
  said.length = 0;
  order.length = 0;
  qc = new QueryClient();
  listReads = 0;
  onListRead = null;
  listRead = null;
  qc.setQueryDefaults(["terms"], {
    retry: false,
    queryFn: async () => {
      listReads += 1;
      if (listRead) await listRead();
      onListRead?.();
      return listRows();
    },
  });
  over = { fullscreen: false };
  qc.setQueryData(["terms"], listRows(), { updatedAt: Date.now() + 3_600_000 });
  box = { ...NORMAL };
  clock = 1000;
  frames = [];
  vi.stubGlobal("requestAnimationFrame", (f: () => void) => {
    frames.push(f);
    return frames.length;
  });
  vi.stubGlobal("cancelAnimationFrame", () => {
    frames = [];
  });
  vi.spyOn(performance, "now").mockImplementation(() => clock);
});

afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  window.localStorage.removeItem(TERM_FONT_KEY);
  __resetTermFont();
});

describe("entering and leaving full screen fits the grid to the window", () => {
  it("entering: one take, with the dims of the box once it has held still for two frames", async () => {
    render();
    await frame(3);
    expect(takes()).toEqual([]);
    // The state changes; the box follows over the next frames.
    set({ fullscreen: true });
    box = { w: FULL.w, h: NORMAL.h };
    await frame();
    box = { ...FULL };
    await frame();
    expect(takes()).toEqual([]);
    await frame();
    expect(takes()).toEqual([{ ...dimsOf(FULL), viewer: "ws-abc1234567" }]);
    expect(said).toEqual([`Grid set to ${dimsOf(FULL).cols}x${dimsOf(FULL).rows}.`]);
    await frame(5);
    expect(takes()).toHaveLength(1);
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("leaving: one take, with the dims of the settled normal box, measured after the panel was brought into view", async () => {
    over = { fullscreen: true, streamGrid: dimsOf(FULL) };
    box = { ...FULL };
    render();
    await frame(3);
    expect(takes()).toEqual([]);
    order.length = 0;
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(3);
    expect(takes()).toEqual([{ ...dimsOf(NORMAL), viewer: "ws-abc1234567" }]);
    // `onBeforeFit` ran right before the measurement the take was planned from.
    expect(order.slice(-2)).toEqual(["before", "measure"]);
  });

  it("a grid owned by another kind of client is left alone: no take, no confirm, one sentence that names the owner", async () => {
    over = { fullscreen: false, owner: "desk-1" };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([]);
    expect(confirmMock).not.toHaveBeenCalled();
    expect(said).toEqual(["The grid is owned by desk-1; Fit to window takes it."]);
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("a local attach is outranked as on a click: the take goes out without asking", async () => {
    over = { fullscreen: false, owner: "local:9" };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toHaveLength(1);
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("the grid the stream already shows is not taken again, and nothing is said", async () => {
    over = { fullscreen: false, streamGrid: dimsOf(FULL) };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("two quick toggles: the first is dropped, one take goes out for the final box", async () => {
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame();
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(6);
    // The stream shows 120x40, so the final (normal) box is a real change: exactly that one take.
    expect(takes()).toEqual([{ ...dimsOf(NORMAL), viewer: "ws-abc1234567" }]);
  });

  it("unmounting before the box settled sends nothing", async () => {
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame();
    m!.unmount();
    m = null;
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("a terminal id change cancels the pending fit and is not itself a reason to fit", async () => {
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame();
    set({ termId: "ffff0000", fullscreen: false });
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("a refused take is said on the status line and never toasted", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("offline"))));
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(said).toEqual(["Could not reach the terminal"]);
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("the runner's own refusal (409) is said verbatim, with no toast", async () => {
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "grid is owned by desk-1" });
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(said).toEqual(["grid is owned by desk-1"]);
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("never while the stream is not live", async () => {
    over = { fullscreen: false, live: false };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("a box that never holds still is taken as it is after the settle budget", async () => {
    render();
    set({ fullscreen: true });
    let w = 900;
    for (let i = 0; i < 6; i += 1) {
      w += 10;
      box = { w, h: FULL.h };
      await frame();
    }
    expect(takes()).toEqual([]);
    clock += AUTO_FIT_SETTLE_MS;
    box = { ...FULL };
    await frame();
    expect(takes()).toEqual([{ ...dimsOf(FULL), viewer: "ws-abc1234567" }]);
  });

  it("while a take is in flight the next fit waits, then runs once for the box of that moment", async () => {
    const pending: Array<(r: Response) => void> = [];
    const bodies: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((_url: string, init: RequestInit) => {
        bodies.push(JSON.parse(String(init.body)));
        return new Promise<Response>((res) => pending.push(res));
      }),
    );
    const ok = (b: { w: number; h: number }): Response =>
      new Response(JSON.stringify({ ...dimsOf(b), owner: "kb-term" }), { status: 200, headers: { "Content-Type": "application/json" } });
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(bodies).toHaveLength(1);
    // The reader leaves again before the runner answered.
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(6);
    expect(bodies).toHaveLength(1);
    await act(async () => {
      pending[0](ok(FULL));
      await Promise.resolve();
    });
    await frame(6);
    expect(bodies).toEqual([
      { ...dimsOf(FULL), viewer: "ws-abc1234567" },
      { ...dimsOf(NORMAL), viewer: "ws-abc1234567" },
    ]);
  });

  it("the first render and a re-render with the same state send nothing", async () => {
    over = { fullscreen: true };
    box = { ...FULL };
    render();
    render();
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("without the full-screen state there is no automatic fit", async () => {
    over = {};
    render();
    set({ owner: "kb-term" });
    await frame(6);
    expect(takes()).toEqual([]);
  });
});

describe("hiding the title bar in full screen", () => {
  it("one take when it is hidden and one when it is back for good, each for the box of then; a render between them takes nothing", async () => {
    over = { fullscreen: true, barHidden: false };
    render();
    await frame(4);
    expect(takes()).toHaveLength(0);
    box = { w: FULL.w, h: FULL.h + 26 };
    set({ barHidden: true });
    await frame(4);
    expect(takes()).toEqual([{ ...dimsOf(box), viewer: "ws-abc1234567" }]);
    // The bar comes over the text and goes: the panel renders, its box is the same.
    set({});
    await frame(4);
    expect(takes()).toHaveLength(1);
    over.streamGrid = dimsOf(box);
    box = { ...FULL };
    set({ barHidden: false });
    await frame(4);
    expect(takes()).toHaveLength(2);
    expect(takes()[1]).toEqual({ ...dimsOf(FULL), viewer: "ws-abc1234567" });
  });

  it("entering with the bar hidden is one take, like any entering; outside full screen the setting takes nothing", async () => {
    render();
    set({ barHidden: true });
    await frame(4);
    expect(takes()).toHaveLength(0);
    box = { w: FULL.w, h: FULL.h + 26 };
    set({ fullscreen: true });
    await frame(4);
    expect(takes()).toHaveLength(1);
  });

  it("goes by the rules of entering: another client's grid is left alone, and it is said", async () => {
    over = { fullscreen: true, barHidden: false, owner: "desk-1" };
    render();
    box = { w: FULL.w, h: FULL.h + 26 };
    set({ barHidden: true });
    await frame(4);
    expect(takes()).toHaveLength(0);
    expect(said).toHaveLength(1);
  });
});

describe("until the stream reports an accepted take, that take's size is the grid the session has", () => {
  const V = "ws-abc1234567";
  const inline = { ...dimsOf(NORMAL), viewer: V };
  const full = { ...dimsOf(FULL), viewer: V };

  it("leaving full screen before the stream followed the full-screen take still takes the inline size", async () => {
    // The inline grid already fits its box, and the stream keeps showing it: the resize has not arrived.
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([full]);
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(4);
    expect(takes()).toEqual([full, inline]);
  });

  it("the mirror: entering again right after leaving still takes the full-screen size", async () => {
    over = { fullscreen: true, streamGrid: dimsOf(FULL) };
    box = { ...FULL };
    render();
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(4);
    expect(takes()).toEqual([inline]);
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([inline, full]);
  });

  it("the take that was in flight when the reader left is the one the final pass is compared with", async () => {
    const pending: Array<(r: Response) => void> = [];
    const bodies: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((_url: string, init: RequestInit) => {
        bodies.push(JSON.parse(String(init.body)));
        return new Promise<Response>((res) => pending.push(res));
      }),
    );
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(bodies).toEqual([full]);
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(4);
    await act(async () => {
      pending[0](new Response(JSON.stringify({ ...dimsOf(FULL), owner: "kb-term" }), { status: 200, headers: { "Content-Type": "application/json" } }));
      await Promise.resolve();
    });
    await frame(6);
    expect(bodies).toEqual([full, inline]);
  });

  it("the runner's answer is the size remembered, not the one asked for", async () => {
    // The runner clamps the full-screen take to the grid the stream already shows.
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    rig.reply(200, { ...dimsOf(NORMAL), owner: "kb-term" });
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([full]);
    // Leaving plans the inline size, which is what the runner said the grid is: nothing to send.
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(4);
    expect(takes()).toEqual([full]);
  });

  it("once the stream moved it is the truth again: its grid, not the remembered take, decides", async () => {
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([full]);
    // The stream follows that take, then another client resizes the session back to the inline size.
    set({ streamGrid: dimsOf(FULL) });
    set({ fullscreen: false });
    set({ streamGrid: dimsOf(NORMAL) });
    box = { ...NORMAL };
    await frame(4);
    expect(takes()).toEqual([full]);
    // And a stream that shows another grid than the plan is taken, whatever was accepted before.
    set({ streamGrid: { cols: 90, rows: 30 } });
    set({ fullscreen: true });
    set({ fullscreen: false });
    await frame(4);
    expect(takes()).toEqual([full, inline]);
  });

  it("a refused take is not remembered: the stream's grid still decides", async () => {
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "grid is owned by desk-1" });
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([full]);
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(4);
    expect(takes()).toEqual([full]);
  });
});

describe("closing the panel from full screen is a leave: the page's grid is handed back before the panel goes", () => {
  const V = "ws-abc1234567";
  const inline = { ...dimsOf(NORMAL), viewer: V };
  const full = { ...dimsOf(FULL), viewer: V };
  let errors: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    errors = vi.spyOn(console, "error").mockImplementation(() => {});
  });

  /** The panel in full screen, its entering take answered: the session has the full-screen grid. */
  async function inFullScreen(): Promise<void> {
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([full]);
  }
  /** What the panel's Close does: full screen is asked to exit, then the close waits on `leaveThen`. */
  function close(done: () => void): void {
    act(() => acts.leaveThen(done));
    set({ fullscreen: false });
    box = { ...NORMAL };
  }
  const unmount = (): void => {
    m?.unmount();
    m = null;
  };

  it("right after the entering take was answered: exactly one more take, for the inline box, sent before the panel goes", async () => {
    await inFullScreen();
    let sentWhenClosed = -1;
    const done = vi.fn(() => {
      sentWhenClosed = takes().length;
      unmount();
    });
    close(done);
    expect(done).not.toHaveBeenCalled();
    await frame(3);
    expect(takes()).toEqual([full, inline]);
    expect(done).toHaveBeenCalledTimes(1);
    expect(sentWhenClosed).toBe(2);
    await frame(8);
    expect(takes()).toHaveLength(2);
    // The answer arrived after the unmount: nothing was said, nothing was set.
    expect(said).toEqual([`Grid set to ${dimsOf(FULL).cols}x${dimsOf(FULL).rows}.`]);
    expect(errors).not.toHaveBeenCalled();
  });

  it("the close does not wait for the leaving take's answer", async () => {
    await inFullScreen();
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(() => {})));
    const done = vi.fn();
    close(done);
    await frame(3);
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("while the entering take is still unanswered: one more take, after its answer, then the panel goes", async () => {
    const pending: Array<(r: Response) => void> = [];
    const bodies: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((_url: string, init: RequestInit) => {
        bodies.push(JSON.parse(String(init.body)));
        return new Promise<Response>((res) => pending.push(res));
      }),
    );
    const ok = (b: { w: number; h: number }): Response =>
      new Response(JSON.stringify({ ...dimsOf(b), owner: "kb-term" }), { status: 200, headers: { "Content-Type": "application/json" } });
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(bodies).toEqual([full]);
    const done = vi.fn(unmount);
    close(done);
    await frame(6);
    // The inline box has settled; the entering take is still out, so nothing else is sent and the panel stays.
    expect(bodies).toEqual([full]);
    expect(done).not.toHaveBeenCalled();
    await act(async () => {
      pending[0](ok(FULL));
      await Promise.resolve();
    });
    await settle(6);
    expect(bodies).toEqual([full, inline]);
    expect(done).toHaveBeenCalledTimes(1);
    await act(async () => {
      pending[1](ok(NORMAL));
      await Promise.resolve();
    });
    await frame(8);
    expect(bodies).toHaveLength(2);
    expect(said).toEqual([`Grid set to ${dimsOf(FULL).cols}x${dimsOf(FULL).rows}.`]);
    expect(errors).not.toHaveBeenCalled();
  });

  it("an entering take that is never answered holds the close only so long: the leaving take is sent after the cap", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const bodies: unknown[] = [];
      vi.stubGlobal(
        "fetch",
        vi.fn((_url: string, init: RequestInit) => {
          bodies.push(JSON.parse(String(init.body)));
          return new Promise<Response>(() => {});
        }),
      );
      over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
      render();
      set({ fullscreen: true });
      box = { ...FULL };
      for (let i = 0; i < 4; i += 1) {
        clock += 16;
        const due = frames;
        frames = [];
        await act(async () => {
          for (const f of due) f();
          await Promise.resolve();
        });
      }
      expect(bodies).toEqual([full]);
      const done = vi.fn();
      close(done);
      for (let i = 0; i < 4; i += 1) {
        clock += 16;
        const due = frames;
        frames = [];
        act(() => {
          for (const f of due) f();
        });
      }
      expect(done).not.toHaveBeenCalled();
      expect(bodies).toEqual([full]);
      act(() => {
        vi.advanceTimersByTime(CLOSE_TAKE_WAIT_MS);
      });
      // The stream never followed the unanswered take and still shows the inline grid: the leaving
      // take is sent all the same, because the session may have the full-screen grid by now.
      expect(bodies).toEqual([full, inline]);
      expect(done).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("where the automatic take is not allowed the panel closes at once: no request, no frame waited for", async () => {
    for (const blocked of [{ live: false }, { phone: true }, { owner: "desk-1" }] as Over[]) {
      over = { fullscreen: true, streamGrid: dimsOf(FULL), ...blocked };
      box = { ...FULL };
      render();
      // The panel goes in the same call, as the real close does.
      const done = vi.fn(unmount);
      act(() => acts.leaveThen(done));
      expect(done).toHaveBeenCalledTimes(1);
      await frame(6);
      expect(takes()).toEqual([]);
      expect(done).toHaveBeenCalledTimes(1);
    }
    expect(said).toEqual([]);
  });

  it("an inline box the session's grid already fits: no request, and the panel goes once that is measured", async () => {
    // Full screen was entered but its take was refused: the session still has the inline grid.
    over = { fullscreen: false, streamGrid: dimsOf(NORMAL) };
    render();
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "busy" });
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    expect(takes()).toEqual([full]);
    const done = vi.fn();
    close(done);
    await frame(3);
    expect(done).toHaveBeenCalledTimes(1);
    expect(takes()).toEqual([full]);
  });

  it("the inline box is measured only once full screen reports off, however long the browser takes to leave it", async () => {
    await inFullScreen();
    const done = vi.fn();
    // Close: the exit was asked for, but the panel is still in full screen and its box holds still.
    act(() => acts.leaveThen(done));
    await frame(12);
    expect(takes()).toEqual([full]);
    expect(done).not.toHaveBeenCalled();
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(3);
    expect(takes()).toEqual([full, inline]);
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("full screen that never reports off is not waited for forever", async () => {
    await inFullScreen();
    const done = vi.fn();
    act(() => acts.leaveThen(done));
    await frame(Math.ceil(CLOSE_EXIT_WAIT_MS / 16) + 4);
    expect(done).toHaveBeenCalledTimes(1);
    // The box it could measure is still the full-screen one, which the grid fits: nothing to send.
    expect(takes()).toEqual([full]);
  });

  it("the automatic leaving fit does not send a second take for the same close", async () => {
    await inFullScreen();
    const done = vi.fn();
    close(done);
    await frame(12);
    expect(takes()).toEqual([full, inline]);
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("a second Close while the first is waiting changes nothing", async () => {
    await inFullScreen();
    const done = vi.fn();
    const again = vi.fn();
    close(done);
    act(() => acts.leaveThen(again));
    await frame(6);
    expect(done).toHaveBeenCalledTimes(1);
    expect(again).not.toHaveBeenCalled();
    expect(takes()).toEqual([full, inline]);
  });

  it("a panel that unmounts for another reason while in full screen sends nothing", async () => {
    await inFullScreen();
    unmount();
    await frame(8);
    expect(takes()).toEqual([full]);
    expect(errors).not.toHaveBeenCalled();
  });
});

describe("the grid follows the window: a window resize and the reader's side panels", () => {
  const V = "ws-abc1234567";
  const WIDE = { w: 1210, h: 614 };
  const take = (b: { w: number; h: number }) => ({ ...dimsOf(b), viewer: V });
  let visibility: string;

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    visibility = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
    // The web owns a grid that fits the inline box.
    over = { fullscreen: false, owner: "kb-term", streamGrid: dimsOf(NORMAL) };
  });
  afterEach(() => {
    vi.useRealTimers();
    Reflect.deleteProperty(document, "visibilityState");
  });

  const resize = (): void => act(() => void window.dispatchEvent(new Event("resize")));
  /** Let `ms` pass on the timers, then what they started in React and in promises. */
  async function pass(ms: number): Promise<void> {
    clock += ms;
    await act(async () => {
      vi.advanceTimersByTime(ms);
      for (let i = 0; i < 6; i += 1) await Promise.resolve();
    });
  }
  const show = (state: string): void => {
    visibility = state;
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
  };
  const drop = (): void => {
    m?.unmount();
    m = null;
  };

  it("a burst of 30 resize events over a second: exactly one take, 250 ms after the last, for the final box", async () => {
    render();
    for (let i = 1; i <= 30; i += 1) {
      box = { w: NORMAL.w + i * 12, h: NORMAL.h + i * 4 };
      resize();
      await pass(33);
      expect(takes()).toEqual([]);
    }
    const final = { ...box! };
    // 33 ms have passed since the last event.
    await pass(WINDOW_SETTLE_MS - 33 - 1);
    expect(takes()).toEqual([]);
    await pass(1);
    expect(takes()).toEqual([take(final)]);
    await pass(2000);
    await frame(6);
    expect(takes()).toHaveLength(1);
    // It is not said, the page is not scrolled for it, and nobody is asked.
    expect(said).toEqual([]);
    expect(order).not.toContain("before");
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("a follow the runner refuses, or that cannot reach it, says nothing and raises no toast", async () => {
    render();
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "grid is owned by desk-1" });
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(takes()).toEqual([take(WIDE)]);
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("offline"))));
    act(() => announceLayout("right-panel"));
    box = { w: 1000, h: 614 };
    await frame(4);
    expect(said).toEqual([]);
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("a box that is still moving when the wait ends is waited for again", async () => {
    render();
    box = { w: 1000, h: 614 };
    resize();
    await pass(200);
    // No event, but the layout is still settling.
    box = { ...WIDE };
    await pass(50);
    expect(takes()).toEqual([]);
    await pass(WINDOW_SETTLE_MS);
    expect(takes()).toEqual([take(WIDE)]);
  });

  it("the reader closes the right panel: one take for the box once it held still for two frames", async () => {
    render();
    act(() => announceLayout("right-panel"));
    box = { w: 1000, h: 614 };
    await frame();
    box = { ...WIDE };
    await frame();
    expect(takes()).toEqual([]);
    await frame();
    expect(takes()).toEqual([take(WIDE)]);
    await frame(6);
    await pass(1000);
    expect(takes()).toHaveLength(1);
  });

  it("the reader switches the left column between list and rail: one take", async () => {
    render();
    act(() => announceLayout("left-column"));
    box = { ...WIDE };
    await frame(3);
    expect(takes()).toEqual([take(WIDE)]);
  });

  it("a panel whose box starts to move only some frames after the click is still followed", async () => {
    render();
    act(() => announceLayout("left-column"));
    // The column mounts its content first: the box holds still at its old size for a while.
    await frame(6);
    expect(takes()).toEqual([]);
    box = { w: 774, h: 614 };
    await frame(3);
    expect(takes()).toEqual([take({ w: 774, h: 614 })]);
  });

  it("a gesture that moves nothing sends nothing, even over a grid that does not fit this window (another window set it)", async () => {
    over = { ...over, streamGrid: { cols: 187, rows: 54 } };
    render();
    act(() => announceLayout("right-panel"));
    await frame(4);
    // Still waiting for the box to move.
    expect(frames).toHaveLength(1);
    await frame(Math.ceil(AUTO_FIT_SETTLE_MS / 16) + 4);
    expect(takes()).toEqual([]);
    expect(frames).toHaveLength(0);
    await pass(2000);
    expect(takes()).toEqual([]);
  });

  it("the reader window leaving full screen is followed where the box stands: a window resized under it is caught up with", async () => {
    over = { ...over, streamGrid: { cols: 90, rows: 30 } };
    render();
    act(() => announceLayout("reader"));
    await frame(3);
    expect(takes()).toEqual([take(NORMAL)]);
  });

  it.each(["panes", "left-edge"] as const)("a pane beside this one, or the edge of the left column, at rest (%s): followed once where the box stands, and in silence", async (cause) => {
    render();
    // Told after the change: the box is the new one already.
    box = { w: 440, h: 614 };
    act(() => announceLayout(cause));
    await frame(3);
    expect(takes()).toEqual([take({ w: 440, h: 614 })]);
    expect(said).toEqual([]);
    await frame(6);
    await pass(1000);
    expect(takes()).toHaveLength(1);
  });

  describe("under another terminal's full screen", () => {
    it("nothing is sent; the box is compared once it is seen again", async () => {
      render();
      set({ covered: true });
      box = { ...WIDE };
      resize();
      await pass(WINDOW_SETTLE_MS);
      await frame(4);
      expect(takes()).toEqual([]);
      set({ covered: false });
      await frame(4);
      expect(takes()).toEqual([take(WIDE)]);
      await pass(1000);
      await frame(4);
      expect(takes()).toHaveLength(1);
    });

    it("a box that is what it was takes nothing", async () => {
      render();
      set({ covered: true });
      box = { ...WIDE };
      resize();
      await pass(WINDOW_SETTLE_MS);
      box = { ...NORMAL };
      set({ covered: false });
      await frame(60);
      await pass(1000);
      expect(takes()).toEqual([]);
    });

    it("a resize that was being waited for when it began is not followed under it", async () => {
      render();
      box = { ...WIDE };
      resize();
      set({ covered: true });
      await pass(WINDOW_SETTLE_MS);
      await frame(4);
      expect(takes()).toEqual([]);
    });

    it("the keyboard goes to the other one: one take for the pane that comes on screen, none for the one that is covered", async () => {
      // This one was full screen, and the other one is now.
      over = { fullscreen: true, streamGrid: dimsOf(FULL) };
      box = { ...FULL };
      render();
      set({ fullscreen: false, covered: true });
      box = { ...NORMAL };
      await frame(60);
      await pass(1000);
      expect(takes()).toEqual([]);
      // Back in full screen: the grid is the one it had, so nothing is sent.
      set({ fullscreen: true, covered: false });
      box = { ...FULL };
      await frame(60);
      expect(takes()).toEqual([]);
      // Covered again, and the page comes back: the box is the page's, with one take.
      set({ fullscreen: false, covered: true });
      box = { ...NORMAL };
      await frame(4);
      set({ covered: false });
      await frame(6);
      expect(takes()).toEqual([take(NORMAL)]);
    });

    it("one that comes on screen for the first time is fitted once", async () => {
      over = { fullscreen: false, covered: true, streamLive: true };
      render();
      await frame(6);
      expect(takes()).toEqual([]);
      set({ covered: false, fullscreen: true });
      box = { ...FULL };
      await frame(6);
      await pass(1000);
      await frame(6);
      expect(takes()).toEqual([take(FULL)]);
    });
  });

  it("the reader gives the box back in full screen: the grid follows it there too", async () => {
    over = { fullscreen: true };
    box = { ...FULL };
    render();
    act(() => announceLayout("panes"));
    await frame(4);
    expect(takes()).toEqual([]);
    act(() => announceLayout("reader"));
    await frame(4);
    expect(takes()).toEqual([take(FULL)]);
  });

  it("what is told about another terminal of the page is not this one's", async () => {
    over = { ...over, streamGrid: { cols: 90, rows: 30 } };
    render();
    act(() => announceLayout("reader", "other"));
    await frame(4);
    expect(takes()).toEqual([]);
    act(() => announceLayout("reader", "abcd1234"));
    await frame(3);
    expect(takes()).toEqual([take(NORMAL)]);
  });

  describe("a touch device's soft keyboard", () => {
    // The page as `interactive-widget=resizes-content` makes it: the layout viewport shrinks with the
    // keyboard too. Nothing here tells the product what the height was before: it has to have read it.
    const viewport = { height: 800, scale: 1 };
    let coarse: boolean;
    let field: HTMLTextAreaElement;
    beforeEach(() => {
      coarse = true;
      viewport.height = 800;
      resetKeyboardBaselineForTests();
      vi.stubGlobal("matchMedia", (q: string) => ({ matches: q.includes("pointer: coarse") && coarse, media: q }) as unknown as MediaQueryList);
      Object.defineProperty(window, "visualViewport", { configurable: true, value: viewport });
      Object.defineProperty(window, "innerHeight", { configurable: true, get: () => viewport.height });
      field = document.createElement("textarea");
      document.body.appendChild(field);
      field.focus();
    });
    afterEach(() => {
      field.remove();
      Reflect.deleteProperty(window, "visualViewport");
      Reflect.deleteProperty(window, "innerHeight");
      resetKeyboardBaselineForTests();
    });
    /** The keyboard comes up: the page gets shorter and the window says `resize`. */
    const keyboardUp = (): void => {
      viewport.height = 450;
      box = { w: NORMAL.w, h: NORMAL.h - 350 };
      resize();
    };

    it("coming up resizes the page but takes nothing; going down again takes nothing either", async () => {
      render();
      keyboardUp();
      await pass(WINDOW_SETTLE_MS * 2);
      expect(takes()).toEqual([]);
      viewport.height = 800;
      box = { ...NORMAL };
      resize();
      await pass(WINDOW_SETTLE_MS * 2);
      expect(takes()).toEqual([]);
      expect(vi.getTimerCount()).toBe(0);
    });

    it("the same resize with a mouse (no soft keyboard there), or with no field focused, is followed", async () => {
      coarse = false;
      render();
      keyboardUp();
      await pass(WINDOW_SETTLE_MS);
      expect(takes()).toEqual([take({ w: NORMAL.w, h: NORMAL.h - 350 })]);
      m?.unmount();
      m = null;
      rig.calls.length = 0;
      coarse = true;
      field.blur();
      box = { ...NORMAL };
      render();
      keyboardUp();
      await pass(WINDOW_SETTLE_MS);
      expect(takes()).toEqual([take({ w: NORMAL.w, h: NORMAL.h - 350 })]);
    });
  });

  it("a box that changes with no cause (a banner above the terminal, a panel that changed by itself) takes nothing", async () => {
    render();
    box = { w: NORMAL.w, h: NORMAL.h - 60 };
    render();
    await frame(8);
    await pass(2000);
    box = { ...WIDE };
    render();
    await frame(8);
    await pass(2000);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("a grid held by a local attach or by another kind of owner is left alone, and nothing is said", async () => {
    for (const owner of ["local:9", "desk-1"]) {
      over = { fullscreen: false, owner, streamGrid: dimsOf(NORMAL) };
      render();
      box = { ...WIDE };
      resize();
      await pass(WINDOW_SETTLE_MS);
      act(() => announceLayout("right-panel"));
      await frame(4);
      expect(takes()).toEqual([]);
      m?.unmount();
      m = null;
      box = { ...NORMAL };
    }
    expect(said).toEqual([]);
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("a size another browser chose stays while that one is there; a press on Fit takes it without asking", async () => {
    over = { fullscreen: false, owner: "kb-term", elsewhere: true, streamGrid: { cols: 45, rows: 30 }, streamLive: true };
    render();
    await frame(4);
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    act(() => announceLayout("right-panel"));
    await frame(4);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
    await act(() => acts.fit());
    expect(takes()).toEqual([take(WIDE)]);
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("once that browser is gone this window follows its own size, once", async () => {
    over = { fullscreen: false, owner: "kb-term", elsewhere: true, streamGrid: { cols: 45, rows: 30 }, streamLive: true };
    render();
    await frame(4);
    // A list that cannot vouch for the size in between changes nothing.
    set({ ownerUnknown: true });
    await frame(4);
    expect(takes()).toEqual([]);
    set({ ownerUnknown: false, elsewhere: false });
    await frame(4);
    expect(takes()).toEqual([take(NORMAL)]);
    set({ streamGrid: dimsOf(NORMAL) });
    await frame(4);
    expect(takes()).toHaveLength(1);
  });

  it("a hidden page does not take it back, and an own size that stays the web's is no cause", async () => {
    over = { fullscreen: false, owner: "kb-term", elsewhere: true, streamGrid: { cols: 45, rows: 30 }, streamLive: true };
    render();
    await frame(4);
    show("hidden");
    set({ elsewhere: false });
    await frame(4);
    show("visible");
    set({});
    await frame(4);
    expect(takes()).toEqual([]);
  });

  it("a grid nobody owns is taken", async () => {
    over = { fullscreen: false, owner: null, streamGrid: dimsOf(NORMAL) };
    render();
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(takes()).toEqual([take(WIDE)]);
  });

  it("a hidden document takes nothing, and nothing is made up for when it is shown again", async () => {
    render();
    show("hidden");
    box = { ...WIDE };
    resize();
    act(() => announceLayout("right-panel"));
    await pass(WINDOW_SETTLE_MS * 2);
    await frame(4);
    show("visible");
    await pass(WINDOW_SETTLE_MS * 2);
    await frame(4);
    expect(takes()).toEqual([]);
  });

  it("a resize that was waiting when the tab went to the background is dropped", async () => {
    render();
    box = { ...WIDE };
    resize();
    await pass(100);
    show("hidden");
    await pass(WINDOW_SETTLE_MS);
    show("visible");
    await pass(WINDOW_SETTLE_MS * 2);
    await frame(4);
    expect(takes()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("never on the phone panel, and never while the stream is not live", async () => {
    for (const blocked of [{ phone: true }, { live: false }] as Over[]) {
      over = { fullscreen: false, owner: "kb-term", streamGrid: dimsOf(NORMAL), ...blocked };
      render();
      box = { ...WIDE };
      resize();
      act(() => announceLayout("left-column"));
      await pass(WINDOW_SETTLE_MS * 2);
      await frame(4);
      expect(takes()).toEqual([]);
      m?.unmount();
      m = null;
      box = { ...NORMAL };
    }
  });

  it("a box the grid already fits sends nothing", async () => {
    render();
    resize();
    await pass(WINDOW_SETTLE_MS);
    act(() => announceLayout("right-panel"));
    await frame(4);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("unmounting while a resize or a panel toggle is waiting sends nothing and leaves no timer", async () => {
    render();
    box = { ...WIDE };
    resize();
    await pass(100);
    expect(vi.getTimerCount()).toBe(1);
    drop();
    expect(vi.getTimerCount()).toBe(0);
    await pass(WINDOW_SETTLE_MS * 2);
    render();
    act(() => announceLayout("right-panel"));
    drop();
    await frame(6);
    expect(takes()).toEqual([]);
    // Unmounted, it no longer hears the window or the signal.
    resize();
    act(() => announceLayout("left-column"));
    await pass(WINDOW_SETTLE_MS * 2);
    await frame(4);
    expect(takes()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("a resize while a take is in flight: one final pass for the box of that moment", async () => {
    const pending: Array<(r: Response) => void> = [];
    const bodies: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((_url: string, init: RequestInit) => {
        bodies.push(JSON.parse(String(init.body)));
        return new Promise<Response>((res) => pending.push(res));
      }),
    );
    const ok = (b: { w: number; h: number }): Response =>
      new Response(JSON.stringify({ ...dimsOf(b), owner: "kb-term" }), { status: 200, headers: { "Content-Type": "application/json" } });
    render();
    box = { w: 1000, h: 614 };
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(bodies).toEqual([take({ w: 1000, h: 614 })]);
    // Two more resizes before the runner answered.
    box = { w: 1100, h: 614 };
    resize();
    await pass(WINDOW_SETTLE_MS);
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(bodies).toHaveLength(1);
    await act(async () => {
      pending[0](ok({ w: 1000, h: 614 }));
      for (let i = 0; i < 6; i += 1) await Promise.resolve();
    });
    await frame(4);
    expect(bodies).toEqual([take({ w: 1000, h: 614 }), take(WIDE)]);
    await act(async () => {
      pending[1](ok(WIDE));
      for (let i = 0; i < 6; i += 1) await Promise.resolve();
    });
    await frame(6);
    await pass(1000);
    expect(bodies).toHaveLength(2);
  });

  it("in full screen the side panels are not a cause, and the window still is", async () => {
    over = { fullscreen: true, owner: "kb-term", streamGrid: dimsOf(FULL) };
    box = { ...FULL };
    render();
    act(() => announceLayout("right-panel"));
    act(() => announceLayout("left-column"));
    box = { w: 1600, h: 900 };
    await frame(6);
    expect(takes()).toEqual([]);
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(takes()).toEqual([take({ w: 1600, h: 900 })]);
  });

  it("the resize events of a full-screen change do not weaken its fit: a local attach is still outranked, once", async () => {
    over = { fullscreen: false, owner: "local:9", streamGrid: dimsOf(NORMAL) };
    render();
    // The window resizes first, then the panel reports full screen, then more resize events.
    box = { ...FULL };
    resize();
    set({ fullscreen: true });
    resize();
    await frame(4);
    expect(takes()).toEqual([take(FULL)]);
    resize();
    await pass(WINDOW_SETTLE_MS * 2);
    await frame(4);
    expect(takes()).toHaveLength(1);
  });

  it("without the full-screen state the panel has no automatic fit: a resize and a panel toggle send nothing", async () => {
    over = { owner: "kb-term", streamGrid: dimsOf(NORMAL) };
    render();
    box = { ...WIDE };
    resize();
    act(() => announceLayout("right-panel"));
    await pass(WINDOW_SETTLE_MS * 2);
    await frame(4);
    expect(takes()).toEqual([]);
  });

  it("on a live terminal, focusing the window, re-rendering and the stream's own resize frames send nothing", async () => {
    // Live, with a grid that does not fit the window: the one fit of an opened terminal goes out first.
    over = { ...over, streamLive: true, streamGrid: { cols: 90, rows: 30 } };
    render();
    await frame(4);
    expect(takes()).toEqual([take(NORMAL)]);
    act(() => void window.dispatchEvent(new Event("focus")));
    act(() => void document.dispatchEvent(new Event("focusin")));
    // Another client resizes the session: the stream says so, and that is not a cause.
    set({ streamGrid: { cols: 187, rows: 54 } });
    render();
    await pass(WINDOW_SETTLE_MS * 4);
    await frame(Math.ceil(AUTO_FIT_SETTLE_MS / 16) + 4);
    expect(takes()).toHaveLength(1);
  });
});

describe("a take that follows is sure whose grid it takes: the list is read again after the gesture", () => {
  const V = "ws-abc1234567";
  const inline = { ...dimsOf(NORMAL), viewer: V };
  const WIDE = { w: 1210, h: 614 };
  const wide = { ...dimsOf(WIDE), viewer: V };

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    // This window last read the list long before anything below: the web owned the grid then.
    listIsOld();
    over = { fullscreen: false, streamLive: false, owner: "kb-term", streamGrid: dimsOf(NORMAL) };
  });
  afterEach(() => {
    vi.useRealTimers();
  });
  async function pass(ms: number): Promise<void> {
    clock += ms;
    await act(async () => {
      vi.advanceTimersByTime(ms);
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
  }
  const resize = (): void => act(() => void window.dispatchEvent(new Event("resize")));
  const drop = (): void => {
    m?.unmount();
    m = null;
  };
  /** What the read finds: the panel renders with it once the read has landed. */
  const listSays = (patch: Over): void => {
    onListRead = () => {
      over = { ...over, ...patch };
    };
  };

  it("the web released and a local attach took the same size: this window heard nothing, resizes, reads the list and leaves the grid alone", async () => {
    render();
    listSays({ owner: "local:77" });
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    // The take would go out: the list is read first, and nothing is sent meanwhile.
    expect(listReads).toBe(1);
    expect(takes()).toEqual([]);
    render();
    await frame(4);
    await pass(OWNER_WAIT_MS);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
    expect(confirmMock).not.toHaveBeenCalled();
    expect(listReads).toBe(1);
  });

  it("the same resize over a grid the list still gives to the web: one read, then the take for the box measured after it", async () => {
    render();
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(listReads).toBe(1);
    expect(takes()).toEqual([]);
    // The box moved once more while the list was being read.
    box = { w: 1100, h: 614 };
    await frame(3);
    expect(takes()).toEqual([{ ...dimsOf({ w: 1100, h: 614 }), viewer: V }]);
    await pass(2000);
    await frame(6);
    expect(takes()).toHaveLength(1);
    expect(listReads).toBe(1);
  });

  it("a burst of resize events is one read and one take", async () => {
    render();
    for (let i = 1; i <= 30; i += 1) {
      box = { w: NORMAL.w + i * 12, h: NORMAL.h };
      resize();
      await pass(33);
    }
    const final = { ...box! };
    expect(listReads).toBe(0);
    await pass(WINDOW_SETTLE_MS);
    await frame(3);
    expect(listReads).toBe(1);
    expect(takes()).toEqual([{ ...dimsOf(final), viewer: V }]);
  });

  it("a box the grid already fits needs no take, so nothing is read", async () => {
    render();
    resize();
    await pass(WINDOW_SETTLE_MS);
    act(() => announceLayout("reader"));
    await frame(4);
    expect(listReads).toBe(0);
    expect(takes()).toEqual([]);
  });

  it("a list read after the gesture is not read again", async () => {
    render();
    box = { ...WIDE };
    resize();
    // Something else reads the list while the resize settles (a terminal event, the hub).
    await act(async () => void (await qc.refetchQueries({ queryKey: ["terms"] })));
    expect(listReads).toBe(1);
    await pass(WINDOW_SETTLE_MS);
    expect(takes()).toEqual([wide]);
    expect(listReads).toBe(1);
  });

  it("a side panel, the reader window and the first live read the list the same way: one read, one take", async () => {
    for (const cause of ["right-panel", "reader", "first-live"] as const) {
      listIsOld();
      listReads = 0;
      over = { fullscreen: false, streamLive: false, owner: "kb-term", streamGrid: dimsOf(NORMAL) };
      box = { ...NORMAL };
      render();
      if (cause === "first-live") set({ streamLive: true });
      else act(() => announceLayout(cause));
      box = { ...WIDE };
      await frame(3);
      expect(listReads, cause).toBe(1);
      expect(takes(), cause).toEqual([]);
      await frame(3);
      expect(takes(), cause).toEqual([wide]);
      await frame(6);
      expect(listReads, cause).toBe(1);
      drop();
      rig.calls.length = 0;
    }
  });

  it("the first live over a row for another grid size: the read brings the row of this grid, and its owner decides", async () => {
    // The hub listed the terminal; a local attach then took the grid at another size.
    over = { fullscreen: false, streamLive: false, ownerUnknown: true };
    render();
    listSays({ ownerUnknown: false, owner: "local:77" });
    set({ streamLive: true });
    await frame(2);
    expect(listReads).toBe(1);
    render();
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
    drop();
    // The same, and the row that is read says nobody owns it.
    listIsOld();
    over = { fullscreen: false, streamLive: false, ownerUnknown: true };
    render();
    listSays({ ownerUnknown: false, owner: null });
    set({ streamLive: true });
    await frame(2);
    expect(listReads).toBe(2);
    render();
    await frame(4);
    expect(takes()).toEqual([inline]);
    expect(said).toEqual([]);
  });

  it("a read that fails, a read that does not answer in time, and a row that still cannot vouch: nothing is sent, in silence", async () => {
    // It fails.
    onListRead = () => {
      throw new Error("offline");
    };
    render();
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    await frame(6);
    expect(listReads).toBe(1);
    expect(takes()).toEqual([]);
    drop();
    // It never answers: the wait is bounded, and a later answer changes nothing.
    listIsOld();
    let answer: () => void = () => {};
    listRead = () => new Promise<void>((r) => (answer = r));
    box = { ...NORMAL };
    render();
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(listReads).toBe(2);
    await pass(OWNER_WAIT_MS);
    await act(async () => {
      answer();
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
    await frame(6);
    expect(takes()).toEqual([]);
    drop();
    // It answers, with a row for another grid size than the live one.
    listRead = null;
    listIsOld();
    box = { ...NORMAL };
    render();
    listSays({ ownerUnknown: true });
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    render();
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("a read that is on its way when the tab goes to the background ends in nothing", async () => {
    render();
    box = { ...WIDE };
    let answer: () => void = () => {};
    listRead = () => new Promise<void>((r) => (answer = r));
    resize();
    await pass(WINDOW_SETTLE_MS);
    let state = "hidden";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
    try {
      act(() => void document.dispatchEvent(new Event("visibilitychange")));
      state = "visible";
      act(() => void document.dispatchEvent(new Event("visibilitychange")));
      await act(async () => {
        answer();
        for (let i = 0; i < 8; i += 1) await Promise.resolve();
      });
      await frame(6);
      expect(takes()).toEqual([]);
    } finally {
      Reflect.deleteProperty(document, "visibilityState");
    }
  });

  it("a take of ours is no reason to skip the read, nor does it stand in for the row: behind the grid, nothing is sent; a click does not ask", async () => {
    render();
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    await frame(3);
    expect(takes()).toEqual([wide]);
    expect(listReads).toBe(1);
    // The stream follows; the list row still has the old size, so the list vouches for nothing.
    set({ streamGrid: dimsOf(WIDE), ownerUnknown: true });
    listIsOld();
    box = { ...NORMAL };
    resize();
    await pass(WINDOW_SETTLE_MS);
    expect(listReads).toBe(2);
    await frame(4);
    expect(takes()).toEqual([wide]);
    expect(said).toEqual([]);
    // The reader's own click still knows the grid as ours: the runner named its owner when it took it.
    await act(async () => void (await acts.fit()));
    expect(takes()).toEqual([wide, inline]);
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("the list decides although the panel was not rendered with it yet", async () => {
    render();
    box = { ...WIDE };
    listSays({ owner: "local:77" });
    resize();
    await pass(WINDOW_SETTLE_MS);
    await frame(4);
    expect(listReads).toBe(1);
    expect(takes()).toEqual([]);
  });

  describe("a later panel gesture that moves nothing does not lose a fit that had to run", () => {
    /** Until a gesture whose box never moved is dropped, and what then runs has settled. */
    const untilDropped = (): Promise<void> => frame(Math.ceil(AUTO_FIT_SETTLE_MS / 16) + 6);

    it("made while the resize's list read is on its way: the resize's take goes out once it is dropped, with no second read", async () => {
      render();
      box = { ...WIDE };
      let answer: () => void = () => {};
      listRead = () => new Promise<void>((r) => (answer = r));
      resize();
      await pass(WINDOW_SETTLE_MS);
      act(() => announceLayout("right-panel"));
      await act(async () => {
        answer();
        for (let i = 0; i < 8; i += 1) await Promise.resolve();
      });
      await frame(4);
      expect(takes()).toEqual([]);
      await untilDropped();
      expect(takes()).toEqual([wide]);
      expect(listReads).toBe(1);
      // That was the resize's take: the next gesture that moves nothing takes nothing.
      set({ streamGrid: { cols: 187, rows: 54 } });
      act(() => announceLayout("right-panel"));
      await untilDropped();
      expect(takes()).toHaveLength(1);
    });

    it("made while the read fails: nothing is owed", async () => {
      render();
      box = { ...WIDE };
      let fail: () => void = () => {};
      listRead = () => new Promise<void>((_, reject) => (fail = () => reject(new Error("offline"))));
      resize();
      await pass(WINDOW_SETTLE_MS);
      act(() => announceLayout("right-panel"));
      await act(async () => {
        fail();
        for (let i = 0; i < 8; i += 1) await Promise.resolve();
      });
      await untilDropped();
      expect(takes()).toEqual([]);
      expect(listReads).toBe(1);
    });

    it("made while the resize is still settling: one take", async () => {
      render();
      box = { ...WIDE };
      resize();
      await pass(100);
      act(() => announceLayout("left-column"));
      await untilDropped();
      expect(takes()).toEqual([wide]);
      expect(listReads).toBe(1);
    });

    it("made right after a panel gesture that did move the box: one take", async () => {
      render();
      act(() => announceLayout("right-panel"));
      box = { ...WIDE };
      await frame();
      act(() => announceLayout("left-column"));
      await untilDropped();
      expect(takes()).toEqual([wide]);
      expect(listReads).toBe(1);
    });
  });

  it("our take is forgotten once somebody else resizes the session: the same size coming back later is not ours", async () => {
    render();
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    await frame(3);
    expect(takes()).toEqual([wide]);
    // The stream follows our take, then another client resizes the session ...
    set({ streamGrid: dimsOf(WIDE), ownerUnknown: true });
    set({ streamGrid: { cols: 100, rows: 30 } });
    // ... and a local attach takes it back at exactly our size; the list that is read is behind.
    set({ streamGrid: dimsOf(WIDE) });
    listIsOld();
    box = { ...NORMAL };
    resize();
    await pass(WINDOW_SETTLE_MS);
    await frame(4);
    expect(takes()).toHaveLength(1);
    // A click on it asks.
    confirmMock.mockResolvedValue(false);
    await act(async () => void (await acts.fit()));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(takes()).toHaveLength(1);
  });

  it("a take whose resize another client's overtook was never shown: it does not vouch for that other grid's size later", async () => {
    render();
    box = { ...WIDE };
    resize();
    await pass(WINDOW_SETTLE_MS);
    await frame(3);
    expect(takes()).toHaveLength(1);
    // The stream never shows our grid: it goes to someone else's, then to our size under an unknown owner.
    set({ streamGrid: { cols: 100, rows: 30 }, ownerUnknown: true });
    set({ streamGrid: dimsOf(WIDE) });
    listIsOld();
    box = { ...NORMAL };
    resize();
    await pass(WINDOW_SETTLE_MS);
    await frame(4);
    expect(takes()).toHaveLength(1);
    // A click on it asks.
    confirmMock.mockResolvedValue(false);
    await act(async () => void (await acts.fit()));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(takes()).toHaveLength(1);
  });
});

describe("a terminal that did not answer the list read: nobody can say who owns its grid, so following leaves it", () => {
  const ID = "abcd1234";
  const V = "ws-abc1234567";
  const WIDE = { w: 1210, h: 614 };
  const wide = { ...dimsOf(WIDE), viewer: V };
  /** A row as the daemon lists it when the holder answers, and when it misses the probe. */
  const answers = (id: string, owner: string | null) => ({
    id,
    harness: "omp",
    cwd: "/work/demo",
    started_unix: 500,
    ...dimsOf(NORMAL),
    grid_owner: owner,
    pane_dead: false,
    stale: false,
  });
  const silent = (id: string) => ({
    id,
    harness: null,
    cwd: null,
    started_unix: null,
    cols: null,
    rows: null,
    grid_owner: null,
    pane_dead: false,
    stale: true,
  });
  const lists = (...rows: unknown[]): void => {
    wire.answer = async () => rows;
  };

  /** The hook over the product's own list read, with the owner the panel would pass. */
  function Panel() {
    const { terms } = useTerms();
    const grid = dimsOf(NORMAL);
    acts = useGridActions(
      {
        termId: ID,
        harness: "omp",
        viewer: V,
        owner: trustedOwner(
          terms.find((r) => r.id === ID),
          grid,
        ),
        measureWindow: () => (box ? { width: box.w, height: box.h, cellW: 0.6, cellH: 1.32, cell: CELL } : null),
        say: (s) => said.push(s),
        fullscreen: false,
        live: false,
        streamGrid: () => grid,
      },
      confirmMock,
    );
    return null;
  }

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    wire.reads = 0;
  });
  afterEach(() => {
    m?.unmount();
    m = null;
    qc.clear();
    window.localStorage.clear();
    vi.useRealTimers();
  });

  async function pass(ms: number): Promise<void> {
    clock += ms;
    await act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
  }
  /** The panel, open for a second with the list as it is now. */
  async function open(): Promise<void> {
    m = mount(
      <QueryClientProvider client={qc}>
        <Panel />
      </QueryClientProvider>,
    );
    await pass(1000);
    expect(wire.reads).toBe(1);
  }
  const readAgain = (): Promise<void> => act(async () => void (await qc.invalidateQueries({ queryKey: ["terms"] })));
  const rowOf = (id: string) => qc.getQueryData<Array<{ id: string }>>(["terms"])?.find((r) => r.id === id);
  /** The reader resizes the window, and everything that follows from it has run. */
  async function resizeTo(b: { w: number; h: number }): Promise<void> {
    box = { ...b };
    act(() => void window.dispatchEvent(new Event("resize")));
    await pass(WINDOW_SETTLE_MS);
    await frame(4);
    await pass(0);
  }

  it("a local attach owns the grid and the holder is slow for two reads: the stale row with its last size is not a free grid; a click asks", async () => {
    lists(answers(ID, "local:77"));
    await open();
    lists(silent(ID));
    await readAgain();
    await pass(STALE_CONFIRM_MS);
    expect(wire.reads).toBe(3);
    expect(rowOf(ID)).toMatchObject({ stale: true, grid_owner: null, ...dimsOf(NORMAL) });
    // The resize comes later than that read: in the same millisecond the read would count as the resize's own.
    await pass(1000);
    await resizeTo(WIDE);
    expect(takes()).toEqual([]);
    expect(wire.reads).toBe(4);
    expect(said).toEqual([]);
    confirmMock.mockResolvedValue(false);
    await act(async () => void (await acts.fit()));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(takes()).toEqual([]);
  });

  it("the web's grid went to a local attach and the read after the resize misses the probe: the row shown from before is not believed", async () => {
    lists(answers(ID, "kb-term"));
    await open();
    lists(silent(ID));
    await resizeTo(WIDE);
    expect(takes()).toEqual([]);
    expect(wire.reads).toBe(2);
    expect(rowOf(ID)).toMatchObject({ stale: false, grid_owner: "kb-term" });
    lists(answers(ID, "local:77"));
    await pass(STALE_CONFIRM_MS);
    await frame(4);
    expect(wire.reads).toBe(3);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("a later read that is clear sends nothing by itself; the next resize sends exactly one take", async () => {
    lists(answers(ID, "kb-term"));
    await open();
    lists(silent(ID));
    await resizeTo(WIDE);
    lists(answers(ID, "kb-term"));
    await pass(STALE_CONFIRM_MS);
    await frame(4);
    expect(wire.reads).toBe(3);
    expect(takes()).toEqual([]);
    await resizeTo(WIDE);
    expect(takes()).toEqual([wide]);
    await frame(6);
    expect(takes()).toHaveLength(1);
  });

  it("a read that failed is no answer, though the rows are rewritten: another terminal's held row turning stale does not make this one fresh", async () => {
    lists(answers(ID, "kb-term"), answers("ffff0000", null));
    await open();
    lists(answers(ID, "kb-term"), silent("ffff0000"));
    await readAgain();
    // The first settling read fails; the second and last is still on its way when the resize wants a read.
    wire.answer = async () => {
      throw new Error("daemon down");
    };
    await pass(STALE_CONFIRM_MS);
    let fail: () => void = () => {};
    wire.answer = () => new Promise((_, reject) => (fail = () => reject(new Error("daemon down"))));
    await pass(STALE_CONFIRM_MS - 100);
    await resizeTo(WIDE);
    expect(wire.reads).toBe(4);
    await act(async () => {
      fail();
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
    await frame(4);
    await pass(0);
    expect(takes()).toEqual([]);
    expect(rowOf("ffff0000")).toMatchObject({ stale: true });
    expect(wire.reads).toBe(4);
  });
});

describe("an unknown owner is never a free grid: what the reader asked for", () => {
  const V = "ws-abc1234567";
  const inline = { ...dimsOf(NORMAL), viewer: V };
  let refreshes: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    refreshes = vi.spyOn(qc, "invalidateQueries");
    // The list row is for another grid size than the live one: nobody can say who owns this grid.
    over = { fullscreen: false, streamLive: false, ownerUnknown: true, streamGrid: dimsOf(NORMAL) };
  });
  afterEach(() => {
    vi.useRealTimers();
  });
  async function pass(ms: number): Promise<void> {
    clock += ms;
    await act(async () => {
      vi.advanceTimersByTime(ms);
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
  }

  it("entering full screen waits for the owner, with one list refresh, and then keeps its own rule: another kind of owner is named, not taken", async () => {
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
    expect(refreshes).toHaveBeenCalledTimes(1);
    set({ ownerUnknown: false, owner: "desk-1" });
    await frame(4);
    expect(takes()).toEqual([]);
    expect(said).toEqual(["The grid is owned by desk-1; Fit to window takes it."]);
    expect(refreshes).toHaveBeenCalledTimes(1);
  });

  it("when the row then says the grid is free, the fit that waited runs once, for the box of that moment", async () => {
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(6);
    box = { w: 1600, h: 900 };
    set({ ownerUnknown: false, owner: null });
    await frame(4);
    expect(takes()).toEqual([{ ...dimsOf({ w: 1600, h: 900 }), viewer: V }]);
    await frame(8);
    expect(takes()).toHaveLength(1);
  });

  it("the wait is bounded: an owner that becomes known too late fits nothing", async () => {
    render();
    set({ fullscreen: true });
    box = { ...FULL };
    await frame(4);
    await pass(OWNER_WAIT_MS - 1);
    expect(vi.getTimerCount()).toBe(1);
    await pass(1);
    expect(vi.getTimerCount()).toBe(0);
    set({ ownerUnknown: false, owner: null });
    await frame(8);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("a click asks first: Fit and a text-size step take an unknown owner's grid only when the reader says so", async () => {
    over = { fullscreen: false, streamLive: true, ownerUnknown: true, streamGrid: dimsOf(NORMAL) };
    render();
    await frame(4);
    confirmMock.mockResolvedValue(false);
    await act(async () => void (await acts.fit()));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Fit the terminal to this window?" });
    expect(takes()).toEqual([]);
    act(() => acts.font.step(1));
    await pass(FONT_STEP_MS);
    expect(confirmMock).toHaveBeenCalledTimes(2);
    expect(takes()).toEqual([]);
    expect(acts.font.px).toBe(14);
    confirmMock.mockResolvedValue(true);
    await act(async () => void (await acts.fit()));
    expect(confirmMock).toHaveBeenCalledTimes(3);
    expect(takes()).toEqual([inline]);
    // None of the reader's own clicks reads the list first.
    expect(listReads).toBe(0);
  });

  it("closing from full screen over a grid nobody can vouch for closes at once and sends nothing", async () => {
    over = { fullscreen: true, streamLive: false, ownerUnknown: true, streamGrid: dimsOf(FULL) };
    box = { ...FULL };
    render();
    const done = vi.fn();
    act(() => acts.leaveThen(done));
    expect(done).toHaveBeenCalledTimes(1);
    set({ fullscreen: false });
    box = { ...NORMAL };
    await frame(6);
    expect(takes()).toEqual([]);
  });
});

describe("the first time a terminal is live after it was opened or switched to, the grid is fitted once", () => {
  const V = "ws-abc1234567";
  const inline = { ...dimsOf(NORMAL), viewer: V };
  const secondsAgo = (s: number): number => Math.floor(Date.now() / 1000) - s;
  /** A terminal opened in this window, its stream not live yet. */
  const opened = (patch: Over = {}): Over => ({ fullscreen: false, streamLive: false, startedUnix: secondsAgo(5400), ...patch });
  /** The same, launched from this window a moment ago. */
  const launched = (patch: Over = {}): Over => opened({ fitOnOpen: true, startedUnix: secondsAgo(5), ...patch });
  const drop = (): void => {
    m?.unmount();
    m = null;
  };

  it("opened, a grid nobody owns: one take when the stream first goes live, for the settled box, in silence about nothing else", async () => {
    over = opened();
    render();
    await frame(4);
    expect(takes()).toEqual([]);
    set({ streamLive: true });
    // The box is still moving in the first frame.
    box = { w: NORMAL.w, h: NORMAL.h - 40 };
    await frame();
    box = { ...NORMAL };
    await frame();
    expect(takes()).toEqual([]);
    await frame();
    expect(takes()).toEqual([inline]);
    expect(confirmMock).not.toHaveBeenCalled();
    // It is not said, and the page is not scrolled for it.
    expect(said).toEqual([]);
    expect(order).not.toContain("before");
    // Re-renders, a newer row and more frames send nothing more.
    set({ startedUnix: secondsAgo(5399), owner: "kb-term" });
    await frame(6);
    expect(takes()).toHaveLength(1);
  });

  it("a kept terminal is live when its panel mounts: one take each time it is shown, also when the effects run twice", async () => {
    for (const strict of [false, true]) {
      over = opened({ streamLive: true, strict });
      render();
      await frame(6);
      drop();
    }
    expect(takes()).toEqual([inline, inline]);
  });

  it("opened, a grid the web owns: one take", async () => {
    over = opened({ owner: "kb-term" });
    render();
    set({ streamLive: true });
    await frame(4);
    expect(takes()).toEqual([inline]);
  });

  it("opened, a grid a local attach or another kind of owner holds: left alone, nothing said", async () => {
    for (const owner of ["local:9", "desk-1"]) {
      over = opened({ owner });
      render();
      set({ streamLive: true });
      await frame(6);
      expect(takes()).toEqual([]);
      drop();
    }
    expect(said).toEqual([]);
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("opened, a grid that already fits the window: nothing sent, nothing said", async () => {
    over = opened({ streamGrid: dimsOf(NORMAL) });
    render();
    set({ streamLive: true });
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("a second live after a reconnect on the same mount: none", async () => {
    over = opened();
    render();
    set({ streamLive: true });
    await frame(4);
    expect(takes()).toHaveLength(1);
    set({ streamLive: false });
    box = { ...FULL };
    set({ streamLive: true });
    await frame(6);
    expect(takes()).toHaveLength(1);
  });

  it("a first live that was left alone is not made up for on a reconnect", async () => {
    over = opened({ owner: "local:9" });
    render();
    set({ streamLive: true });
    await frame(4);
    set({ streamLive: false });
    set({ streamLive: true, owner: null });
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("switching to another terminal on the same mount: one take for it, once its own stream is live", async () => {
    over = opened({ streamGrid: dimsOf(NORMAL) });
    render();
    set({ streamLive: true });
    await frame(4);
    expect(takes()).toEqual([]);
    // The id changes while the previous terminal's stream still reads live.
    set({ termId: "ffff0000", streamGrid: { cols: 120, rows: 40 } });
    await frame(4);
    expect(takes()).toEqual([]);
    set({ streamLive: false });
    set({ streamLive: true });
    await frame(4);
    expect(takes()).toEqual([inline]);
    expect(rig.urls().at(-1)).toContain("/ffff0000/");
  });

  it("the plan waits for a font that is still loading", async () => {
    let loaded: () => void = () => {};
    const ready = new Promise<void>((r) => (loaded = r));
    Object.defineProperty(document, "fonts", { configurable: true, value: { status: "loading", ready } });
    try {
      over = opened();
      render();
      set({ streamLive: true });
      await frame(6);
      expect(takes()).toEqual([]);
      await act(async () => {
        loaded();
        await ready;
      });
      await frame(4);
      expect(takes()).toEqual([inline]);
    } finally {
      Reflect.deleteProperty(document, "fonts");
    }
  });

  it("never on the phone panel, never in a hidden document, never before the stream is live", async () => {
    over = opened({ phone: true });
    render();
    set({ streamLive: true });
    await frame(6);
    drop();
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    try {
      over = opened();
      render();
      set({ streamLive: true });
      await frame(6);
      drop();
    } finally {
      Reflect.deleteProperty(document, "visibilityState");
    }
    over = opened();
    render();
    await frame(6);
    drop();
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  describe("launched from this window", () => {
    it("really new: it is the reader's own fit: one take (not two), said, and a local attach is outranked", async () => {
      over = launched({ owner: "local:9" });
      render();
      set({ streamLive: true });
      await frame(4);
      expect(takes()).toEqual([inline]);
      expect(said).toEqual([`Took the grid from the local attach; it now watches (${dimsOf(NORMAL).cols}x${dimsOf(NORMAL).rows}).`]);
      set({ owner: "kb-term", streamGrid: dimsOf(NORMAL) });
      await frame(8);
      expect(takes()).toHaveLength(1);
    });

    it("another kind of owner keeps the grid and is named; a failure is said and not toasted", async () => {
      over = launched({ owner: "desk-1" });
      render();
      set({ streamLive: true });
      await frame(4);
      expect(takes()).toEqual([]);
      expect(confirmMock).not.toHaveBeenCalled();
      expect(said).toEqual(["The grid is owned by desk-1; Fit to window takes it."]);
      drop();
      said.length = 0;
      vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("offline"))));
      over = launched();
      render();
      set({ streamLive: true });
      await frame(4);
      expect(said).toEqual(["Could not reach the terminal"]);
      expect(toastErr).not.toHaveBeenCalled();
    });

    it("a row that is listed a moment after the stream went live is waited for", async () => {
      over = launched({ startedUnix: undefined, owner: "local:9" });
      render();
      set({ streamLive: true });
      await frame(4);
      expect(takes()).toEqual([]);
      set({ startedUnix: secondsAgo(3) });
      await frame(4);
      expect(takes()).toEqual([inline]);
    });

    it("a first live that ended before the row was listed is not made up for on the next one", async () => {
      over = launched({ startedUnix: undefined });
      render();
      set({ streamLive: true });
      await frame(3);
      set({ streamLive: false });
      set({ streamLive: true, startedUnix: secondsAgo(8) });
      await frame(6);
      expect(takes()).toEqual([]);
    });

    it("not new (it started 10 minutes ago, or its row has no start time): fitted like any terminal that is opened", async () => {
      expect(600).toBeGreaterThan(OPEN_FIT_FRESH_S);
      for (const startedUnix of [secondsAgo(600), 0]) {
        // A local attach is left alone ...
        over = launched({ startedUnix, owner: "local:9" });
        render();
        set({ streamLive: true });
        await frame(6);
        expect(takes()).toEqual([]);
        drop();
        // ... and a free grid follows the window.
        over = launched({ startedUnix });
        render();
        set({ streamLive: true });
        await frame(6);
        expect(takes()).toEqual([inline]);
        drop();
        rig.calls.length = 0;
      }
      // Neither outcome is said.
      expect(said).toEqual([]);
    });

    it("unmounting before the stream went live sends nothing", async () => {
      over = launched();
      render();
      await frame(2);
      drop();
      await frame(6);
      expect(takes()).toEqual([]);
    });
  });
});

describe("the terminal's text size: a step is the reader's click, one take after the last one", () => {
  const V = "ws-abc1234567";
  const at = (px: number, b = NORMAL) => ({ ...dimsAt(b, px), viewer: V });
  const stored = (): string | null => window.localStorage.getItem(TERM_FONT_KEY);

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    // A live terminal whose grid the web owns and which fits the box at the default size.
    over = { fullscreen: false, streamLive: true, owner: "kb-term", streamGrid: dimsOf(NORMAL) };
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  async function pass(ms: number): Promise<void> {
    clock += ms;
    await act(async () => {
      vi.advanceTimersByTime(ms);
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
  }
  const step = (dir: 1 | -1): void => act(() => acts.font.step(dir));

  it("the readout moves at once; several quick clicks are ONE take of the last size, 250 ms after the last; stored when accepted", async () => {
    render();
    await frame(4);
    expect(takes()).toEqual([]);
    expect(acts.font).toMatchObject({ px: 14, canSmaller: true, canLarger: true, isDefault: true });
    step(1);
    expect(acts.font.px).toBe(15);
    await pass(100);
    step(1);
    await pass(100);
    step(1);
    expect(acts.font).toMatchObject({ px: 17, isDefault: false });
    // Nothing is sent or stored while the clicks go on.
    await pass(FONT_STEP_MS - 1);
    expect(takes()).toEqual([]);
    expect(stored()).toBeNull();
    await pass(1);
    expect(takes()).toEqual([at(17)]);
    expect(stored()).toBe("17");
    expect(acts.font.px).toBe(17);
    expect(said).toEqual([`Grid set to ${dimsAt(NORMAL, 17).cols}x${dimsAt(NORMAL, 17).rows}.`]);
    await pass(2000);
    await frame(6);
    expect(takes()).toHaveLength(1);
  });

  it("the next fit plans at the stored size: a window resize after a step keeps it", async () => {
    render();
    step(-1);
    step(-1);
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([at(12)]);
    set({ streamGrid: dimsAt(NORMAL, 12) });
    box = { ...FULL };
    act(() => void window.dispatchEvent(new Event("resize")));
    await pass(WINDOW_SETTLE_MS);
    expect(takes()).toEqual([at(12), at(12, FULL)]);
  });

  it("where Fit asks, the step asks; refused, nothing is sent and the readout goes back", async () => {
    over = { ...over, owner: "desk-1" };
    confirmMock.mockResolvedValue(false);
    render();
    step(1);
    expect(acts.font.px).toBe(15);
    await pass(FONT_STEP_MS);
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Change the terminal's text size?", confirmLabel: "Change text size" });
    expect(takes()).toEqual([]);
    expect(acts.font.px).toBe(14);
    expect(stored()).toBeNull();
    // Accepted, it is taken and stored.
    confirmMock.mockResolvedValue(true);
    step(1);
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([at(15)]);
    expect(stored()).toBe("15");
  });

  it("a take the runner refuses puts the readout back and stores nothing", async () => {
    render();
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "grid is owned by desk-1" });
    step(1);
    step(1);
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([at(16)]);
    expect(acts.font.px).toBe(14);
    expect(stored()).toBeNull();
    expect(said).toEqual(["grid is owned by desk-1"]);
  });

  it("a step while its take is in flight: one final pass with the last size; each accepted size is stored in turn", async () => {
    const pending: Array<(r: Response) => void> = [];
    const bodies: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((_url: string, init: RequestInit) => {
        bodies.push(JSON.parse(String(init.body)));
        return new Promise<Response>((res) => pending.push(res));
      }),
    );
    const ok = (px: number): Response =>
      new Response(JSON.stringify({ ...dimsAt(NORMAL, px), owner: "kb-term" }), { status: 200, headers: { "Content-Type": "application/json" } });
    render();
    step(1);
    await pass(FONT_STEP_MS);
    expect(bodies).toEqual([at(15)]);
    // Two more clicks before the runner answered.
    step(1);
    step(1);
    expect(acts.font.px).toBe(17);
    await pass(FONT_STEP_MS * 2);
    expect(bodies).toHaveLength(1);
    await act(async () => {
      pending[0](ok(15));
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
    expect(bodies).toEqual([at(15), at(17)]);
    expect(stored()).toBe("15");
    expect(acts.font.px).toBe(17);
    await act(async () => {
      pending[1](ok(17));
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
    expect(stored()).toBe("17");
    await pass(2000);
    expect(bodies).toHaveLength(2);
  });

  it("a size the grid already has needs no take: it is stored as it is", async () => {
    over = { ...over, streamGrid: dimsAt(NORMAL, 15) };
    render();
    step(1);
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([]);
    expect(stored()).toBe("15");
    expect(acts.font.px).toBe(15);
  });

  it("stepping back to the stored size before the take went out sends nothing", async () => {
    render();
    step(1);
    step(-1);
    expect(acts.font.px).toBe(14);
    await pass(FONT_STEP_MS * 2);
    expect(takes()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("reset goes back to the default with one take, and the default is stored as nothing", async () => {
    window.localStorage.setItem(TERM_FONT_KEY, "18");
    over = { ...over, streamGrid: dimsAt(NORMAL, 18) };
    render();
    expect(acts.font).toMatchObject({ px: 18, isDefault: false });
    act(() => acts.font.reset());
    expect(acts.font).toMatchObject({ px: 14, isDefault: true });
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([at(14)]);
    expect(stored()).toBeNull();
  });

  it("the ends: no smaller than 9, no larger than 24", async () => {
    window.localStorage.setItem(TERM_FONT_KEY, "24");
    over = { ...over, streamGrid: dimsAt(NORMAL, 24) };
    render();
    expect(acts.font).toMatchObject({ px: 24, canLarger: false, canSmaller: true });
    step(1);
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([]);
    for (let i = 0; i < 20; i += 1) step(-1);
    expect(acts.font).toMatchObject({ px: 9, canLarger: true, canSmaller: false });
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([at(9)]);
  });

  it("neither control works while the stream is not live or on the phone panel: a step changes and sends nothing", async () => {
    for (const blocked of [{ streamLive: false }, { phone: true }] as Over[]) {
      over = { fullscreen: false, streamLive: true, owner: "kb-term", streamGrid: dimsOf(NORMAL), ...blocked };
      render();
      expect(acts.font).toMatchObject({ px: 14, canSmaller: false, canLarger: false });
      step(1);
      expect(acts.font.px).toBe(14);
      await pass(FONT_STEP_MS * 2);
      expect(takes()).toEqual([]);
      m?.unmount();
      m = null;
    }
    expect(stored()).toBeNull();
  });

  it("while the automatic fit is held (the reader window has the terminal's box), a step and Fit are still the reader's clicks", async () => {
    // `live: false` is what `canAutoFit` answers here: the stream itself is live.
    over = { ...over, live: false };
    render();
    expect(acts.font).toMatchObject({ px: 14, canSmaller: true, canLarger: true });
    step(1);
    expect(acts.font.px).toBe(15);
    await pass(FONT_STEP_MS);
    expect(takes()).toEqual([at(15)]);
    expect(stored()).toBe("15");
    expect(said).toEqual([`Grid set to ${dimsAt(NORMAL, 15).cols}x${dimsAt(NORMAL, 15).rows}.`]);
    await act(async () => void (await acts.fit()));
    expect(takes()).toHaveLength(2);
    // The automatic fits stay off meanwhile.
    box = { ...FULL };
    act(() => void window.dispatchEvent(new Event("resize")));
    act(() => announceLayout("right-panel"));
    await pass(WINDOW_SETTLE_MS * 2);
    await frame(4);
    expect(takes()).toHaveLength(2);
  });

  it("a size stored by another tab moves the readout and takes nothing", async () => {
    render();
    // The first fit of this mount has run (the grid already fits).
    await frame(4);
    window.localStorage.setItem(TERM_FONT_KEY, "20");
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: TERM_FONT_KEY, newValue: "20" })));
    expect(acts.font.px).toBe(20);
    await pass(2000);
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("unmounting with a step waiting sends nothing, stores nothing and leaves no timer", async () => {
    render();
    step(1);
    expect(vi.getTimerCount()).toBe(1);
    m?.unmount();
    m = null;
    expect(vi.getTimerCount()).toBe(0);
    await pass(FONT_STEP_MS * 2);
    expect(takes()).toEqual([]);
    expect(stored()).toBeNull();
  });

  it("a window measure that is not there yet says so and puts the readout back", async () => {
    render();
    box = null;
    step(1);
    await pass(FONT_STEP_MS);
    expect(said).toEqual(["Cannot measure the window yet."]);
    expect(acts.font.px).toBe(14);
    expect(takes()).toEqual([]);
  });
});

describe("two windows that show the same terminal never fight over its grid", () => {
  // One session grid, two windows of different sizes; each take reaches both as a stream resize.
  const A = { ...NORMAL };
  const B = { w: 1502, h: 974 };
  let session: { cols: number; rows: number };
  let owner: string | null;
  let other: Mounted | null = null;
  const log: string[] = [];

  function Window({ name, size }: { name: string; size: () => { w: number; h: number } }) {
    useGridActions(
      {
        termId: "abcd1234",
        harness: "omp",
        viewer: `ws-${name}`,
        owner,
        measureWindow: () => ({ width: size().w, height: size().h, cellW: 0.6, cellH: 1.32, cell: CELL }),
        say: () => {},
        fullscreen: false,
        live: true,
        // The one jsdom window stands for both: an event that belongs to window A is not heard by B.
        canAutoFit: () => !(name === "b" && onlyA),
        streamGrid: () => session,
      },
      confirmMock,
    );
    return null;
  }
  let sizeA = A;
  let onlyA = false;
  /** The list names the session's grid and owner as they are now; it counts as read after any gesture. */
  const listed = (): void =>
    void qc.setQueryData(["terms"], [{ id: "abcd1234", ...session, grid_owner: owner, stale: false }], { updatedAt: Date.now() + 3_600_000 });
  const windows = (): void => {
    listed();
    const el = (name: string, size: () => { w: number; h: number }) => (
      <QueryClientProvider client={qc}>
        <Window name={name} size={size} />
      </QueryClientProvider>
    );
    if (m) act(() => m!.root.render(el("a", () => sizeA)));
    else m = mount(el("a", () => sizeA));
    if (other) act(() => other!.root.render(el("b", () => B)));
    else other = mount(el("b", () => B));
  };

  beforeEach(() => {
    session = { cols: 120, rows: 40 };
    owner = null;
    sizeA = A;
    onlyA = false;
    log.length = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init: RequestInit) => {
        const body = JSON.parse(String(init.body)) as { cols: number; rows: number; viewer: string };
        log.push(`${body.viewer} ${body.cols}x${body.rows}`);
        session = { cols: body.cols, rows: body.rows };
        owner = "kb-term";
        listed();
        return new Response(JSON.stringify({ ...session, owner }), { status: 200, headers: { "Content-Type": "application/json" } });
      }),
    );
  });
  afterEach(() => {
    other?.unmount();
    other = null;
  });

  /** Frames, and after each one the stream's resize reaching both windows (a re-render with the session grid). */
  async function run(n: number): Promise<void> {
    for (let i = 0; i < n; i += 1) {
      await frame();
      windows();
    }
  }

  it("each window fits the grid once when it opens; a take by one never causes a take by the other", async () => {
    windows();
    await run(12);
    // Both opened at the same moment: each sent its one first fit, and neither answered the other's.
    expect(log.slice().sort()).toEqual([`ws-a ${dimsOf(A).cols}x${dimsOf(A).rows}`, `ws-b ${dimsOf(B).cols}x${dimsOf(B).rows}`].sort());
    await run(40);
    expect(log).toHaveLength(2);
  });

  it("a resize of one window is followed by that window only, however long the other watches", async () => {
    windows();
    await run(12);
    log.length = 0;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      sizeA = { w: 1000, h: 700 };
      onlyA = true;
      act(() => void window.dispatchEvent(new Event("resize")));
      onlyA = false;
      for (let i = 0; i < 6; i += 1) {
        clock += 100;
        await act(async () => {
          vi.advanceTimersByTime(100);
          for (let k = 0; k < 6; k += 1) await Promise.resolve();
        });
        windows();
      }
    } finally {
      vi.useRealTimers();
    }
    // B sees A's grid arrive on the stream, a grid that does not fit B's box: it sends nothing, now or later.
    await run(60);
    expect(log).toEqual([`ws-a ${dimsOf({ w: 1000, h: 700 }).cols}x${dimsOf({ w: 1000, h: 700 }).rows}`]);
    expect(session).toEqual(dimsOf({ w: 1000, h: 700 }));
  });
});

describe("two terminals side by side on one page", () => {
  const sizes: Record<string, { w: number; h: number }> = { left: { w: 600, h: 614 }, right: { w: 600, h: 614 } };
  let grids: Record<string, { cols: number; rows: number }>;
  const sent: string[] = [];

  const steps: Record<string, GridActions> = {};
  function Pane({ id }: { id: string }) {
    steps[id] = useGridActions(
      {
        termId: id,
        harness: "omp",
        viewer: `ws-${id}`,
        owner: null,
        measureWindow: (font) => {
          const px = font ?? readTermFont();
          return { width: sizes[id].w, height: sizes[id].h, font: px, cellW: 0.6, cellH: 1.32, cell: cellAt(px) };
        },
        say: () => {},
        fullscreen: false,
        live: true,
        canAutoFit: () => true,
        streamGrid: () => grids[id],
      },
      confirmMock,
    );
    return null;
  }
  const rows = (): unknown[] => Object.entries(grids).map(([id, g]) => ({ id, ...g, grid_owner: null, stale: false }));
  const page = (...ids: string[]): void => {
    qc.setQueryDefaults(["terms"], { retry: false, queryFn: async () => rows() });
    qc.setQueryData(["terms"], rows(), { updatedAt: Date.now() + 3_600_000 });
    const el = <QueryClientProvider client={qc}>{ids.map((id) => <Pane key={id} id={id} />)}</QueryClientProvider>;
    if (m) act(() => m!.root.render(el));
    else m = mount(el);
  };

  beforeEach(() => {
    sizes.left = { w: 600, h: 614 };
    sizes.right = { w: 600, h: 614 };
    grids = { left: { cols: 120, rows: 40 }, right: { cols: 120, rows: 40 } };
    sent.length = 0;
    // Two panels ask for frames here: cancelling one's leaves the other's alone.
    const none = (): void => {};
    vi.stubGlobal("cancelAnimationFrame", (n: number) => {
      if (n > 0 && n <= frames.length) frames[n - 1] = none;
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit) => {
        const id = /terms\/([^/]+)\/take-size/.exec(url)![1];
        const b = JSON.parse(String(init.body)) as { cols: number; rows: number };
        sent.push(`${id} ${b.cols}x${b.rows}`);
        grids[id] = { cols: b.cols, rows: b.rows };
        return new Response(JSON.stringify({ ...b, owner: "kb-term" }), { status: 200, headers: { "Content-Type": "application/json" } });
      }),
    );
  });
  const dims = (id: string): string => `${id} ${dimsOf(sizes[id]).cols}x${dimsOf(sizes[id]).rows}`;

  it("a text-size step in one is followed by the other, one take each: there is one size, and both bars say it", async () => {
    page("left", "right");
    await frame(12);
    page("left", "right");
    sent.length = 0;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      act(() => steps.left.font.step(1));
      await act(async () => void (await vi.advanceTimersByTimeAsync(FONT_STEP_MS)));
      for (let i = 0; i < 12; i += 1) await frame();
    } finally {
      vi.useRealTimers();
    }
    const d = dimsAt(sizes.left, 15);
    expect(sent.slice().sort()).toEqual([`left ${d.cols}x${d.rows}`, `right ${d.cols}x${d.rows}`]);
  });

  it("opening beside: the first narrows and the second opens, one take each; closing: one, for the one that stays", async () => {
    sizes.left = { ...NORMAL };
    page("left");
    await frame(6);
    sent.length = 0;
    sizes.left = { w: 430, h: 614 };
    page("left", "right");
    act(() => announceLayout("panes"));
    await frame(12);
    expect(sent.slice().sort()).toEqual([dims("left"), dims("right")]);
    sent.length = 0;
    sizes.left = { ...NORMAL };
    page("left");
    act(() => announceLayout("panes"));
    await frame(12);
    expect(sent).toEqual([dims("left")]);
  });

  it("the divider at rest, the window's edge at rest: one take per pane", async () => {
    page("left", "right");
    await frame(12);
    sent.length = 0;
    page("left", "right");
    sizes.left = { w: 480, h: 614 };
    sizes.right = { w: 720, h: 614 };
    act(() => announceLayout("panes"));
    await frame(12);
    expect(sent.slice().sort()).toEqual([dims("left"), dims("right")]);
  });
});
