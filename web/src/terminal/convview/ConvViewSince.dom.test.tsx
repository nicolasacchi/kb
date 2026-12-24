// @vitest-environment jsdom
// "New since you looked" in the Conversation view: before the first new turn, wherever that turn stands. The view,
// its list and the turns hook are real; the daemon is the synthetic in-memory `/view`.

import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { OPEN_TURNS } from "../../hooks/useConvTurns";
import { __resetLooked, readMark, watchLooking, writeMark } from "../looked";
import { BACK_MS } from "../visit";
import { makeServer, mkTurn, stubView, type FakeServer } from "./convTurnsFixture.testutil";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));

import { ConvView, clearConvPlaces } from "./ConvView";

const SID = "sid-1";
const TERM = "t1";
/** Long ago: every synthetic turn is older than the visit. */
const START = Date.parse("2025-01-01T00:00:00Z");
const when = (n: number): number => START + n * 60_000;
const tool = (headline: string): Item =>
  ({
    item: "ToolCall",
    name: "Read",
    kind: "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "ok", is_error: false, raw: "" },
    unpaired: false,
    path_for_link: null,
  }) as Item;
const turnAt = (n: number, over: Partial<Turn> = {}): Turn =>
  mkTurn(n, { ts: new Date(when(n)).toISOString(), role: n % 2 === 0 ? "human" : "assistant", ...over });
const session = (count: number): Turn[] => Array.from({ length: count }, (_, i) => turnAt(i));

let stop: (() => void) | null = null;
let server: FakeServer;
/** How far (ms) the clock is ahead of the real one. */
let ahead = 0;

/** The terminal is on the page in front of the operator, with its conversation open. */
function open(turns: Turn[], presumed = false) {
  server = makeServer(turns, "g1");
  stubView(server);
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const r = render(
    <QueryClientProvider client={qc}>
      <ConvView
        sid={SID}
        presumed={presumed}
        harness="claude"
        termId={TERM}
        termFontPx={14}
        onClose={() => undefined}
        height={400}
        onFocusTerm={() => undefined}
      />
    </QueryClientProvider>,
  );
  act(() => {
    stop = watchLooking(TERM, SID, () => true);
  });
  return r;
}
const shown = (c: HTMLElement): HTMLElement[] => Array.from(c.querySelectorAll<HTMLElement>('[data-testid="convview-turn"]'));
const line = (c: HTMLElement): HTMLElement | null => c.querySelector('[data-testid="convview-since"]');

function away(): void {
  act(() => {
    vi.mocked(document.hasFocus).mockReturnValue(false);
    window.dispatchEvent(new Event("blur"));
  });
}
function back(): void {
  act(() => {
    vi.mocked(document.hasFocus).mockReturnValue(true);
    window.dispatchEvent(new Event("focus"));
  });
}
/** The operator has looked for long enough: the mark names turn `n`. */
const looked = (n: number): Promise<void> => waitFor(() => expect(readMark(SID)?.turn).toBe(mkTurn(n).id), { timeout: 5_000 });
const pause = (ms: number): Promise<void> => act(() => new Promise<void>((done) => setTimeout(done, ms)));

beforeEach(() => {
  ahead = 0;
  const real = Date.now;
  vi.spyOn(Date, "now").mockImplementation(() => real() + ahead);
  window.localStorage.clear();
  __resetLooked();
  clearConvPlaces();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  act(() => stop?.());
  stop = null;
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("New since you looked", () => {
  it("stands right before the first new turn and says how many there are", async () => {
    writeMark(SID, { at: when(5), turn: mkTurn(5).id });
    const { container } = open(session(8));
    await waitFor(() => expect(line(container)).not.toBeNull());
    expect(line(container)!.textContent).toBe("New since you looked: 2 turns");
    expect(line(container)!.nextElementSibling?.getAttribute("data-turn")).toBe(mkTurn(6).id);
  });

  it("a first visit has no line and no way to one, and neither has a session linked by its folder only", async () => {
    const first = open(session(8));
    await waitFor(() => expect(shown(first.container)).toHaveLength(8));
    expect(line(first.container)).toBeNull();
    expect(first.queryByTestId("convview-since-go")).toBeNull();
    act(() => stop?.());
    first.unmount();
    writeMark(SID, { at: when(5), turn: null });
    const guessed = open(session(8), true);
    await waitFor(() => expect(shown(guessed.container)).toHaveLength(8));
    expect(line(guessed.container)).toBeNull();
  });

  it("inside one run of work it parts the run: the steps before it stay folded together, the new ones after it", async () => {
    const steps = (n: number): Turn => turnAt(n, { role: "assistant", items: [tool(`${n}a`), tool(`${n}b`)] });
    writeMark(SID, { at: when(2), turn: mkTurn(2).id });
    const { container } = open([turnAt(0), steps(1), steps(2), steps(3), steps(4)]);
    await waitFor(() => expect(line(container)).not.toBeNull());
    expect(line(container)!.nextElementSibling?.getAttribute("data-turn")).toBe(mkTurn(3).id);
    const runs = Array.from(container.querySelectorAll('[data-testid="convview-work"]'), (e) => e.textContent);
    expect(runs).toEqual(["Worked 4 steps 4 tool calls", "Worked 4 steps 4 tool calls"]);
  });

  it("with the first new turn not loaded there is no line yet; the control loads up to it", async () => {
    writeMark(SID, { at: when(9), turn: mkTurn(9).id });
    const r = open(session(40));
    await waitFor(() => expect(shown(r.container)).toHaveLength(OPEN_TURNS));
    expect(line(r.container)).toBeNull();
    const go = r.getByTestId("convview-since-go");
    expect(go.textContent).toBe(`${OPEN_TURNS}+ new`);
    expect(go.getAttribute("aria-label")).toBe(`${OPEN_TURNS}+ new turns since you looked. Go to the first`);
    fireEvent.click(go);
    await waitFor(() => expect(line(r.container)).not.toBeNull());
    expect(line(r.container)!.textContent).toBe("New since you looked: 30 turns");
    expect(line(r.container)!.nextElementSibling?.getAttribute("data-turn")).toBe(mkTurn(10).id);
  });

  it("the line stays for the visit, through a glance elsewhere too, while the mark moves to the newest turn; the next visit has none", async () => {
    writeMark(SID, { at: when(5), turn: mkTurn(5).id });
    const { container } = open(session(8));
    await waitFor(() => expect(line(container)).not.toBeNull());
    await looked(7);
    expect(line(container)).not.toBeNull();
    away();
    back();
    expect(line(container)).not.toBeNull();
    away();
    ahead += BACK_MS;
    back();
    expect(line(container)).toBeNull();
  });

  describe("on the way to a line that is not loaded yet", () => {
    const COUNT = 400;
    const older = (): number => server.calls.filter((c) => c.includes("..")).length;
    /** The control was pressed and the first older turns are being read. */
    async function going() {
      writeMark(SID, { at: when(9), turn: mkTurn(9).id });
      const r = open(session(COUNT));
      await waitFor(() => expect(shown(r.container)).toHaveLength(OPEN_TURNS));
      await looked(COUNT - 1);
      server.delayMs = 150;
      fireEvent.click(r.getByTestId("convview-since-go"));
      await waitFor(() => expect(older()).toBeGreaterThan(0));
      return r;
    }
    /** What was being read arrives, and nothing more is asked for: the way to the line takes ten reads. */
    async function nothingMore(container: HTMLElement): Promise<void> {
      await pause(400);
      const asked = older();
      await pause(400);
      expect(older()).toBe(asked);
      expect(line(container)).toBeNull();
    }

    it("a visit that begins meanwhile and has nothing new ends it: the session is not loaded to its start", async () => {
      const { container, queryByTestId } = await going();
      away();
      ahead += BACK_MS;
      back();
      expect(queryByTestId("convview-since-go")).toBeNull();
      await nothingMore(container);
    });

    it("the operator's own scroll ends it", async () => {
      const { container, getByTestId } = await going();
      fireEvent.wheel(getByTestId("convview-scroll"), { deltaY: -10 });
      await nothingMore(container);
      expect(getByTestId("convview-since-go")).not.toBeNull();
    });
  });
});
