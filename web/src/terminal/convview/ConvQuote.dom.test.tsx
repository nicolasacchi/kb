// @vitest-environment jsdom
// QUOTE - in the Conversation view: a selection in a turn, a whole answer, a code block, Alt+Q, and the phone's fixed
// button. The real ConvView and list are mounted over a faked daemon. Everything here is synthetic.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type * as ConvFind from "../../hooks/useConvFind";
import { rigFetch, type FetchRig } from "../phone/driveTestkit";
import { tellQuotePlace } from "../quote/quotePlace";
import { KEEP_MS } from "../quote/useSelectionOffer";

vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useConvTail", () => ({ useConvTail: () => ({ state: "off", result: undefined }) }));
vi.mock("../../hooks/useConvSubagents", () => ({ useConvSubagents: () => ({ cards: [], reader: undefined }) }));
vi.mock("../../hooks/useConvTurns", () => {
  const turn = (n: number, role: string, text: string) => ({
    id: `t-${n}`,
    ordinal: n,
    role,
    ts: "2026-05-01T12:00:00Z",
    sidechain: false,
    agent_id: null,
    raw_lines: [n],
    items: [{ item: "Prose", text }],
  });
  const value = {
    total: 2,
    captureGen: "1000-2",
    windows: [{ from: 1, to: 2, turns: [turn(1, "human", "synthetic question"), turn(2, "assistant", "use the cache\n\n```ts\nif (a) {\n  b();\n}\n```")] }],
  };
  return {
    useConvTurns: () => ({
      value,
      query: { isError: false, isPending: false, refetch: vi.fn() },
      turnsByOrdinal: new Map(),
      total: 2,
      loadedFrom: 1,
      visibleCount: 2,
      loadOlder: vi.fn(async () => undefined),
      loadThrough: vi.fn(async () => undefined),
      loadAll: vi.fn(async () => undefined),
    }),
  };
});
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({ useSessionFiles: () => ({ data: [] }), useSessionCommits: () => ({ data: [] }) }));
vi.mock("../../hooks/useConvFind", async (orig) => ({
  ...(await orig<typeof ConvFind>()),
  useConvFind: () => ({ status: "ok", q: "", result: { kind: "ok", find: { q: "", scope: "all", total_matches: 0, truncated: false, matches: [] } } }),
}));

import { ConvView } from "./ConvView";

const T = "abcd1234";
let rig: FetchRig;
let end: () => void;
const focus = vi.fn();
const texts = (): unknown[] => rig.calls.filter((c) => c.url.endsWith("/paste")).map((c) => c.json?.text);

function view(harness: string, phone: boolean): void {
  render(
    <ConvView sid="sid-1" presumed={false} harness={harness} termId={T} termFontPx={14} onClose={() => undefined} height={400} onFocusTerm={() => undefined} phone={phone} />,
  );
}
/** Select "the cache" of the answer and let the view read it. */
async function pick(): Promise<void> {
  const answer = document.querySelector('[data-turn="t-2"] .kb-cvmd p')!;
  const walk = document.createTreeWalker(answer, NodeFilter.SHOW_TEXT);
  const node = walk.nextNode() as Text;
  const from = node.data.indexOf("the cache");
  await act(async () => {
    document.getSelection()!.setBaseAndExtent(node, from, node, from + "the cache".length);
    document.dispatchEvent(new Event("selectionchange"));
    await vi.advanceTimersByTimeAsync(100);
  });
}
const clearSelection = async (ms: number): Promise<void> => {
  await act(async () => {
    document.getSelection()!.removeAllRanges();
    document.dispatchEvent(new Event("selectionchange"));
    await vi.advanceTimersByTimeAsync(ms);
  });
};

/** Every answer that is due. */
async function rest(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 10; i += 1) await vi.advanceTimersByTimeAsync(1);
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  rig = rigFetch();
  focus.mockClear();
  end = tellQuotePlace(T, { rowHasText: () => false, brackets: () => true, focus });
  // jsdom lays nothing out: every box is at 0, 0, and the end of the selection too.
  Object.defineProperty(Range.prototype, "getClientRects", { configurable: true, value: () => [{ left: 0, right: 0, top: 0, bottom: 0, width: 1, height: 0 }] });
});
afterEach(() => {
  cleanup();
  end();
  delete (Range.prototype as unknown as Record<string, unknown>).getClientRects;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe.each(["claude", "omp"])("the conversation of %s", (harness) => {
  it("a selection offers Quote; a press writes it, clears it and gives the keyboard to the prompt", async () => {
    view(harness, false);
    expect(screen.queryByTestId("kb-quote")).toBeNull();
    await pick();
    expect(document.getSelection()!.toString()).toBe("the cache");
    fireEvent.click(screen.getByTestId("kb-quote"));
    await rest();
    expect(texts()).toEqual(['"the cache" ']);
    expect(document.getSelection()!.isCollapsed).toBe(true);
    expect(focus).toHaveBeenCalledOnce();
    expect(screen.queryByTestId("kb-quote")).toBeNull();
  });

  it("a press on the scrollbar, which has no end the page hears of, does not lose the button", async () => {
    view(harness, false);
    await pick();
    fireEvent.pointerDown(screen.getByTestId("convview"), { button: 0, buttons: 1 });
    expect(screen.queryByTestId("kb-quote")).toBeNull();
    fireEvent.pointerMove(window, { buttons: 0 });
    await rest();
    expect(screen.queryByTestId("kb-quote")).not.toBeNull();
  });

  it("Alt+Q quotes it; with nothing selected the key is not taken", async () => {
    view(harness, false);
    const chord = { code: "KeyQ", key: "q", altKey: true };
    expect(fireEvent.keyDown(window, chord)).toBe(true);
    await pick();
    expect(fireEvent.keyDown(window, chord)).toBe(false);
    await rest();
    expect(texts()).toEqual(['"the cache" ']);
  });

  it.each([false, true])("a whole answer and a code block have a Quote of their own, a prompt has none (phone: %s)", async (phone) => {
    view(harness, phone);
    const whole = screen.getAllByTestId("convview-quote-answer");
    expect(whole.map((b) => b.closest<HTMLElement>("[data-turn]")!.dataset.turn)).toEqual(["t-2"]);
    fireEvent.click(whole[0]);
    fireEvent.click(screen.getByTestId("convmd-quote"));
    await rest();
    expect(texts()).toEqual(["> use the cache\n> \n> ```ts\n> if (a) {\n>   b();\n> }\n> ```\n\n", "\n> if (a) {\n>   b();\n> }\n\n"]);
  });

  it("on the phone the text outlives the tap that takes the selection away, for a moment", async () => {
    view(harness, true);
    await pick();
    await clearSelection(200);
    fireEvent.click(screen.getByTestId("kb-quote"));
    await rest();
    expect(texts()).toEqual(['"the cache" ']);
    await pick();
    await clearSelection(KEEP_MS + 100);
    expect(screen.queryByTestId("kb-quote")).toBeNull();
  });
});
