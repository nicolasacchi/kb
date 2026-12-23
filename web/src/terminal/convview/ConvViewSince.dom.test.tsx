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
import { makeServer, mkTurn, stubView } from "./convTurnsFixture.testutil";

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

/** The terminal is on the page in front of the operator, with its conversation open. */
function open(turns: Turn[], presumed = false) {
  stubView(makeServer(turns, "g1"));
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

beforeEach(() => {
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

  it("the line stays for the visit while the mark moves to the newest turn, and is gone on the next visit", async () => {
    writeMark(SID, { at: when(5), turn: mkTurn(5).id });
    const first = open(session(8));
    await waitFor(() => expect(line(first.container)).not.toBeNull());
    act(() => {
      vi.mocked(document.hasFocus).mockReturnValue(false);
      window.dispatchEvent(new Event("blur"));
    });
    expect(readMark(SID)?.turn).toBe(mkTurn(7).id);
    expect(line(first.container)).not.toBeNull();
    act(() => {
      vi.mocked(document.hasFocus).mockReturnValue(true);
      window.dispatchEvent(new Event("focus"));
    });
    expect(line(first.container)).toBeNull();
  });
});
