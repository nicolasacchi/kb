// @vitest-environment jsdom
//
// TERMUI — the peek card through the real host, card, control and store; only
// the joined rows and the screen read are mocked.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { TermRow } from "../../api/terms";
import type { RunState, TermActivity } from "../hub/runState";
import type { HubRow } from "../hub/termHub";

type Reply = { text: string; truncated: boolean };

const m = vi.hoisted(() => ({
  rows: [] as unknown[],
  read: vi.fn<(id: string, signal?: AbortSignal) => Promise<{ text: string; truncated: boolean }>>(),
  prefetch: vi.fn(),
  phone: false,
}));
vi.mock("../hub/useSwitchRows", () => ({ useSwitchRows: () => m.rows }));
vi.mock("../../api/terms", async (orig) => ({
  ...(await orig<typeof import("../../api/terms")>()),
  readTermScreen: m.read,
}));
vi.mock("../prefetchPanel", () => ({ prefetchTerminalPanel: m.prefetch }));
vi.mock("../../hooks/useIsMobile", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useIsMobile")>()),
  usePhonePanel: () => m.phone,
}));

import { mkTerm } from "../hub/switchTestKit";
import { PeekHost, usePeekTrigger } from "./index";
import { __resetPeekControl, cancelPeek, PEEK_DWELL_MS, PEEK_HIDE_MS, requestPeek, type PeekRect } from "./peekControl";
import { __resetPeek, PEEK_TIMEOUT_MS } from "./peekStore";
import { PEEK_REFRESH_MS } from "./TermPeekCard";

function mkRow(
  id: string,
  o: { term?: Partial<TermRow>; run?: RunState; title?: string; activity?: Partial<TermActivity> } = {},
): HubRow {
  const run = o.run ?? "working";
  return {
    term: mkTerm(id, o.term),
    live: null,
    tier: "working",
    label: null,
    pinned: false,
    title: o.title ?? `Terminal ${id}`,
    titleSource: "native",
    project: "kb",
    needsSince: null,
    run,
    activity: {
      run,
      headline: `Editing ${id}.ts`,
      source: "tool",
      since: null,
      tool: null,
      model: null,
      branch: null,
      contextPct: null,
      costUsd: null,
      background: 0,
      exitCode: null,
      ...o.activity,
    },
  };
}

const RECT: PeekRect = { top: 40, left: 0, right: 100, bottom: 80 };

/** Advance the fake clock and let the reads that fell due settle into the card. */
async function wait(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

/** Rest on a trigger for the dwell: the card of `id` is up and its first read has answered. */
async function show(id: string): Promise<void> {
  await act(async () => {
    requestPeek(id, RECT);
    await vi.advanceTimersByTimeAsync(PEEK_DWELL_MS);
  });
  await wait(0);
}

const card = (): HTMLElement | null => screen.queryByTestId("term-peek");
const screenText = (): string | null => screen.queryByTestId("term-peek-screen")?.textContent ?? null;
const readIds = (): string[] => m.read.mock.calls.map((c) => c[0]);

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
  __resetPeek();
  __resetPeekControl();
  m.phone = false;
  m.rows = [mkRow("a"), mkRow("b")];
  m.read.mockReset();
  m.read.mockImplementation(async (id) => ({ text: `$ run ${id}\nline 2 of ${id}\n\n`, truncated: false }));
});
afterEach(() => {
  cleanup();
  __resetPeekControl();
  __resetPeek();
  vi.useRealTimers();
});

describe("PeekHost", () => {
  it("renders nothing and reads nothing until a trigger has been rested on", async () => {
    render(<PeekHost />);
    expect(card()).toBeNull();
    act(() => requestPeek("a", RECT));
    await wait(PEEK_DWELL_MS - 1);
    expect(card()).toBeNull();
    expect(m.read).not.toHaveBeenCalled();
  });

  it("shows the target's title, run badge, headline, facts and screen tail", async () => {
    m.rows = [
      mkRow("a", {
        title: "Fix the login bug",
        run: "needs",
        activity: {
          headline: "Wants to run: npm test",
          source: "request",
          model: "opus-4",
          branch: "fix/login",
          costUsd: 1.5,
          contextPct: 41.6,
        },
      }),
      mkRow("b"),
    ];
    render(<PeekHost />);
    await show("a");

    const el = screen.getByTestId("term-peek");
    expect(el.getAttribute("role")).toBe("tooltip");
    expect(el.getAttribute("data-term")).toBe("a");
    expect(el.parentElement).toBe(document.body);
    expect(el.querySelector(".kb-termpeek__title")?.textContent).toBe("Fix the login bug");
    const badge = within(el).getByTestId("run-badge");
    expect(badge.getAttribute("data-run")).toBe("needs");
    expect(badge.textContent).toContain("needs you");
    expect(within(el).getByTestId("term-peek-headline").textContent).toBe("Wants to run: npm test");
    // One line of text, the cost first; a separator only BETWEEN two facts.
    expect(within(el).getByTestId("term-peek-facts").textContent).toBe(
      "$1.50 \u00b7 claude \u00b7 kb \u00b7 opus-4 \u00b7 fix/login",
    );
    // Context use is its own row: the meter, then the same words, said once to assistive tech.
    const ctx = within(el).getByTestId("term-peek-context");
    expect(ctx.textContent).toBe("Context 42%");
    expect(ctx.textContent).not.toContain("\u00b7");
    expect(within(ctx).getByRole("img", { name: "Context 42%" })).toBeTruthy();
    expect(ctx.querySelector("span")?.getAttribute("aria-hidden")).toBe("true");
    expect(within(el).getByTestId("term-peek-facts").contains(ctx)).toBe(false);
    expect(screenText()).toBe("$ run a\nline 2 of a");
    expect(within(el).getByTestId("term-peek-foot").textContent).toBe("Screen as of just now");
    expect(readIds()).toEqual(["a"]);
  });

  it("leaves out the facts the terminal does not report", async () => {
    render(<PeekHost />);
    await show("b");
    const el = screen.getByTestId("term-peek");
    expect(within(el).getByTestId("term-peek-facts").textContent).toBe("claude \u00b7 kb");
    expect(within(el).queryByTestId("term-peek-context")).toBeNull();
    expect(within(el).queryByRole("img", { name: /Context/ })).toBeNull();
  });

  it("a fact line with gaps has no separator at either end; no facts, no line", async () => {
    m.rows = [
      mkRow("a", { term: { harness: "" }, activity: { branch: "main", contextPct: 0 } }),
      { ...mkRow("b", { term: { harness: "" } }), project: "" },
    ];
    render(<PeekHost />);
    await show("a");
    expect(screen.getByTestId("term-peek-facts").textContent).toBe("kb \u00b7 main");
    expect(screen.getByTestId("term-peek-facts").querySelectorAll("bdi")).toHaveLength(2);
    // A known 0 % is still a reading.
    expect(screen.getByTestId("term-peek-context").textContent).toBe("Context 0%");

    act(() => requestPeek("b", RECT));
    await wait(0);
    expect(screen.getByTestId("term-peek").getAttribute("data-term")).toBe("b");
    expect(screen.queryByTestId("term-peek-facts")).toBeNull();
    expect(screen.queryByTestId("term-peek-context")).toBeNull();
  });

  it("isolates every fact and the title, so right-to-left text cannot reorder the line", async () => {
    const rtlBranch = "rtl/\u05e2\u05d1\u05e8\u05d9\u05ea";
    m.rows = [
      mkRow("a", {
        title: "\u0625\u0635\u0644\u0627\u062d login",
        activity: { model: "opus-4", branch: rtlBranch, costUsd: 0 },
      }),
    ];
    render(<PeekHost />);
    await show("a");
    const el = screen.getByTestId("term-peek");
    expect(el.querySelector(".kb-termpeek__title")?.getAttribute("dir")).toBe("auto");
    const line = within(el).getByTestId("term-peek-facts");
    // Each fact is exactly one <bdi>; the separators are plain text between them, never inside.
    expect([...line.children].map((c) => `${c.tagName.toLowerCase()}:${c.textContent}`)).toEqual([
      "bdi:$0.00",
      "bdi:claude",
      "bdi:kb",
      "bdi:opus-4",
      `bdi:${rtlBranch}`,
    ]);
    expect(line.textContent).toBe(`$0.00 \u00b7 claude \u00b7 kb \u00b7 opus-4 \u00b7 ${rtlBranch}`);
    expect(line.firstChild).toBe(line.firstElementChild);
    expect(line.lastChild).toBe(line.lastElementChild);
  });

  it("is placed to the right of the anchor, 8 px away and top aligned", async () => {
    render(<PeekHost />);
    await show("a");
    const el = screen.getByTestId("term-peek");
    expect(el.style.left).toBe("108px");
    expect(el.style.top).toBe("40px");
  });

  it("below a row with too little room either way, the card goes to the roomier side, capped, off the row", async () => {
    // jsdom has no layout: say the card wants 393 px, whatever cap is on it at the time.
    const height = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetHeight");
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get: () => 393 });
    try {
      render(<PeekHost />);
      // The window is 1024x768; the row leaves 300 px under it and 351 px over it.
      const rowBox: PeekRect = { top: 367, left: 33, right: 991, bottom: 452 };
      await act(async () => {
        requestPeek("a", rowBox, "below");
        await vi.advanceTimersByTimeAsync(PEEK_DWELL_MS);
      });
      await wait(0);
      const el = screen.getByTestId("term-peek");
      expect(el.style.top).toBe("8px");
      expect(el.style.maxHeight).toBe("351px");
      expect(parseFloat(el.style.top) + parseFloat(el.style.maxHeight)).toBeLessThan(rowBox.top);
      // Stable: later renders (refreshes, clock ticks) keep the side and the cap.
      await wait(3 * PEEK_REFRESH_MS);
      expect(el.style.top).toBe("8px");
      expect(el.style.maxHeight).toBe("351px");
    } finally {
      if (height) Object.defineProperty(HTMLElement.prototype, "offsetHeight", height);
    }
  });

  it("renders screen text as text, never as markup", async () => {
    m.read.mockImplementation(async () => ({ text: '<img src=x onerror="alert(1)"> <b>bold</b>', truncated: false }));
    render(<PeekHost />);
    await show("a");
    const pre = screen.getByTestId("term-peek-screen");
    expect(pre.textContent).toBe('<img src=x onerror="alert(1)"> <b>bold</b>');
    expect(pre.children).toHaveLength(0);
  });

  it("renders nothing and reads nothing for an id that is not a terminal", async () => {
    render(<PeekHost />);
    await show("gone");
    expect(card()).toBeNull();
    await wait(3 * PEEK_REFRESH_MS);
    expect(m.read).not.toHaveBeenCalled();
  });

  it("a stale terminal is never read and says it is not answering", async () => {
    m.rows = [mkRow("a", { term: { stale: true }, title: "Lost one" })];
    render(<PeekHost />);
    await show("a");
    const el = screen.getByTestId("term-peek");
    expect(el.textContent).toContain("Lost one");
    expect(within(el).getByTestId("term-peek-foot").textContent).toBe("This terminal is not answering");
    expect(screen.queryByTestId("term-peek-screen")).toBeNull();
    expect(screen.queryByTestId("term-peek-note")).toBeNull();
    await wait(3 * PEEK_REFRESH_MS);
    expect(m.read).not.toHaveBeenCalled();
  });

  it("says it is reading until the first read answers", async () => {
    m.read.mockImplementation(() => new Promise<Reply>(() => undefined));
    render(<PeekHost />);
    await show("a");
    expect(screen.getByTestId("term-peek-note").textContent).toBe("Reading the screen…");
    expect(screen.queryByTestId("term-peek-foot")).toBeNull();
    // The refresh ticks share the one request still in flight.
    await wait(3 * PEEK_REFRESH_MS);
    expect(m.read).toHaveBeenCalledTimes(1);
  });

  it("an empty screen and an unreadable one say so in words", async () => {
    m.read.mockImplementationOnce(async () => ({ text: "\n  \n\n", truncated: false }));
    m.read.mockImplementationOnce(async () => {
      throw new Error("502 Bad Gateway");
    });
    render(<PeekHost />);
    await show("a");
    expect(screen.getByTestId("term-peek-note").textContent).toBe("The screen is empty");
    expect(screen.getByTestId("term-peek-foot").textContent).toBe("Screen as of just now");

    act(() => requestPeek("b", RECT));
    await wait(0);
    expect(screen.getByTestId("term-peek").getAttribute("data-term")).toBe("b");
    expect(screen.getByTestId("term-peek-note").textContent).toBe("Screen unavailable");
    expect(screen.queryByTestId("term-peek-foot")).toBeNull();
    // The next refresh succeeds: the screen replaces the note.
    await wait(PEEK_REFRESH_MS);
    expect(screenText()).toBe("$ run b\nline 2 of b");
    expect(screen.queryByTestId("term-peek-note")).toBeNull();
  });

  it("a failed refresh keeps the last screen and says how old it is", async () => {
    render(<PeekHost />);
    await show("a");
    m.read.mockImplementationOnce(async () => {
      throw new Error("503");
    });
    await wait(PEEK_REFRESH_MS);
    expect(screenText()).toBe("$ run a\nline 2 of a");
    expect(screen.getByTestId("term-peek-foot").textContent).toBe("Screen as of 2s ago. The last read failed");
    await wait(PEEK_REFRESH_MS);
    expect(screen.getByTestId("term-peek-foot").textContent).toBe("Screen as of just now");
  });

  it("refreshes every 2 s while shown and stops reading once hidden", async () => {
    let frame = 0;
    m.read.mockImplementation(async () => ({ text: `frame ${(frame += 1)}`, truncated: false }));
    render(<PeekHost />);
    await show("a");
    expect(screenText()).toBe("frame 1");
    await wait(PEEK_REFRESH_MS - 1);
    expect(m.read).toHaveBeenCalledTimes(1);
    await wait(1);
    expect(screenText()).toBe("frame 2");
    await wait(PEEK_REFRESH_MS);
    expect(screenText()).toBe("frame 3");

    act(() => cancelPeek("a"));
    await wait(PEEK_HIDE_MS);
    expect(card()).toBeNull();
    await wait(5 * PEEK_REFRESH_MS);
    expect(m.read).toHaveBeenCalledTimes(3);
  });

  it("an ended terminal is read once, never refreshed, and its screen is called final", async () => {
    m.rows = [mkRow("a", { run: "ended", term: { pane_dead: true } }), mkRow("b")];
    render(<PeekHost />);
    await show("a");
    expect(screenText()).toBe("$ run a\nline 2 of a");
    expect(screen.getByTestId("term-peek-foot").textContent).toBe("Final screen");
    await wait(5 * PEEK_REFRESH_MS);
    expect(readIds()).toEqual(["a"]);
    expect(screen.getByTestId("term-peek-foot").textContent).toBe("Final screen");
  });

  it("an ended terminal is read afresh on show: a tail cached while it ran is not the final one", async () => {
    render(<PeekHost />);
    await show("a");
    act(() => requestPeek("b", RECT));
    await wait(0);
    // `a` ends while the pointer is on `b`; its last screen differs from the cached tail.
    m.rows = [mkRow("a", { run: "ended", term: { pane_dead: true } }), mkRow("b")];
    let answer: (r: Reply) => void = () => undefined;
    m.read.mockImplementationOnce(
      () =>
        new Promise<Reply>((resolve) => {
          answer = resolve;
        }),
    );
    act(() => requestPeek("a", RECT));
    expect(screenText()).toBe("$ run a\nline 2 of a");
    expect(screen.getByTestId("term-peek-foot").textContent).not.toBe("Final screen");
    expect(readIds()).toEqual(["a", "b", "a"]);
    await act(async () => {
      answer({ text: "[process exited 0]", truncated: false });
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(screenText()).toBe("[process exited 0]");
    expect(screen.getByTestId("term-peek-foot").textContent).toBe("Final screen");
  });

  it("an ended terminal whose one read fails says so and does not retry", async () => {
    m.rows = [mkRow("a", { run: "ended", term: { pane_dead: true } })];
    m.read.mockImplementationOnce(async () => {
      throw new Error("404 Not Found");
    });
    render(<PeekHost />);
    await show("a");
    expect(screen.getByTestId("term-peek-note").textContent).toBe("Screen unavailable");
    expect(screen.queryByTestId("term-peek-foot")).toBeNull();
    await wait(5 * PEEK_REFRESH_MS);
    expect(m.read).toHaveBeenCalledTimes(1);
  });

  it("a read that never answers times out: the card says so and the next refresh reads again", async () => {
    m.read.mockImplementationOnce(() => new Promise<Reply>(() => undefined));
    render(<PeekHost />);
    await show("a");
    expect(screen.getByTestId("term-peek-note").textContent).toBe("Reading the screen…");
    await wait(PEEK_TIMEOUT_MS - 1);
    expect(m.read).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("term-peek-note").textContent).toBe("Reading the screen…");
    // The timeout frees the terminal's request slot; a refresh tick then reads anew and answers.
    await wait(1 + PEEK_REFRESH_MS);
    expect(m.read.mock.calls.length).toBeGreaterThan(1);
    expect(screenText()).toBe("$ run a\nline 2 of a");
    expect(screen.queryByTestId("term-peek-note")).toBeNull();
  });

  it("does not read while the page is hidden, and resumes when it is visible again", async () => {
    render(<PeekHost />);
    await show("a");
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    try {
      await wait(3 * PEEK_REFRESH_MS);
      expect(m.read).toHaveBeenCalledTimes(1);
    } finally {
      delete (document as unknown as Record<string, unknown>).hidden;
    }
    await wait(PEEK_REFRESH_MS);
    expect(m.read).toHaveBeenCalledTimes(2);
  });

  it("moving to another terminal swaps the one card and the one refresh timer", async () => {
    render(<PeekHost />);
    await show("a");
    act(() => requestPeek("b", RECT));
    await wait(0);
    expect(screen.getAllByTestId("term-peek")).toHaveLength(1);
    expect(screen.getByTestId("term-peek").getAttribute("data-term")).toBe("b");
    expect(screenText()).toBe("$ run b\nline 2 of b");
    expect(readIds()).toEqual(["a", "b"]);

    // Back on `a` straight away: its tail is fresh, so it shows without a read.
    act(() => requestPeek("a", RECT));
    expect(screenText()).toBe("$ run a\nline 2 of a");
    await wait(0);
    expect(readIds()).toEqual(["a", "b"]);
    // Only the showing terminal is refreshed.
    await wait(2 * PEEK_REFRESH_MS);
    expect(readIds()).toEqual(["a", "b", "a", "a"]);
  });

  it("Escape hides the card and ends its reads; another key does not", async () => {
    render(<PeekHost />);
    await show("a");
    fireEvent.keyDown(document.body, { key: "a" });
    expect(card()).not.toBeNull();
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(card()).toBeNull();
    // Still resting on the same trigger: it does not come back.
    act(() => requestPeek("a", RECT));
    await wait(5 * PEEK_REFRESH_MS);
    expect(card()).toBeNull();
    expect(m.read).toHaveBeenCalledTimes(1);
  });

  it("a press anywhere puts the card away", async () => {
    render(<PeekHost />);
    await show("a");
    fireEvent.pointerDown(document.body);
    expect(card()).toBeNull();
  });
});

function Trigger({ id, disabled }: { id: string | null; disabled?: boolean }) {
  const peek = usePeekTrigger(id, { disabled });
  return (
    <button type="button" data-testid="trigger" {...peek}>
      row
    </button>
  );
}

function mountTrigger(id: string | null, disabled = false) {
  const tree = (i: string | null, d: boolean) => (
    <>
      <Trigger id={i} disabled={d} />
      <PeekHost />
    </>
  );
  const r = render(tree(id, disabled));
  return { rerender: (i: string | null, d = false) => r.rerender(tree(i, d)), unmount: r.unmount };
}

describe("the card and scrolling", () => {
  function mountInScroller() {
    return render(
      <>
        <div data-testid="scroller">
          <div>
            <Trigger id="a" />
          </div>
        </div>
        <div data-testid="elsewhere" />
        <PeekHost />
      </>,
    );
  }
  async function rest(): Promise<void> {
    fireEvent.pointerEnter(screen.getByTestId("trigger"), { pointerType: "mouse" });
    await wait(PEEK_DWELL_MS);
  }

  it("a scroll of a scroller the trigger sits in hides the card at once", async () => {
    mountInScroller();
    await rest();
    expect(card()).not.toBeNull();
    fireEvent.scroll(screen.getByTestId("scroller"));
    expect(card()).toBeNull();
    // It ends the reads too, like any other hide.
    const reads = m.read.mock.calls.length;
    await wait(3 * PEEK_REFRESH_MS);
    expect(m.read).toHaveBeenCalledTimes(reads);
  });

  it("a scroll of the page hides the card at once", async () => {
    mountInScroller();
    await rest();
    fireEvent.scroll(document);
    expect(card()).toBeNull();
  });

  it("a scroll that cannot move the trigger leaves the card: another scroller, the card's own screen", async () => {
    mountInScroller();
    await rest();
    fireEvent.scroll(screen.getByTestId("elsewhere"));
    fireEvent.scroll(screen.getByTestId("term-peek-screen"));
    fireEvent.scroll(screen.getByTestId("term-peek"));
    expect(card()).not.toBeNull();
  });

  it("after a scroll hid it, the same trigger shows its card again, after a full dwell", async () => {
    mountInScroller();
    await rest();
    fireEvent.scroll(screen.getByTestId("scroller"));
    const btn = screen.getByTestId("trigger");
    fireEvent.pointerLeave(btn, { pointerType: "mouse" });
    fireEvent.pointerEnter(btn, { pointerType: "mouse" });
    await wait(PEEK_DWELL_MS - 1);
    expect(card()).toBeNull();
    await wait(1);
    expect(card()).not.toBeNull();
  });

  it("a card asked for without a trigger element is hidden by any scroll outside the card", async () => {
    render(
      <>
        <div data-testid="elsewhere" />
        <PeekHost />
      </>,
    );
    await show("a");
    fireEvent.scroll(screen.getByTestId("term-peek-screen"));
    expect(card()).not.toBeNull();
    fireEvent.scroll(screen.getByTestId("elsewhere"));
    expect(card()).toBeNull();
  });

  it("the card is anchored to where the trigger is when it appears, not where the pointer met it", async () => {
    mountInScroller();
    const btn = screen.getByTestId("trigger");
    let top = 400;
    btn.getBoundingClientRect = () => ({ top, left: 0, right: 100, bottom: top + 40 }) as DOMRect;
    fireEvent.pointerEnter(btn, { pointerType: "mouse" });
    // The page scrolls during the dwell (Tab brings a row into view the same way).
    top = 60;
    await wait(PEEK_DWELL_MS);
    const el = screen.getByTestId("term-peek");
    expect(el.style.left).toBe("108px");
    expect(el.style.top).toBe("60px");
  });

  it("listens for scroll only while a card shows: nothing is left after a hide or an unmount", async () => {
    const add = vi.spyOn(window, "addEventListener");
    const remove = vi.spyOn(window, "removeEventListener");
    const scrolls = (spy: { mock: { calls: unknown[][] } }): unknown[][] =>
      spy.mock.calls.filter((c) => c[0] === "scroll");
    try {
      const r = render(<PeekHost />);
      expect(scrolls(add)).toHaveLength(0);
      await show("a");
      expect(scrolls(add)).toHaveLength(1);
      expect(scrolls(add)[0]?.[2]).toMatchObject({ capture: true, passive: true });
      expect(scrolls(remove)).toHaveLength(0);

      act(() => cancelPeek("a"));
      await wait(PEEK_HIDE_MS);
      expect(card()).toBeNull();
      expect(scrolls(remove).map((c) => c[1])).toEqual(scrolls(add).map((c) => c[1]));
      expect(scrolls(remove).every((c) => (c[2] as AddEventListenerOptions).capture === true)).toBe(true);

      await show("b");
      expect(scrolls(add)).toHaveLength(2);
      r.unmount();
      expect(scrolls(remove).map((c) => c[1])).toEqual(scrolls(add).map((c) => c[1]));
    } finally {
      add.mockRestore();
      remove.mockRestore();
    }
  });
});

function stubNoHover(): void {
  window.matchMedia = ((q: string) => ({
    matches: q === "(hover: none)",
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
}

describe("usePeekTrigger", () => {
  it("a mouse resting on the trigger shows the card after the dwell; leaving hides it", async () => {
    mountTrigger("a");
    const btn = screen.getByTestId("trigger");
    fireEvent.pointerEnter(btn, { pointerType: "mouse" });
    await wait(PEEK_DWELL_MS - 1);
    expect(card()).toBeNull();
    await wait(1);
    expect(screen.getByTestId("term-peek").getAttribute("data-term")).toBe("a");
    expect(m.prefetch).toHaveBeenCalled();

    fireEvent.pointerLeave(btn, { pointerType: "mouse" });
    await wait(PEEK_HIDE_MS - 1);
    expect(card()).not.toBeNull();
    await wait(1);
    expect(card()).toBeNull();
  });

  it("a touch never opens a card", async () => {
    mountTrigger("a");
    fireEvent.pointerEnter(screen.getByTestId("trigger"), { pointerType: "touch" });
    await wait(2 * PEEK_DWELL_MS);
    expect(card()).toBeNull();
    expect(m.prefetch).not.toHaveBeenCalled();
  });

  it("keyboard focus opens the card, focus from a click does not, blur hides it", async () => {
    mountTrigger("a");
    const btn = screen.getByTestId("trigger");
    let keyboard = false;
    btn.matches = ((sel: string) => sel === ":focus-visible" && keyboard) as typeof btn.matches;

    fireEvent.focus(btn);
    await wait(2 * PEEK_DWELL_MS);
    expect(card()).toBeNull();

    fireEvent.blur(btn);
    keyboard = true;
    fireEvent.focus(btn);
    await wait(PEEK_DWELL_MS);
    expect(card()).not.toBeNull();
    fireEvent.blur(btn);
    await wait(PEEK_HIDE_MS);
    expect(card()).toBeNull();
  });

  it("is inert without a terminal, when disabled, on the phone layout and on a device without hover", async () => {
    const t = mountTrigger(null);
    const hover = async (): Promise<void> => {
      fireEvent.pointerEnter(screen.getByTestId("trigger"), { pointerType: "mouse" });
      await wait(2 * PEEK_DWELL_MS);
      fireEvent.pointerLeave(screen.getByTestId("trigger"), { pointerType: "mouse" });
    };
    await hover();
    expect(card()).toBeNull();

    t.rerender("a", true);
    await hover();
    expect(card()).toBeNull();

    m.phone = true;
    t.rerender("a");
    await hover();
    expect(card()).toBeNull();

    m.phone = false;
    stubNoHover();
    try {
      t.rerender("a");
      await hover();
      expect(card()).toBeNull();
    } finally {
      delete (window as unknown as Record<string, unknown>).matchMedia;
    }
    expect(m.read).not.toHaveBeenCalled();
    expect(m.prefetch).not.toHaveBeenCalled();
  });

  it("a trigger that is disabled or unmounted under the pointer takes its card with it", async () => {
    const t = mountTrigger("a");
    fireEvent.pointerEnter(screen.getByTestId("trigger"), { pointerType: "mouse" });
    await wait(PEEK_DWELL_MS);
    expect(card()).not.toBeNull();
    t.rerender("a", true);
    await wait(PEEK_HIDE_MS);
    expect(card()).toBeNull();

    t.rerender("a");
    fireEvent.pointerLeave(screen.getByTestId("trigger"), { pointerType: "mouse" });
    fireEvent.pointerEnter(screen.getByTestId("trigger"), { pointerType: "mouse" });
    await wait(PEEK_DWELL_MS);
    expect(card()).not.toBeNull();
    const reads = m.read.mock.calls.length;
    t.unmount();
    await wait(5 * PEEK_REFRESH_MS);
    expect(m.read).toHaveBeenCalledTimes(reads);
  });
});
