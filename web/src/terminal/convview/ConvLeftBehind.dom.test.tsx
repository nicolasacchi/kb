// @vitest-environment jsdom
// WAYS-LEFT - the line where a conversation went back, in the real Conversation view (list and find included).
// The data hooks are faked; which turns were left is pinned in leftBehind.test.ts. Everything is synthetic.

import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TailResult } from "../../api/convTail";
import type { ConvMatch } from "../../api/generated/ConvMatch";
import type { ConvTurnsValue } from "./mergeTurns";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({
  value: null as unknown,
  tail: { state: "off", result: undefined } as { state: "ok" | "off"; result: unknown },
  matches: [] as unknown[],
}));

vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
vi.mock("../../hooks/useConvTail", () => ({ useConvTail: () => fake.tail }));
vi.mock("../../hooks/useConvTurns", () => ({
  useConvTurns: () => ({
    value: fake.value,
    query: { isError: false, isPending: false, refetch: vi.fn() },
    turnsByOrdinal: new Map(),
    total: (fake.value as ConvTurnsValue).total,
    loadedFrom: 0,
    visibleCount: 6,
    loadOlder: vi.fn(async () => undefined),
    loadThrough: vi.fn(async () => undefined),
    loadAll: vi.fn(async () => undefined),
  }),
}));
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({ useSessionFiles: () => ({ data: [] }), useSessionCommits: () => ({ data: [] }) }));
vi.mock("../../hooks/useConvFind", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useConvFind")>()),
  useConvFind: (_sid: string, q: string) => ({
    status: "ok",
    q,
    result: { kind: "ok", find: { q, scope: "all", total_matches: fake.matches.length, truncated: false, matches: fake.matches } },
  }),
}));

import { mkTurn } from "./convTurnsFixture.testutil";
import { clearConvPlaces, ConvView } from "./ConvView";

const id = (n: number): string => mkTurn(n).id;
const said = (n: number): string => `synthetic words ${n}`;
const turn = (n: number) => mkTurn(n, { role: n % 2 === 0 ? "human" : "assistant", items: [{ item: "Prose", text: said(n) }] });

/** Six turns, of which `left` were left behind. */
function held(left: number[], note?: string): ConvTurnsValue {
  return {
    total: 6,
    captureGen: "1000-6",
    windows: [{ from: 0, to: 5, turns: [0, 1, 2, 3, 4, 5].map(turn) }],
    ...(left.length > 0 ? { left: { ids: left.map(id), notes: note ? [{ turn_id: id(left[0]), text: note }] : [] } } : {}),
  };
}

function props(phone: boolean, harness = "claude", height = 400) {
  return {
    sid: "sid-1",
    presumed: false,
    harness,
    termId: "t1",
    termFontPx: 14,
    stripRows: 8,
    onStripRows: () => undefined,
    onClose: () => undefined,
    height,
    cellPx: 17,
    maxStripRows: 20,
    onFocusTerm: () => undefined,
    ...(phone ? { phone: true } : {}),
  };
}

// ----------------------------------------------------------------- layout stub (scroller metrics only)

const metrics = { scrollHeight: 1000, clientHeight: 300 };
const tops = new WeakMap<Element, number>();
const isScroller = (e: Element): boolean => e.getAttribute("data-testid") === "convview-scroll";
const protoDescs = {
  clientHeight: Object.getOwnPropertyDescriptor(Element.prototype, "clientHeight"),
  scrollHeight: Object.getOwnPropertyDescriptor(Element.prototype, "scrollHeight"),
  scrollTop: Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop"),
};

function installLayout(): void {
  const def = (name: keyof typeof protoDescs, get: (e: Element) => number, set?: (e: Element, v: number) => void) => {
    const orig = protoDescs[name];
    Object.defineProperty(Element.prototype, name, {
      configurable: true,
      get(this: Element) {
        return isScroller(this) ? get(this) : (orig?.get?.call(this) ?? 0);
      },
      set(this: Element, v: number) {
        if (isScroller(this) && set) set(this, v);
        else orig?.set?.call(this, v);
      },
    });
  };
  def("clientHeight", () => metrics.clientHeight);
  def("scrollHeight", () => metrics.scrollHeight);
  def("scrollTop", (e) => tops.get(e) ?? 0, (e, v) => tops.set(e, v));
}

function restoreLayout(): void {
  for (const [name, d] of Object.entries(protoDescs)) {
    if (d) Object.defineProperty(Element.prototype, name, d);
    else delete (Element.prototype as unknown as Record<string, unknown>)[name];
  }
}

const settle = () =>
  act(async () => {
    await new Promise<void>((r) => setTimeout(r, 60));
  });

const scroller = (c: HTMLElement): HTMLElement => c.querySelector('[data-testid="convview-scroll"]') as HTMLElement;
const shown = (c: HTMLElement): (string | null)[] =>
  [...c.querySelectorAll('[data-testid="convview-turn"]')].map((e) => e.getAttribute("data-turn"));
/** Whether `a` stands before `b` in the page. */
const isBefore = (a: Element, b: Element): boolean => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
const turnEl = (c: HTMLElement, n: number): Element => c.querySelector(`[data-turn="${id(n)}"]`) as Element;

let writeText: ReturnType<typeof vi.fn>;

beforeEach(() => {
  installLayout();
  clearConvPlaces();
  fake.value = held([2, 3]);
  fake.tail = { state: "off", result: undefined };
  fake.matches = [];
  writeText = vi.fn(async () => undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
});
afterEach(() => {
  cleanup();
  restoreLayout();
});

describe.each([false, true])("what was left behind (phone=%s)", (phone) => {
  it("nothing was left: no line, every turn", () => {
    fake.value = held([]);
    const { container, queryByTestId } = render(<ConvView {...props(phone)} />);
    expect(queryByTestId("convview-left")).toBeNull();
    expect(shown(container)).toEqual([0, 1, 2, 3, 4, 5].map(id));
  });

  it.each(["claude", "omp"])("is one folded line at its place, the same for %s", (harness) => {
    const { container, getByTestId } = render(<ConvView {...props(phone, harness)} />);
    expect(shown(container)).toEqual([0, 1, 4, 5].map(id));
    const line = getByTestId("convview-left");
    expect(line.querySelector(".kb-convview__lefttext")?.textContent).toBe("Here the conversation went back. 2 messages were left behind.");
    expect(isBefore(turnEl(container, 1), line) && isBefore(line, turnEl(container, 4))).toBe(true);
    const show = getByTestId("convview-left-show");
    expect(show.textContent).toBe("Show");
    expect(show.getAttribute("aria-expanded")).toBe("false");
  });

  it("opens there, marks them, and folds again", () => {
    const { container, getByTestId } = render(<ConvView {...props(phone)} />);
    fireEvent.click(getByTestId("convview-left-show"));
    expect(shown(container)).toEqual([0, 1, 2, 3, 4, 5].map(id));
    expect([...container.querySelectorAll(".kb-convview__turn--left")].map((e) => e.getAttribute("data-turn"))).toEqual([2, 3].map(id));
    expect(isBefore(getByTestId("convview-left"), turnEl(container, 2))).toBe(true);
    const hide = getByTestId("convview-left-show");
    expect(hide.textContent).toBe("Hide");
    expect(hide.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(hide);
    expect(shown(container)).toEqual([0, 1, 4, 5].map(id));
  });

  it("what the agent wrote about them stands under the line", () => {
    fake.value = held([2, 3], "Tried a cache; it was too slow.");
    const { getByTestId } = render(<ConvView {...props(phone)} />);
    expect(getByTestId("convview-left").textContent).toContain("Tried a cache; it was too slow.");
  });

  it("the live tail says it before the next capture does", () => {
    fake.value = held([]);
    const { container, getByTestId, rerender } = render(<ConvView {...props(phone)} />);
    expect(shown(container)).toHaveLength(6);
    const result: TailResult = {
      available: true,
      sessionId: "sid-1",
      turns: [],
      left: [id(4), id(5)],
      judgedFrom: id(0),
      captureNewestTurnId: id(5),
      nextFrom: 0,
      size: 0,
      gap: false,
      asOfUnix: Math.floor(Date.now() / 1000),
      requestedAfter: id(5),
    };
    fake.tail = { state: "ok", result };
    rerender(<ConvView {...props(phone, "claude", 401)} />);
    expect(shown(container)).toEqual([0, 1, 2, 3].map(id));
    expect(isBefore(turnEl(container, 3), getByTestId("convview-left"))).toBe(true);
  });

  it("Find finds a word in it, says where it is, and opens it", async () => {
    const m: ConvMatch = { n: 2, id: id(2), field: "prompt", excerpt: said(2), left_behind: true };
    fake.matches = [m, { ...m, n: 4, id: id(4), excerpt: said(4), left_behind: false }];
    const { container, getByTestId, getAllByTestId } = render(<ConvView {...props(phone)} />);
    if (phone) fireEvent.click(getByTestId("convview-find-open"));
    else fireEvent.focus(getByTestId("convview-find-input"));
    fireEvent.change(getByTestId("convview-find-input"), { target: { value: "synthetic" } });
    await waitFor(() => expect(getAllByTestId("convview-find-g1-hit")).toHaveLength(2));
    const [inLeft, other] = getAllByTestId("convview-find-g1-hit");
    expect(inLeft.textContent).toContain("left behind");
    expect(other.textContent).not.toContain("left behind");
    expect(shown(container)).not.toContain(id(2));
    await act(async () => void fireEvent.click(inLeft));
    await waitFor(() => expect(shown(container)).toContain(id(2)));
  });

  it("Copy takes the conversation alone, also while they are shown", async () => {
    const { getByTestId } = render(<ConvView {...props(phone)} />);
    fireEvent.click(getByTestId("convview-left-show"));
    if (phone) fireEvent.click(getByTestId("convview-options"));
    await act(async () => void fireEvent.click(getByTestId("convview-copy-all")));
    const text = writeText.mock.calls.at(-1)![0] as string;
    expect(text).toContain(said(4));
    expect(text).not.toContain(said(2));
  });
});

describe("the place being read", () => {
  it("Show at the very end does not follow the end: the line stays under the finger", async () => {
    fake.value = held([4, 5]);
    metrics.scrollHeight = 1000;
    const { container, getByTestId } = render(<ConvView {...props(false)} />);
    await settle();
    const at = tops.get(scroller(container));
    // The list grew by what is shown now.
    metrics.scrollHeight = 1600;
    fireEvent.click(getByTestId("convview-left-show"));
    await settle();
    expect(shown(container)).toHaveLength(6);
    expect(tops.get(scroller(container))).toBe(at);
    metrics.scrollHeight = 1000;
  });
});
