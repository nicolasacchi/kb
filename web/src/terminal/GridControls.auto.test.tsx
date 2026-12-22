// @vitest-environment jsdom
// FUTERMFIT — entering or leaving full screen fits the grid to the window by
// itself: the same Fit action, once the host box has settled, that never asks,
// never toasts and never sends a take that would not change the grid.

import { act } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_FIT_SETTLE_MS, CLOSE_EXIT_WAIT_MS, CLOSE_TAKE_WAIT_MS, OPEN_FIT_FRESH_S, useGridActions, type GridActions, type GridControlsProps } from "./GridControls";
import type { ConfirmFn } from "./phone/driveApi";
import { mount, rigFetch, settle, type FetchRig, type Mounted } from "./phone/driveTestkit";

const confirmMock = vi.fn<ConfirmFn>(async () => true);
const toastErr = vi.fn();
vi.mock("../lib/toast", () => ({ toast: { err: (m: string) => toastErr(m), ok: vi.fn(), info: vi.fn() } }));

// The host box as the panel would measure it, and the cell xterm renders at the reference font.
const NORMAL = { w: 862, h: 614 };
const FULL = { w: 1264, h: 676 };
const CELL = { w: 8, h: 18, dpr: 1 };
const dimsOf = (b: { w: number; h: number }) => ({ cols: Math.floor(b.w / CELL.w), rows: Math.floor(b.h / CELL.h) });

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
  owner?: string | null;
  termId?: string;
  live?: boolean;
  streamGrid?: { cols: number; rows: number } | null;
  fitOnOpen?: boolean;
  /** The stream's phase as the panel passes it (`live` above is what `canAutoFit` answers). */
  streamLive?: boolean;
  startedUnix?: number;
  phone?: boolean;
}
let over: Over;

let acts: GridActions;
function Probe(props: GridControlsProps) {
  acts = useGridActions(props, confirmMock);
  return null;
}

function render(): void {
  const el = (
    <QueryClientProvider client={qc}>
      <Probe
        termId={over.termId ?? "abcd1234"}
        harness="omp"
        viewer="ws-abc1234567"
        owner={over.owner ?? null}
        measureWindow={() => {
          order.push("measure");
          return box ? { width: box.w, height: box.h, cellW: 0.6, cellH: 1.32, cell: CELL } : null;
        }}
        onBeforeFit={() => order.push("before")}
        say={(s) => said.push(s)}
        fullscreen={over.fullscreen}
        fitOnOpen={over.fitOnOpen}
        live={over.streamLive}
        startedUnix={over.startedUnix}
        canAutoFit={() => over.live !== false && over.phone !== true}
        streamGrid={() => (over.streamGrid === undefined ? { cols: 120, rows: 40 } : over.streamGrid)}
      />
    </QueryClientProvider>
  );
  if (m) act(() => m!.root.render(el));
  else m = mount(el);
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

beforeEach(() => {
  rig = rigFetch();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  toastErr.mockReset();
  said.length = 0;
  order.length = 0;
  qc = new QueryClient();
  box = { ...NORMAL };
  clock = 1000;
  frames = [];
  over = { fullscreen: false };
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
      act(() => {
        vi.advanceTimersByTime(CLOSE_TAKE_WAIT_MS);
      });
      // The stream never followed the unanswered take: the plan is compared with the inline grid it still shows.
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

describe("a terminal launched from this window is fitted to it once", () => {
  const secondsAgo = (s: number): number => Math.floor(Date.now() / 1000) - s;
  const launched = (patch: Over = {}): Over => ({ fitOnOpen: true, streamLive: false, startedUnix: secondsAgo(5), ...patch });

  it("a fresh launch: one take when the stream first goes live, with the dims of the settled box", async () => {
    over = launched();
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
    expect(takes()).toEqual([{ ...dimsOf(NORMAL), viewer: "ws-abc1234567" }]);
    expect(said).toEqual([`Grid set to ${dimsOf(NORMAL).cols}x${dimsOf(NORMAL).rows}.`]);
    expect(confirmMock).not.toHaveBeenCalled();
    // Re-renders, a newer row and more frames send nothing more.
    set({ startedUnix: secondsAgo(4), owner: "kb-term" });
    await frame(6);
    expect(takes()).toHaveLength(1);
  });

  it("the same state for a terminal that started 10 minutes ago: none (the router's state outlived a reload)", async () => {
    over = launched({ startedUnix: secondsAgo(600) });
    render();
    set({ streamLive: true });
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
    expect(600).toBeGreaterThan(OPEN_FIT_FRESH_S);
  });

  it("without the launched state: none, however fresh the terminal", async () => {
    over = launched({ fitOnOpen: false });
    render();
    set({ streamLive: true });
    await frame(6);
    over = launched({ fitOnOpen: undefined });
    render();
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("a second live after a reconnect on the same mount: none", async () => {
    over = launched();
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

  it("a row that is listed a moment after the stream went live is waited for", async () => {
    over = launched({ startedUnix: undefined });
    render();
    set({ streamLive: true });
    await frame(4);
    expect(takes()).toEqual([]);
    set({ startedUnix: secondsAgo(3) });
    await frame(4);
    expect(takes()).toEqual([{ ...dimsOf(NORMAL), viewer: "ws-abc1234567" }]);
  });

  it("a row without a start time is not fresh: none", async () => {
    over = launched({ startedUnix: 0 });
    render();
    set({ streamLive: true });
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("unmounting before the stream went live sends nothing", async () => {
    over = launched();
    render();
    await frame(2);
    m!.unmount();
    m = null;
    await frame(6);
    expect(takes()).toEqual([]);
  });

  it("never on the phone panel", async () => {
    over = launched({ phone: true });
    render();
    set({ streamLive: true });
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });

  it("it is the automatic take: another kind of owner keeps the grid and is named, a failure is said and not toasted", async () => {
    over = launched({ owner: "desk-1" });
    render();
    set({ streamLive: true });
    await frame(4);
    expect(takes()).toEqual([]);
    expect(confirmMock).not.toHaveBeenCalled();
    expect(said).toEqual(["The grid is owned by desk-1; Fit to window takes it."]);
    m!.unmount();
    m = null;
    said.length = 0;
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("offline"))));
    over = launched();
    render();
    set({ streamLive: true });
    await frame(4);
    expect(said).toEqual(["Could not reach the terminal"]);
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("a grid that already fits the window is not taken again", async () => {
    over = launched({ streamGrid: dimsOf(NORMAL) });
    render();
    set({ streamLive: true });
    await frame(6);
    expect(takes()).toEqual([]);
    expect(said).toEqual([]);
  });
});
