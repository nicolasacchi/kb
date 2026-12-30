// @vitest-environment jsdom
// WAYS-BUTTON - `From here` on the person's messages, and the conversation after its terminal went back, in the real
// Conversation view: also where another device pressed. The data hooks are faked; the pixels of the place are pinned
// in roomUnder.test.ts and in tests/e2e/spa-terminal-ways.spec.ts.
import { cleanup, fireEvent, render, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Turn } from "../../api/generated/Turn";
import type { WayPoint } from "../../api/generated/WayPoint";
import type { ConvTurnsValue } from "./mergeTurns";

const fake = vi.hoisted(() => ({ held: {} as Record<string, unknown>, loadFull: vi.fn(async (_ordinal: number) => undefined) }));

vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useArtifactHost", async (o) => ({ ...(await o<typeof import("../../hooks/useArtifactHost")>()), useIdentity: () => null }));
vi.mock("../../hooks/useConvTail", () => ({ useConvTail: () => ({ state: "off", result: undefined }) }));
vi.mock("../../hooks/useConvTurns", () => {
  const same = {
    turnsByOrdinal: new Map(),
    loadOlder: async () => undefined,
    loadThrough: async () => undefined,
    loadAll: async () => undefined,
    loadFull: fake.loadFull,
  };
  const query = { isError: false, isPending: false, refetch: vi.fn() };
  return {
    useConvTurns: (sid: string | undefined) => {
      const value = sid === undefined ? undefined : (fake.held[sid] as ConvTurnsValue | undefined);
      return { ...same, query, value, total: value?.total ?? 0, loadedFrom: value === undefined || value.windows.length === 0 ? undefined : 0, visibleCount: value?.total ?? 0 };
    },
  };
});
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({ useSessionFiles: () => ({ data: [] }), useSessionCommits: () => ({ data: [] }) }));

import { mkWay } from "../../lib/sessionWays.testutil";
import { FromHereContext, WaysHereContext, type WaysHere } from "../ways/context";
import { mkStep } from "../ways/ways.testutil";
import { mkTurn } from "./convTurnsFixture.testutil";
import { clearConvPlaces, ConvView } from "./ConvView";
import { useWentBack } from "./useWentBack";

const COPY = "019f0000-abcd-7000-8000-000000000001";
const FIRST = "019e0000-ffff-7000-8000-000000000001";
/** The id row `n` has in a session of omp; one of Claude Code is the same in the copy. */
const rowId = (harness: string, n: number, sid: string): string => (harness === "omp" ? `t-${String(n).padStart(8, "0")}${sid.slice(9, 13)}` : `t-${String(n).padStart(12, "0")}`);
const said = (harness: string, sid: string, n: number, over: Partial<Turn> = {}): Turn =>
  mkTurn(n, { id: rowId(harness, n, sid), role: n % 2 === 0 ? "human" : "assistant", items: [{ item: "Prose", text: `synthetic words ${n}` }], ...over });
const value = (turns: Turn[], ways?: WayPoint[], captureGen = "g1"): ConvTurnsValue => ({
  total: turns.length,
  captureGen,
  windows: turns.length === 0 ? [] : [{ from: 0, to: turns.length - 1, turns }],
  ...(ways ? { ways } : {}),
});

const qc = new QueryClient();
const ask = vi.fn();
interface Opts {
  sid?: string;
  harness?: string;
  phone?: boolean;
  here?: WaysHere | null;
  host?: boolean;
}
const view = (o: Opts = {}): ReactElement => (
  <QueryClientProvider client={qc}>
    <MemoryRouter>
      <FromHereContext.Provider value={o.host === false ? null : ask}>
        <WaysHereContext.Provider value={o.here ?? null}>
          <ConvView
            sid={o.sid ?? FIRST}
            presumed={false}
            harness={o.harness ?? "claude"}
            termId="t1"
            termFontPx={14}
            stripRows={8}
            onStripRows={() => undefined}
            onClose={() => undefined}
            height={400}
            cellPx={17}
            maxStripRows={20}
            onFocusTerm={() => undefined}
            {...(o.phone ? { phone: true } : {})}
          />
        </WaysHereContext.Provider>
      </FromHereContext.Provider>
    </MemoryRouter>
  </QueryClientProvider>
);
const drawn = (c: HTMLElement): string[] => Array.from(c.querySelectorAll<HTMLElement>("[data-turn]")).map((t) => /synthetic words \d+/.exec(t.textContent ?? "")?.[0].slice(16) ?? "");

beforeEach(() => {
  clearConvPlaces();
  ask.mockClear();
  fake.loadFull.mockClear();
  fake.held = {};
});
afterEach(cleanup);

describe.each([false, true])("From here (phone=%s)", (phone) => {
  it("is on what the person wrote, and on nothing else", () => {
    fake.held[FIRST] = value([
      said("claude", FIRST, 0),
      said("claude", FIRST, 1),
      said("claude", FIRST, 2, { items: [{ item: "Prose", text: "<command-name>/clear</command-name> synthetic words 2" }] }),
      said("claude", FIRST, 3),
      said("claude", FIRST, 4),
    ]);
    const { container, getAllByTestId } = render(view({ phone }));
    const buttons = getAllByTestId("convview-from-here");
    expect(buttons.map((b) => b.closest("[data-turn]")?.getAttribute("data-turn"))).toEqual([0, 4].map((n) => rowId("claude", n, FIRST)));
    expect(buttons[0].textContent).toBe("From here");
    // Its room is reserved by the turn's own class, not made on hover.
    expect(container.querySelectorAll(".kb-convview__turn--from")).toHaveLength(2);
    fireEvent.click(buttons[1]);
    expect(ask.mock.calls.map((c) => (c[0] as Turn).ordinal)).toEqual([4]);
  });

  it("is on a message that was left behind too, once that is opened", () => {
    const turns = [0, 1, 2, 3, 4].map((n) => said("claude", FIRST, n));
    fake.held[FIRST] = { ...value(turns), left: { ids: [turns[2].id, turns[3].id], notes: [] } };
    const { container, getByText } = render(view({ phone }));
    expect(drawn(container)).toEqual(["0", "1", "4"]);
    fireEvent.click(getByText("Show"));
    const left = container.querySelector(`[data-turn="${turns[2].id}"] [data-testid="convview-from-here"]`);
    fireEvent.click(left as Element);
    expect(ask.mock.calls.map((c) => (c[0] as Turn).id)).toEqual([turns[2].id]);
  });

  it("is not drawn where nothing can be done with it", () => {
    fake.held[FIRST] = value([said("claude", FIRST, 0), said("claude", FIRST, 1)]);
    const { container, queryByTestId } = render(view({ phone, host: false }));
    expect(queryByTestId("convview-from-here")).toBeNull();
    expect(container.querySelector(".kb-convview__turn--from")).toBeNull();
  });
});

describe.each(["claude", "omp"])("the terminal of %s went back", (harness) => {
  const step = mkStep({ from_session_id: FIRST, session_id: COPY, turn_id: rowId(harness, 2, FIRST) });
  const here = (o: Partial<WaysHere> = {}): WaysHere => ({
    step,
    pending: false,
    origin: mkWay({ kind: "back", harness, session_id: FIRST, left_at: { n: 2 } }),
    mine: false,
    saysIt: () => () => undefined,
    ...o,
  });
  const words = (c: HTMLElement): string | undefined => c.querySelector('[data-testid="convview-ways"]')?.textContent ?? undefined;
  beforeEach(() => {
    fake.held[FIRST] = value([0, 1, 2, 3].map((n) => said(harness, FIRST, n)));
  });

  it("on a device that only looks: what is left stays on the page, with the line where it went back", () => {
    const { container, rerender } = render(view({ harness }));
    expect(drawn(container)).toEqual(["0", "1", "2", "3"]);
    rerender(view({ harness, sid: COPY, here: here() }));
    expect(drawn(container)).toEqual(["0", "1"]);
    expect(words(container)).toContain("This terminal went back to before message 2.");
    expect(container.querySelector('[data-testid="convview-way-open"]')?.textContent).toBe("Earlier way");
    // The room that holds the text where it is.
    expect(container.querySelector('[data-testid="convview-room"]')).not.toBeNull();
  });

  it("while kb does not know the message yet the page keeps what it has", () => {
    const { container, rerender } = render(view({ harness }));
    rerender(view({ harness, sid: COPY, here: here({ step: null, pending: true }) }));
    expect(drawn(container)).toEqual(["0", "1", "2", "3"]);
  });

  it("the browser that pressed says it above the prompt, so not here", () => {
    const { container, rerender } = render(view({ harness }));
    rerender(view({ harness, sid: COPY, here: here({ mine: true }) }));
    expect(drawn(container)).toEqual(["0", "1"]);
    expect(words(container)).toBeUndefined();
  });

  it("back once more before anything was sent: what is left stays then too", () => {
    const AGAIN = "019f0000-bcde-7000-8000-000000000002";
    const { container, rerender } = render(view({ harness }));
    fake.held[COPY] = value([], undefined, "");
    rerender(view({ harness, sid: COPY, here: here() }));
    expect(drawn(container)).toEqual(["0", "1"]);

    fake.held[FIRST] = value([0, 1, 2, 3].map((n) => said(harness, FIRST, n, n === 1 ? { role: "human" } : {})));
    fake.held[AGAIN] = value([], undefined, "");
    const second = mkStep({ request: "r-2", from_session_id: COPY, session_id: AGAIN, turn_id: rowId(harness, 1, COPY) });
    rerender(view({ harness, sid: AGAIN, here: here({ step: second }) }));
    expect(drawn(container)).toEqual(["0"]);
    expect(container.querySelector(`[data-turn="${rowId(harness, 0, AGAIN)}"]`)).not.toBeNull();
  });

  it("the whole of a long output is read from the conversation its turn is drawn from", async () => {
    // The copy numbers its turns by itself: what the earlier way left behind is not in it. Its own begin with the second.
    const saved = value([said(harness, COPY, 0, { id: rowId(harness, 1, COPY) }), said(harness, COPY, 1, { id: rowId(harness, 9, COPY) })], undefined, "g2");
    const loadFull = vi.fn(async (_ordinal: number) => undefined);
    const own = { value: saved, query: {}, total: 2, turnsByOrdinal: new Map([[0, {}], [1, {}]]), loadFull } as unknown as Parameters<typeof useWentBack>[2];
    const unsaved = { ...own, value: undefined, turnsByOrdinal: new Map() } as typeof own;
    const at = here();
    const { result, rerender } = renderHook((o: typeof own) => useWentBack(COPY, harness, o), {
      initialProps: unsaved,
      wrapper: ({ children }) => <WaysHereContext.Provider value={at}>{children}</WaysHereContext.Provider>,
    });
    await result.current.turns.loadFull(1);
    expect(fake.loadFull.mock.calls.map((c) => c[0])).toEqual([1]);
    expect(loadFull).not.toHaveBeenCalled();
    rerender(own);
    fake.loadFull.mockClear();
    // The first turn is still drawn from the earlier way, and the copy has the same number.
    await result.current.turns.loadFull(0);
    expect(fake.loadFull.mock.calls.map((c) => c[0])).toEqual([0]);
    expect(loadFull.mock.calls.map((c) => c[0])).toEqual([0]);
    await result.current.turns.loadFull(1);
    expect(fake.loadFull).toHaveBeenCalledTimes(1);
    expect(loadFull.mock.calls.map((c) => c[0])).toEqual([0, 1]);
  });

  it("the copy's own turns come after them once it is saved, none twice", () => {
    const { container, rerender } = render(view({ harness }));
    rerender(view({ harness, sid: COPY, here: here() }));
    const first = container.querySelector(`[data-turn="${rowId(harness, 0, COPY)}"]`);
    expect(first).not.toBeNull();
    fake.held[COPY] = value([said(harness, COPY, 0), said(harness, COPY, 1), said(harness, COPY, 8), said(harness, COPY, 9)], undefined, "g2");
    rerender(view({ harness, sid: COPY, here: here() }));
    expect(drawn(container)).toEqual(["0", "1", "8", "9"]);
    expect(container.querySelector(`[data-turn="${rowId(harness, 0, COPY)}"]`)).toBe(first);
  });
});
