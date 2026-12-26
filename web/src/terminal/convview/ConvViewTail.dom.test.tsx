// @vitest-environment jsdom
// TAILSPA - the Conversation view with the live tail. The real ConvView, list and find are mounted; the
// data hooks are faked (the poll itself is pinned in useConvTail.test.tsx, the merge in mergeTail.test.ts).
// Everything here is synthetic.

import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { unavailableTail, type TailResult, type TailTurnWire } from "../../api/convTail";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({
  row: null as Record<string, unknown> | null,
  tail: { state: "off", result: undefined } as { state: "ok" | "off"; result: unknown; writing?: unknown; receivedAt?: number },
  /** No capture so far: the first turn. */
  bare: false,
}));
const toastErr = vi.hoisted(() => vi.fn());
const toastOk = vi.hoisted(() => vi.fn());

// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../lib/toast", () => ({ toast: { err: toastErr, ok: toastOk, info: vi.fn() } }));
vi.mock("../../hooks/useConvTail", () => ({ useConvTail: () => fake.tail }));
vi.mock("../../hooks/useConvTurns", () => {
  const id = (n: number) => `t-${n.toString(16).padStart(12, "0")}`;
  const turn = (n: number, role: string, text: string) => ({
    id: id(n),
    ordinal: n,
    role,
    ts: null,
    sidechain: false,
    agent_id: null,
    raw_lines: [n],
    items: [{ item: "Prose", text }],
  });
  const value = {
    total: 2,
    captureGen: "1000-2",
    windows: [{ from: 1, to: 2, turns: [turn(1, "human", "synthetic question"), turn(2, "assistant", "synthetic captured answer")] }],
  };
  const none = { total: 0, captureGen: "", windows: [] };
  return {
    useConvTurns: () => ({
      value: fake.bare ? none : value,
      query: { isError: false, isPending: false, refetch: vi.fn() },
      turnsByOrdinal: new Map(),
      total: fake.bare ? 0 : 2,
      loadedFrom: 1,
      visibleCount: 2,
      loadOlder: vi.fn(async () => undefined),
      loadThrough: vi.fn(async () => undefined),
      loadAll: vi.fn(async () => undefined),
    }),
  };
});
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: fake.row ? [fake.row] : [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({ useSessionFiles: () => ({ data: [] }), useSessionCommits: () => ({ data: [] }) }));
vi.mock("../../hooks/useConvFind", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useConvFind")>()),
  useConvFind: () => ({ status: "ok", q: "", result: { kind: "ok", find: { q: "", scope: "all", total_matches: 0, truncated: false, matches: [] } } }),
}));

import { __resetLooked, readMark, watchLooking } from "../looked";
import { ConvView } from "./ConvView";

const id = (n: number) => `t-${n.toString(16).padStart(12, "0")}`;

function wire(n: number, text: string, over: Partial<TailTurnWire> = {}): TailTurnWire {
  return {
    id: id(n),
    ordinal: 0,
    role: "assistant",
    ts: null,
    sidechain: false,
    agent_id: null,
    raw_lines: [],
    items: [{ item: "Prose", text }],
    provisional: false,
    stable: true,
    ...over,
  } as TailTurnWire;
}

function result(turns: TailTurnWire[], over: Partial<TailResult> = {}): TailResult {
  return {
    available: true,
    sessionId: "sid-1",
    turns,
    captureNewestTurnId: null,
    nextFrom: 0,
    size: 0,
    gap: false,
    asOfUnix: Math.floor(Date.now() / 1000) - 5,
    requestedAfter: id(2),
    ...over,
  };
}

const working = { session_id: "sid-1", holder: "agent", state: "working", blocked: false, since_unix: 1_000 };

function props(phone: boolean, height = 400) {
  return {
    sid: "sid-1",
    presumed: false,
    harness: "claude",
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

let writeText: ReturnType<typeof vi.fn>;

beforeEach(() => {
  installLayout();
  metrics.scrollHeight = 1000;
  fake.bare = false;
  fake.row = null;
  fake.tail = { state: "off", result: undefined };
  toastErr.mockClear();
  writeText = vi.fn(async () => undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
});
afterEach(() => {
  cleanup();
  restoreLayout();
});

const turnEl = (c: HTMLElement, n: number): HTMLElement | null => c.querySelector(`[data-turn="${id(n)}"]`);

describe.each([false, true])("the live tail in the Conversation view (phone=%s)", (phone) => {
  it("shows the tail turns after the capture, marks the one in progress, and copies only the closed ones", async () => {
    fake.row = working;
    fake.tail = {
      state: "ok",
      result: result([wire(3, "closed live answer"), wire(4, "still being written", { provisional: true })]),
    };
    const { container, getAllByTestId } = render(<ConvView {...props(phone)} />);
    expect(getAllByTestId("convview-turn").map((e) => e.getAttribute("data-turn"))).toEqual([id(1), id(2), id(3), id(4)]);

    const marks = container.querySelectorAll('[data-testid="convview-provisional"]');
    expect(marks).toHaveLength(1);
    expect(marks[0].textContent).toBe("in progress");
    expect(marks[0].getAttribute("aria-label")).toBe("in progress");
    expect(marks[0].closest("[data-turn]")?.getAttribute("data-turn")).toBe(id(4));

    const live = turnEl(container, 4)?.querySelector<HTMLElement>('[data-testid="convview-copy-answer"]');
    expect(live?.getAttribute("aria-disabled")).toBe("true");
    expect(live?.getAttribute("title")).toBe("turn still in progress");
    fireEvent.click(live as HTMLElement);
    expect(writeText).not.toHaveBeenCalled();

    const closed = turnEl(container, 3)?.querySelector<HTMLElement>('[data-testid="convview-copy-answer"]');
    expect(closed?.getAttribute("aria-disabled")).toBeNull();
    fireEvent.click(closed as HTMLElement);
    expect(writeText).toHaveBeenCalledWith("closed live answer");
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("an unavailable tail renders byte for byte what no tail renders, with no toast", () => {
    fake.row = working;
    fake.tail = { state: "off", result: undefined };
    const a = render(<ConvView {...props(phone)} />);
    const none = a.container.innerHTML;
    cleanup();
    fake.tail = { state: "off", result: unavailableTail(id(2)) };
    const b = render(<ConvView {...props(phone)} />);
    expect(b.container.innerHTML).toBe(none);
    expect(b.container.querySelector("[data-tail]")).toBeNull();
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("the footer says Live while working, and keeps the refusal text and adds that the tail is on", () => {
    fake.row = working;
    fake.tail = { state: "ok", result: result([]) };
    const a = render(<ConvView {...props(phone)} />);
    const foot = a.getByTestId("convview-footer");
    expect(foot.getAttribute("data-state")).toBe("working");
    expect(foot.getAttribute("data-tail")).toBe("on");
    expect(foot.textContent).toMatch(/^Live( - \d+ s behind)?$/);
    cleanup();

    fake.row = { ...working, status: { capture: { state: "refused", reason: "over_cap" } } };
    const b = render(<ConvView {...props(phone)} />);
    const refused = b.getByTestId("convview-footer");
    expect(refused.getAttribute("data-state")).toBe("capture-refused");
    expect(refused.textContent).toMatch(/^Capture refused: .+ Last capture .+ ago\. Live tail on$/);
    cleanup();

    fake.tail = { state: "off", result: undefined };
    const c = render(<ConvView {...props(phone)} />);
    expect(c.getByTestId("convview-footer").textContent).toMatch(/^Capture refused: .+ Last capture .+ ago$/);
  });

  it("with the tail on but the session idle, the capture text and its hint stay", () => {
    fake.row = { ...working, holder: "human", state: "waiting" };
    fake.tail = { state: "ok", result: result([wire(3, "closed live answer")]) };
    const { getByTestId } = render(<ConvView {...props(phone)} />);
    expect(getByTestId("convview-footer").textContent).toMatch(/^As of last capture, .+ ago/);
  });

  it("an answer that ends with points has a button for each once the agent waits, and writes without an Enter", async () => {
    const posts: { url: string; body: unknown }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        posts.push({ url, body: JSON.parse(String(init?.body)) as unknown });
        return Response.json({});
      }),
    );
    const answer = wire(3, "Two ways are open:\n\n- **A.** The first\n- **B.** The second");
    fake.row = working;
    fake.tail = { state: "ok", result: result([answer]) };
    const { getByTestId, queryByTestId, rerender } = render(<ConvView {...props(phone)} />);
    expect(queryByTestId("answer-points")).toBeNull();
    fake.row = { ...working, holder: "human", state: "waiting" };
    rerender(<ConvView {...props(phone)} height={401} />);
    fireEvent.click(getByTestId("answer-point-B"));
    fireEvent.click(getByTestId("answer-points-write"));
    await waitFor(() => expect(posts).toEqual([{ url: "/api/terms/t1/paste", body: { text: "Go on with point B." } }]));
    vi.unstubAllGlobals();
  });

  it("a gap draws no tail turn and says so without guessing", () => {
    fake.row = working;
    fake.tail = { state: "ok", result: result([wire(9, "after the gap"), wire(10, "also after")], { gap: true, requestedAfter: id(2) }) };
    const { getByTestId, queryByText, getAllByTestId } = render(<ConvView {...props(phone)} />);
    expect(getByTestId("convview-tail-gap").textContent).toBe("At least 2 newer turns not shown until the next capture");
    expect(queryByText("after the gap")).toBeNull();
    expect(getAllByTestId("convview-turn")).toHaveLength(2);
  });

  it("a tail turn is found in the live group and counted in the coverage caption", async () => {
    fake.row = working;
    fake.tail = { state: "ok", result: result([wire(3, "closed live answer"), wire(4, "a zebra in the live turn", { provisional: true })]) };
    const { getByTestId, getAllByTestId } = render(<ConvView {...props(phone)} />);
    if (phone) fireEvent.click(getByTestId("convview-find-open"));
    else fireEvent.focus(getByTestId("convview-find-input"));
    fireEvent.change(getByTestId("convview-find-input"), { target: { value: "zebra" } });
    await waitFor(() => expect(getAllByTestId("convview-find-g1-hit")).toHaveLength(1));
    const hit = getAllByTestId("convview-find-g1-hit")[0];
    expect(hit.textContent).toContain("live");
    expect(hit.textContent).toContain("zebra");
    fireEvent.click(getByTestId("convview-find-tools"));
    await waitFor(() => expect(getByTestId("convview-find-g2-head").textContent).toContain("includes 2 live turns"));
    expect(getByTestId("convview-find-g2-head").textContent).toContain("4 of 4 turns loaded");
  });
});

const HALF = [{ kind: "text", text: "half an **answer** " }];
const writingTail = (turns: TailTurnWire[], blocks: unknown[] = HALF, over: Record<string, unknown> = {}) => {
  const asOfUnix = Math.floor(Date.now() / 1000);
  return {
    state: "ok" as const,
    result: result(turns, { asOfUnix, lastEntryUnix: asOfUnix - 24, lastAnswerUnix: asOfUnix - 24 }),
    writing: { secs: 24, blocks, cut: false, ...over },
    receivedAt: Date.now(),
  };
};
const said = (c: HTMLElement, text: string): number => (c.textContent ?? "").split(text).length - 1;

describe.each([false, true])("the message being written (phone=%s)", (phone) => {
  it("stands last, marked as unfinished, is no turn, and its log announces nothing", () => {
    fake.row = working;
    fake.tail = writingTail([wire(3, "so far", { provisional: true })]);
    const { container, getByTestId, getAllByTestId } = render(<ConvView {...props(phone)} />);
    const el = getByTestId("convview-writing");
    expect(el.textContent).toContain("half an answer");
    expect(el.querySelector("strong")?.textContent).toBe("answer");
    expect(getByTestId("convview-writing-mark").textContent).toBe("unfinished");
    const log = el.closest('[role="log"]');
    expect(log?.getAttribute("aria-live")).toBe("off");
    expect(log?.lastElementChild).toBe(el);
    expect(getAllByTestId("convview-turn")).toHaveLength(3);
    expect(el.querySelector("button")).toBeNull();
    expect(container.querySelectorAll('[data-testid="convview-writing"]')).toHaveLength(1);
  });

  it("gives its place to the finished message in one step: no moment with both or with neither", () => {
    fake.row = working;
    fake.tail = writingTail([wire(3, "so far", { provisional: true })], [{ kind: "text", text: "the whole line" }]);
    const { container, queryByTestId, rerender } = render(<ConvView {...props(phone)} />);
    expect(said(container, "the whole line")).toBe(1);
    const done = wire(3, "so far", { provisional: true });
    fake.tail = {
      state: "ok",
      result: result([{ ...done, items: [...done.items, { item: "Prose", text: "the whole line" }] }]),
      writing: undefined,
      receivedAt: Date.now(),
    };
    rerender(<ConvView {...props(phone, 401)} />);
    expect(said(container, "the whole line")).toBe(1);
    expect(queryByTestId("convview-writing")).toBeNull();
  });

  it("folded kinds show their size, a cut message says so, and a figure is not drawn from half its source", () => {
    fake.row = working;
    const blocks = [
      { kind: "thinking", text: "private reasoning" },
      { kind: "text", text: "see\n\n```mermaid\ngraph TD; A-->\n```\n" },
    ];
    fake.tail = writingTail([], blocks, { cut: true });
    const { getByTestId, container } = render(<ConvView {...props(phone)} />);
    expect(getByTestId("convview-writing-folded").textContent).toBe("Thinking, 17 characters");
    expect(container.textContent).not.toContain("private reasoning");
    expect(getByTestId("convview-writing-cut").textContent).toBe("This message is longer. The rest shows when it is finished.");
    expect(getByTestId("convview-writing").querySelector("iframe")).toBeNull();
    expect(getByTestId("convview-writing").textContent).toContain("graph TD");
  });

  it("the footer says what the agent does and since when, and its name does not count", () => {
    fake.row = working;
    fake.tail = writingTail([]);
    const a = render(<ConvView {...props(phone)} />);
    const foot = a.getByTestId("convview-footer");
    expect(foot.textContent).toMatch(/^Writing for 2[45] s$/);
    if (phone) for (const name of ["title", "aria-label"]) expect(foot.getAttribute(name)).toBe("Writing");
    cleanup();
    // Claude, or an older plugin: no words, and still not "Live".
    fake.tail = { ...writingTail([]), writing: undefined };
    const b = render(<ConvView {...props(phone)} />);
    expect(b.getByTestId("convview-footer").textContent).toMatch(/^Writing for 2[45] s$/);
    expect(b.queryByTestId("convview-writing")).toBeNull();
  });

  it("the first turn is drawn from the tail alone, before any capture and before any turn", () => {
    fake.bare = true;
    fake.row = { ...working, since_unix: Math.floor(Date.now() / 1000) - 12 };
    fake.tail = { state: "off", result: { ...unavailableTail(null, "not-found"), sessionId: "sid-1" }, receivedAt: Date.now() };
    const { getByTestId, queryByTestId, rerender, getAllByTestId } = render(<ConvView {...props(phone)} />);
    expect(getByTestId("convview-empty").textContent).toBe("The first answer shows here as soon as it is written.");
    expect(getByTestId("convview-footer").textContent).toMatch(/^Writing for 1[23] s$/);
    fake.tail = { ...fake.tail, writing: { secs: 13, blocks: HALF, cut: false } };
    rerender(<ConvView {...props(phone, 401)} />);
    expect(queryByTestId("convview-empty")).toBeNull();
    expect(getByTestId("convview-writing").textContent).toContain("half an answer");
    fake.tail = { state: "ok", result: result([wire(1, "a question", { role: "human" }), wire(2, "half an answer and its end")], { requestedAfter: null }), receivedAt: Date.now() };
    rerender(<ConvView {...props(phone, 402)} />);
    expect(getAllByTestId("convview-turn")).toHaveLength(2);
    expect(queryByTestId("convview-writing")).toBeNull();
    expect(getByTestId("convview-caption").textContent).toBe("Showing the last 2 of 2 turns");
  });
});

describe("Copy conversation with the live tail", () => {
  const copy = async (): Promise<string> => {
    const { getByTestId } = render(<ConvView {...props(false)} />);
    await act(async () => fireEvent.click(getByTestId("convview-copy-all")));
    return writeText.mock.calls.at(-1)![0] as string;
  };

  it("leaves out the turn still being written, and says so", async () => {
    fake.row = working;
    fake.tail = { state: "ok", result: result([wire(3, "closed live answer"), wire(4, "half an ans", { provisional: true })]) };
    const text = await copy();
    expect(text).toContain("closed live answer");
    expect(text).not.toContain("half an ans");
    expect(toastOk).toHaveBeenLastCalledWith("Copied 3 turns. The answer still being written is not in it.");
  });

  it("says when newer turns are missing", async () => {
    fake.row = working;
    fake.tail = { state: "ok", result: result([wire(9, "after the gap")], { gap: true }) };
    expect(await copy()).not.toContain("after the gap");
    expect(toastOk).toHaveBeenLastCalledWith("Copied 2 turns. Newer turns are not in it until the next capture.");
  });
});

describe("scrolling with the live tail", () => {
  const scroller = (c: HTMLElement): HTMLElement => c.querySelector('[data-testid="convview-scroll"]') as HTMLElement;
  async function scrollTo(c: HTMLElement, y: number): Promise<void> {
    const el = scroller(c);
    fireEvent.wheel(el);
    tops.set(el, y);
    fireEvent.scroll(el);
    await settle();
  }

  it("a reader who scrolled up is not moved by a tail update", async () => {
    fake.row = working;
    fake.tail = { state: "ok", result: result([wire(3, "a", { provisional: true })]) };
    const { container, rerender } = render(<ConvView {...props(false)} />);
    await settle();
    await scrollTo(container, 100);
    expect(tops.get(scroller(container))).toBe(100);

    metrics.scrollHeight = 1400;
    fake.tail = { state: "ok", result: result([wire(3, "a bit more of it", { provisional: true })], { asOfUnix: Math.floor(Date.now() / 1000) - 2 }) };
    rerender(<ConvView {...props(false, 401)} />);
    await settle();
    expect(tops.get(scroller(container))).toBe(100);
    expect(container.textContent).toContain("a bit more of it");
  });

  it("a reader at the end follows the growing turn", async () => {
    fake.row = working;
    // The same instant in both answers: it is the text that moves the list, not the clock.
    const asOfUnix = Math.floor(Date.now() / 1000) - 5;
    fake.tail = { state: "ok", result: result([wire(3, "a", { provisional: true })], { asOfUnix }) };
    const { container, rerender } = render(<ConvView {...props(false)} />);
    await settle();
    // at the end: scrollHeight - scrollTop - clientHeight == 0
    await scrollTo(container, 700);

    metrics.scrollHeight = 1200;
    fake.tail = { state: "ok", result: result([wire(3, "a bit more of it", { provisional: true })], { asOfUnix }) };
    rerender(<ConvView {...props(false, 401)} />);
    await settle();
    expect(tops.get(scroller(container))).toBe(1200);
  });

  it("the message being written moves only a reader who is at the end", async () => {
    fake.row = working;
    fake.tail = writingTail([], [{ kind: "text", text: "a" }]);
    const { container, rerender } = render(<ConvView {...props(false)} />);
    await settle();
    await scrollTo(container, 700);
    metrics.scrollHeight = 1200;
    fake.tail = writingTail([], [{ kind: "text", text: "a bit more of it" }]);
    rerender(<ConvView {...props(false, 401)} />);
    await settle();
    expect(tops.get(scroller(container))).toBe(1200);

    await scrollTo(container, 100);
    metrics.scrollHeight = 1500;
    fake.tail = writingTail([], [{ kind: "text", text: "a bit more of it and on" }]);
    rerender(<ConvView {...props(false, 402)} />);
    await settle();
    expect(tops.get(scroller(container))).toBe(100);
    expect(container.textContent).toContain("and on");
  });

  it("a poll that changed nothing does not touch the scroller of a reader at the end", async () => {
    fake.row = working;
    const now = Math.floor(Date.now() / 1000);
    fake.tail = { state: "ok", result: result([wire(3, "a", { provisional: true })], { asOfUnix: now - 5 }) };
    const { container, rerender } = render(<ConvView {...props(false)} />);
    await settle();
    await scrollTo(container, 700);
    // Where a scroll to the end would be seen: it writes the full scroll height.
    tops.set(scroller(container), 700);
    fake.tail = { state: "ok", result: result([wire(3, "a", { provisional: true })], { asOfUnix: now - 2 }) };
    rerender(<ConvView {...props(false)} />);
    await settle();
    expect(tops.get(scroller(container))).toBe(700);
  });
});

it("the turn still being written is not seen: the mark names the one before it, and the turn itself once it is done", async () => {
  window.localStorage.clear();
  const real = Date.now;
  let ahead = 0;
  const clock = vi.spyOn(Date, "now").mockImplementation(() => real() + ahead);
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  __resetLooked();
  let stop = (): void => {};
  const lookAndLeave = async (): Promise<void> => {
    focus.mockReturnValue(true);
    act(() => void window.dispatchEvent(new Event("focus")));
    // The view says what it shows once its list has come to rest.
    await act(() => new Promise<void>((done) => setTimeout(done, 250)));
    ahead += 2_000;
    focus.mockReturnValue(false);
    act(() => void window.dispatchEvent(new Event("blur")));
  };
  try {
    fake.row = working;
    fake.tail = { state: "ok", result: result([wire(3, "closed live answer"), wire(4, "still being written", { provisional: true })]) };
    const { rerender } = render(<ConvView {...props(false)} />);
    act(() => {
      stop = watchLooking("t1", "sid-1", () => false);
    });
    await lookAndLeave();
    expect(readMark("sid-1")?.turn).toBe(id(3));
    fake.tail = { state: "ok", result: result([wire(3, "closed live answer"), wire(4, "written to its end")]) };
    rerender(<ConvView {...props(false)} />);
    await lookAndLeave();
    expect(readMark("sid-1")?.turn).toBe(id(4));
  } finally {
    act(() => stop());
    clock.mockRestore();
    focus.mockRestore();
  }
});
