// @vitest-environment jsdom
//
// TERMUI — the peek card through the real host, card, control and store; only
// the joined rows and the screen read are mocked.
import { NO_GROUP } from "../groups/groupPlace";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render as rtlRender, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement, ReactNode } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import type { RunState, TermActivity } from "../hub/runState";
import type { HubRow, WholeTermRow } from "../hub/termHub";

type Reply = { text: string; truncated: boolean };

const m = vi.hoisted(() => ({
  rows: [] as unknown[],
  read: vi.fn<(id: string, signal?: AbortSignal) => Promise<{ text: string; truncated: boolean; prompt?: { lines: string[]; token: string } }>>(),
  prefetch: vi.fn(),
  prepare: vi.fn(),
  phone: false,
}));
vi.mock("../hub/useSwitchRows", () => ({ useSwitchRows: () => m.rows }));
vi.mock("../../api/terms", async (orig) => ({
  ...(await orig<typeof import("../../api/terms")>()),
  readTermScreen: m.read,
}));
vi.mock("../enginePool", () => ({ prepareTerminal: m.prepare }));
vi.mock("../prefetchPanel", () => ({ prefetchTerminalPanel: m.prefetch }));
vi.mock("../../hooks/useIsMobile", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useIsMobile")>()),
  usePhonePanel: () => m.phone,
}));

import { LiveTerminal } from "../focusTestKit";
import { endedOf } from "../pause/pauseTestKit";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { SETTLE_MS } from "../pressGuards";
import { PeekHost, usePeekTrigger } from "./index";
import {
  __resetPeekControl,
  cancelPeek,
  PEEK_DWELL_MS,
  PEEK_HIDE_MS,
  PEEK_SWAP_MS,
  peekTarget,
  requestPeek,
  type PeekRect,
} from "./peekControl";
import { __resetPeek, PEEK_TIMEOUT_MS } from "./peekStore";
import { PEEK_CARD_ID, PEEK_REFRESH_MS } from "./TermPeekCard";

function Where() {
  const l = useLocation();
  return <output data-testid="where">{l.pathname + l.search}</output>;
}
let client: QueryClient;
/** The host lives inside the app's router (a click on the card navigates) and its query client. */
function Shell({ children }: { children: ReactNode }) {
  return (
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={["/terminals"]}>
        {children}
        <Where />
      </MemoryRouter>
    </QueryClientProvider>
  );
}
const render = (ui: ReactElement) => rtlRender(ui, { wrapper: Shell });

function mkRow(
  id: string,
  o: { term?: Partial<WholeTermRow>; run?: RunState; title?: string; activity?: Partial<TermActivity> } = {},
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
    ...NO_GROUP,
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
  client = new QueryClient();
  __resetPeek();
  __resetPeekControl();
  m.phone = false;
  m.rows = [mkRow("a"), mkRow("b")];
  m.prepare.mockClear();
  m.read.mockReset();
  m.read.mockImplementation(async (id) => ({ text: `$ run ${id}\nline 2 of ${id}\n\n`, truncated: false }));
});
afterEach(() => {
  cleanup();
  __resetPeekControl();
  __resetPeek();
  vi.useRealTimers();
});

describe("what the terminal uses of the machine", () => {
  const MB = 1024 ** 2;
  const memory = {
    load: {
      cpu_avg10: 1,
      io_avg10: 50,
      cpu_busy: false,
      io_busy: true,
      terms: [
        { id: "a", cpu_cores: 1.84, read_bps: 45 * MB, write_bps: 0, io_full_avg10: 60 },
        { id: "b", cpu_cores: 0, read_bps: 0, write_bps: 0, io_full_avg10: 60 },
      ],
      others: [],
    },
  };

  it("is on the card from what the strip has read, and gone when that is old", async () => {
    const fetched = vi.fn();
    vi.stubGlobal("fetch", fetched);
    try {
      client.setQueryData(["term", "memory"], memory);
      render(<PeekHost />);
      await show("a");
      expect(screen.getByTestId("term-peek-load").textContent).toBe("1.8 cores · reads 45 MB/s");
      act(() => requestPeek("b", RECT));
      await wait(PEEK_SWAP_MS);
      expect(screen.getByTestId("term-peek-load").textContent).toBe("waits for the disk");
      await wait(90_000);
      expect(card()).not.toBeNull();
      expect(screen.queryByTestId("term-peek-load")).toBeNull();
      expect(fetched).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("is not on the card of a terminal that has ended", async () => {
    client.setQueryData(["term", "memory"], memory);
    m.rows = [mkRow("a", { run: "ended" })];
    render(<PeekHost />);
    await show("a");
    expect(card()).not.toBeNull();
    expect(screen.queryByTestId("term-peek-load")).toBeNull();
  });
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
    await wait(PEEK_SWAP_MS);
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
    expect(within(el).getByTestId("term-peek-foot").textContent).toBe("Its screen cannot be read");
    expect(screen.queryByTestId("term-peek-screen")).toBeNull();
    expect(screen.queryByTestId("term-peek-note")).toBeNull();
    await wait(3 * PEEK_REFRESH_MS);
    expect(m.read).not.toHaveBeenCalled();
  });

  it("a paused terminal is stale on the wire: its screen is not read, and the foot says it is not kept", async () => {
    m.rows = [mkRow("p1", { term: { stale: true, ended: endedOf({ reason: "paused_manual" }) }, run: "ended" })];
    render(<PeekHost />);
    await show("p1");
    const el = screen.getByTestId("term-peek");
    expect(within(el).getByTestId("term-peek-foot").textContent).toBe("Its screen is not kept");
    await wait(3 * PEEK_REFRESH_MS);
    expect(m.read).not.toHaveBeenCalled();
  });

  it("a stale terminal's card says it is not answering once, and shows no empty fact", async () => {
    const notAnswering = (el: HTMLElement): number => (el.textContent ?? "").match(/not answering/gi)?.length ?? 0;
    // A terminal nobody saw answering: no harness, filed under the "Not answering" heading.
    const unknown: HubRow = {
      ...mkRow("nv1", {
        term: { stale: true, harness: "", cwd: "" },
        run: "ended",
        title: "nv1",
        activity: { headline: "Nothing else is known about this terminal" },
      }),
      project: "Not answering",
    };
    // One whose project and harness are remembered.
    const known = mkRow("st1", {
      term: { stale: true },
      run: "ended",
      title: "Importer",
      activity: { headline: "Not answering" },
    });
    m.rows = [unknown, known];
    render(<PeekHost />);
    await show("nv1");
    let el = screen.getByTestId("term-peek");
    const facts = within(el).getByTestId("term-peek-facts");
    expect(facts.textContent).toBe("Not answering");
    expect(facts.querySelectorAll("bdi")).toHaveLength(1);
    expect(notAnswering(el)).toBe(1);

    await act(async () => {
      cancelPeek();
      await vi.advanceTimersByTimeAsync(PEEK_HIDE_MS);
    });
    await show("st1");
    el = screen.getByTestId("term-peek");
    expect(within(el).getByTestId("term-peek-facts").textContent).toBe("claude \u00b7 kb");
    expect(notAnswering(el)).toBe(1);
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
    await wait(PEEK_SWAP_MS);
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
    await wait(PEEK_SWAP_MS);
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
    await wait(PEEK_SWAP_MS);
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
    await wait(PEEK_SWAP_MS);
    expect(screen.getAllByTestId("term-peek")).toHaveLength(1);
    expect(screen.getByTestId("term-peek").getAttribute("data-term")).toBe("b");
    expect(screenText()).toBe("$ run b\nline 2 of b");
    expect(readIds()).toEqual(["a", "b"]);

    // Back on `a` straight away: its tail is fresh, so it shows without a read.
    act(() => requestPeek("a", RECT));
    await wait(PEEK_SWAP_MS);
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

  it("a press anywhere but on the card puts the card away", async () => {
    render(<PeekHost />);
    await show("a");
    fireEvent.pointerDown(screen.getByTestId("term-peek-screen"));
    expect(card()).not.toBeNull();
    fireEvent.pointerDown(document.body);
    expect(card()).toBeNull();
  });

  it("a click on the card opens that terminal and puts the card away", async () => {
    render(<PeekHost />);
    await show("a");
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
    const inside = screen.getByTestId("term-peek-screen");
    // Looking at a terminal prepares nothing; opening it does.
    expect(m.prepare).not.toHaveBeenCalled();
    fireEvent.pointerDown(inside);
    fireEvent.click(inside);
    expect(m.prepare.mock.calls).toEqual([["a"]]);
    expect(screen.getByTestId("where").textContent).toBe("/terminals/a");
    expect(card()).toBeNull();
    // Not a dismissal: resting on a trigger again shows a card as usual.
    await show("b");
    expect(card()?.getAttribute("data-term")).toBe("b");
    // It was a press: the terminal gets the keyboard.
    render(<LiveTerminal id="a" />);
    expect(document.activeElement).toBe(screen.getByTestId("input-a"));
  });

  it("the card never takes the focus: it holds nothing focusable and a press on it moves no focus", async () => {
    render(<PeekHost />);
    await show("a");
    const el = screen.getByTestId("term-peek");
    expect(el.hasAttribute("tabindex")).toBe(false);
    expect(el.querySelector("a, button, input, select, textarea, [tabindex]")).toBeNull();
    // fireEvent answers false when the default (focus, selection) was prevented.
    expect(fireEvent.mouseDown(within(el).getByTestId("term-peek-screen"))).toBe(false);
  });
});

describe("the card of a terminal that asks", () => {
  const posts: string[] = [];
  beforeEach(() => {
    posts.length = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (init?.method === "POST") posts.push(url);
        const off = url.startsWith("/api/dispatch");
        return { ok: !off, status: off ? 404 : 200, statusText: "", json: async () => ({}) } as unknown as Response;
      }),
    );
    m.read.mockImplementation(async () => ({
      text: "done\n Proceed?\n \u276f 1. Yes\n",
      truncated: false,
      prompt: { lines: [" Proceed?", " \u276f 1. Yes"], token: "ab12" },
    }));
    m.rows = [
      {
        ...mkRow("a", { run: "needs" }),
        live: mkLive("s-a", { term: "a", blocked: true, blocked_since_unix: 100, request: { kind: "permission", tool: "Bash", summary: "cargo test" } }),
      },
      mkRow("b"),
    ];
  });
  afterEach(() => vi.unstubAllGlobals());

  it("has its answers for the pointer, under the prompt they answer: a press answers that terminal and neither opens it nor takes the focus", async () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <PeekHost />
      </QueryClientProvider>,
    );
    await show("a");
    // Whether Dispatch holds it, then the screen.
    await wait(20);
    await wait(20);
    const el = screen.getByTestId("term-peek");
    // A tooltip holds no control: it is a group while it has some.
    expect(el.getAttribute("role")).toBe("group");
    expect(el.getAttribute("aria-label")).toBe("Preview of Terminal a");
    await wait(SETTLE_MS);
    const one = within(el).getByRole("button", { name: "Allow once, Terminal a" });
    expect(one.getAttribute("aria-disabled")).toBe("false");
    // The screen is there once: the prompt, whole.
    expect(within(el).getByTestId("answer-screen").textContent).toBe(" Proceed?\n \u276f 1. Yes");
    expect(within(el).queryByTestId("term-peek-screen")).toBeNull();
    for (const b of within(el).getAllByRole("button")) expect(b.tabIndex).toBe(-1);
    expect(fireEvent.mouseDown(one)).toBe(false);
    fireEvent.pointerDown(one);
    fireEvent.click(one);
    await wait(20);
    expect(posts).toEqual(["/api/terms/a/keys"]);
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
    expect(card()).not.toBeNull();

    act(() => requestPeek("b", RECT));
    await wait(PEEK_SWAP_MS);
    expect(screen.getByTestId("term-peek").getAttribute("role")).toBe("tooltip");
    expect(within(screen.getByTestId("term-peek")).queryAllByRole("button")).toEqual([]);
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
  // Animation frames by hand: a test sees how many were asked for and runs them when it wants.
  let frames = new Map<number, FrameRequestCallback>();
  let nextFrame = 1;
  beforeEach(() => {
    frames = new Map();
    nextFrame = 1;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback): number => {
      frames.set(nextFrame, cb);
      nextFrame += 1;
      return nextFrame - 1;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number): void => {
      frames.delete(id);
    });
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });
  const runFrames = (): void =>
    act(() => {
      const due = [...frames.values()];
      frames.clear();
      for (const cb of due) cb(0);
    });

  function Row({ id }: { id: string }) {
    const peek = usePeekTrigger(id);
    return (
      <button type="button" data-testid={`row-${id}`} {...peek}>
        row
      </button>
    );
  }
  function mountList() {
    const r = render(
      <>
        <div data-testid="scroller">
          <Row id="a" />
          <Row id="b" />
        </div>
        <div data-testid="elsewhere" />
        <PeekHost />
      </>,
    );
    // The list's own visible box, inside the 1024x768 window.
    screen.getByTestId("scroller").getBoundingClientRect = () => ({ top: 0, left: 0, right: 300, bottom: 600 }) as DOMRect;
    return r;
  }
  /** jsdom has no layout, hover or focus ring: the test moves a row's box and says what holds it. */
  interface Rig {
    el: HTMLElement;
    top: number;
    hover: boolean;
    focus: boolean;
    boxReads: number;
  }
  function rig(id: string, top: number): Rig {
    const el = screen.getByTestId(`row-${id}`);
    const s: Rig = { el, top, hover: false, focus: false, boxReads: 0 };
    el.getBoundingClientRect = () => {
      s.boxReads += 1;
      return { top: s.top, left: 0, right: 100, bottom: s.top + 40 } as DOMRect;
    };
    el.matches = ((sel: string) =>
      (s.hover && sel.includes(":hover")) || (s.focus && sel.includes(":focus-visible"))) as typeof el.matches;
    return s;
  }
  async function hover(r: Rig): Promise<void> {
    r.hover = true;
    fireEvent.pointerEnter(r.el, { pointerType: "mouse" });
    await wait(PEEK_DWELL_MS);
  }
  async function focus(r: Rig): Promise<void> {
    r.focus = true;
    fireEvent.focus(r.el);
    await wait(PEEK_DWELL_MS);
  }
  const shownTerm = (): string | null => card()?.getAttribute("data-term") ?? null;
  const cardTop = (): string | null => card()?.style.top ?? null;

  it("a focus move that scrolls the list keeps the card of the newly focused row", async () => {
    mountList();
    const a = rig("a", 100);
    const b = rig("b", 700);
    await focus(a);
    expect(shownTerm()).toBe("a");

    // Arrow down: the browser scrolls `b` into view, focus lands on it, and the
    // scroll event of that same move arrives afterwards.
    a.focus = false;
    fireEvent.blur(a.el);
    a.top = -300;
    b.top = 300;
    b.focus = true;
    fireEvent.focus(b.el);
    await wait(PEEK_SWAP_MS);
    expect(shownTerm()).toBe("b");
    fireEvent.scroll(screen.getByTestId("scroller"));
    runFrames();
    expect(shownTerm()).toBe("b");
    expect(cardTop()).toBe("300px");
    await wait(2 * PEEK_REFRESH_MS);
    expect(shownTerm()).toBe("b");
  });

  it("when the scroll moves the focused row after its card appeared, the card is placed at the row's new box", async () => {
    mountList();
    const b = rig("b", 520);
    await focus(b);
    expect(cardTop()).toBe("520px");
    b.top = 300;
    fireEvent.scroll(screen.getByTestId("scroller"));
    // Nothing is read or moved in the scroll handler itself.
    expect(cardTop()).toBe("520px");
    runFrames();
    expect(shownTerm()).toBe("b");
    expect(cardTop()).toBe("300px");
    expect(card()?.style.left).toBe("108px");
    // The new box is the anchor now: the same scroll position again changes nothing.
    fireEvent.scroll(screen.getByTestId("scroller"));
    runFrames();
    expect(cardTop()).toBe("300px");
  });

  it("a hovered row that moves and stays under the pointer takes its card along (a page scroll too)", async () => {
    mountList();
    const a = rig("a", 100);
    await hover(a);
    a.top = 60;
    fireEvent.scroll(document);
    runFrames();
    expect(shownTerm()).toBe("a");
    expect(cardTop()).toBe("60px");
  });

  it("a wheel scroll that takes the row from under the pointer hides the card; resting on it again brings it back", async () => {
    mountList();
    const a = rig("a", 100);
    await hover(a);
    expect(shownTerm()).toBe("a");
    // The list scrolls; the pointer is now over something else.
    a.top = 40;
    a.hover = false;
    fireEvent.scroll(screen.getByTestId("scroller"));
    runFrames();
    expect(card()).toBeNull();
    // It ends the reads too, like any other hide.
    const reads = m.read.mock.calls.length;
    await wait(3 * PEEK_REFRESH_MS);
    expect(m.read).toHaveBeenCalledTimes(reads);

    // Not suppressed, and not instant either: a full dwell.
    fireEvent.pointerLeave(a.el, { pointerType: "mouse" });
    a.hover = true;
    fireEvent.pointerEnter(a.el, { pointerType: "mouse" });
    await wait(PEEK_DWELL_MS - 1);
    expect(card()).toBeNull();
    await wait(1);
    expect(shownTerm()).toBe("a");
    expect(cardTop()).toBe("40px");
  });

  it("a focused row scrolled out of sight loses its card: out of the window, or out of its list", async () => {
    mountList();
    const a = rig("a", 100);
    await focus(a);
    a.top = -200;
    fireEvent.scroll(document);
    runFrames();
    expect(card()).toBeNull();

    fireEvent.blur(a.el);
    a.top = 100;
    await focus(a);
    expect(shownTerm()).toBe("a");
    // Still inside the window (768 high), but below the list's own box (600 high).
    a.top = 650;
    fireEvent.scroll(screen.getByTestId("scroller"));
    runFrames();
    expect(card()).toBeNull();
  });

  it("a sub-pixel shift of the trigger is not a move", async () => {
    mountList();
    const a = rig("a", 100);
    await hover(a);
    a.hover = false;
    a.top = 100.6;
    fireEvent.scroll(screen.getByTestId("scroller"));
    runFrames();
    expect(shownTerm()).toBe("a");
    expect(cardTop()).toBe("100px");
  });

  it("many scroll events cost one frame and one read of the trigger's box, none in the handler", async () => {
    mountList();
    const a = rig("a", 100);
    await hover(a);
    a.boxReads = 0;
    a.top = 90;
    for (let i = 0; i < 5; i += 1) fireEvent.scroll(screen.getByTestId("scroller"));
    expect(a.boxReads).toBe(0);
    expect(frames.size).toBe(1);
    runFrames();
    expect(a.boxReads).toBe(1);
    expect(frames.size).toBe(0);
    // The next scroll asks for a frame again.
    fireEvent.scroll(screen.getByTestId("scroller"));
    expect(frames.size).toBe(1);
  });

  it("a scroll that cannot move the trigger asks for nothing: another scroller, the card's own screen", async () => {
    mountList();
    const a = rig("a", 100);
    await hover(a);
    a.boxReads = 0;
    fireEvent.scroll(screen.getByTestId("elsewhere"));
    fireEvent.scroll(screen.getByTestId("term-peek-screen"));
    fireEvent.scroll(screen.getByTestId("term-peek"));
    expect(frames.size).toBe(0);
    expect(a.boxReads).toBe(0);
    expect(shownTerm()).toBe("a");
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
    expect(frames.size).toBe(0);
  });

  it("the card is anchored to where the trigger is when it appears, not where the pointer met it", async () => {
    mountList();
    const a = rig("a", 400);
    a.hover = true;
    fireEvent.pointerEnter(a.el, { pointerType: "mouse" });
    // The page scrolls during the dwell (Tab brings a row into view the same way).
    a.top = 60;
    await wait(PEEK_DWELL_MS);
    expect(card()?.style.left).toBe("108px");
    expect(cardTop()).toBe("60px");
  });

  it("no scroll listener and no pending frame is left after a hide or an unmount", async () => {
    const add = vi.spyOn(window, "addEventListener");
    const remove = vi.spyOn(window, "removeEventListener");
    const scrolls = (spy: { mock: { calls: unknown[][] } }): unknown[][] =>
      spy.mock.calls.filter((c) => c[0] === "scroll");
    try {
      const r = mountList();
      const a = rig("a", 100);
      const b = rig("b", 200);
      expect(scrolls(add)).toHaveLength(0);
      await hover(a);
      expect(scrolls(add)).toHaveLength(1);
      expect(scrolls(add)[0]?.[2]).toMatchObject({ capture: true, passive: true });
      expect(scrolls(remove)).toHaveLength(0);

      // A frame is pending when the card is put away: it must not outlive the card.
      a.top = 90;
      fireEvent.scroll(screen.getByTestId("scroller"));
      expect(frames.size).toBe(1);
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(card()).toBeNull();
      expect(frames.size).toBe(0);
      expect(scrolls(remove).map((c) => c[1])).toEqual(scrolls(add).map((c) => c[1]));
      expect(scrolls(remove).every((c) => (c[2] as AddEventListenerOptions).capture === true)).toBe(true);

      a.hover = false;
      fireEvent.pointerLeave(a.el, { pointerType: "mouse" });
      await hover(b);
      expect(shownTerm()).toBe("b");
      expect(scrolls(add)).toHaveLength(2);
      b.top = 190;
      fireEvent.scroll(screen.getByTestId("scroller"));
      expect(frames.size).toBe(1);
      r.unmount();
      expect(frames.size).toBe(0);
      expect(scrolls(remove).map((c) => c[1])).toEqual(scrolls(add).map((c) => c[1]));
    } finally {
      add.mockRestore();
      remove.mockRestore();
    }
  });
});

describe("a hoverable card its trigger refers to", () => {
  function Row({ id }: { id: string }) {
    const peek = usePeekTrigger(id);
    return (
      <button type="button" data-testid={`row-${id}`} {...peek}>
        row
      </button>
    );
  }
  function mountRows() {
    render(
      <>
        <Row id="a" />
        <Row id="b" />
        <Row id="gone" />
        <PeekHost />
      </>,
    );
    return { a: screen.getByTestId("row-a"), b: screen.getByTestId("row-b"), gone: screen.getByTestId("row-gone") };
  }
  const enter = (el: HTMLElement): boolean => fireEvent.pointerEnter(el, { pointerType: "mouse" });
  const leave = (el: HTMLElement): boolean => fireEvent.pointerLeave(el, { pointerType: "mouse" });

  it("while the card shows, its trigger names it with aria-details; no other trigger does, and not afterwards", async () => {
    const { a, b } = mountRows();
    expect(a.hasAttribute("aria-details")).toBe(false);
    enter(a);
    await wait(PEEK_DWELL_MS - 1);
    expect(a.hasAttribute("aria-details")).toBe(false);
    await wait(1);
    const el = screen.getByTestId("term-peek");
    expect(el.id).toBe(PEEK_CARD_ID);
    expect(el.getAttribute("role")).toBe("tooltip");
    expect(a.getAttribute("aria-details")).toBe(el.id);
    expect(document.getElementById(a.getAttribute("aria-details") ?? "")).toBe(el);
    expect(b.hasAttribute("aria-details")).toBe(false);

    // The card moves to `b`: the reference moves with it.
    leave(a);
    enter(b);
    await wait(PEEK_SWAP_MS);
    expect(card()?.getAttribute("data-term")).toBe("b");
    expect(a.hasAttribute("aria-details")).toBe(false);
    expect(b.getAttribute("aria-details")).toBe(PEEK_CARD_ID);
    expect(document.querySelectorAll(`#${PEEK_CARD_ID}`)).toHaveLength(1);

    leave(b);
    await wait(PEEK_HIDE_MS);
    expect(card()).toBeNull();
    expect(b.hasAttribute("aria-details")).toBe(false);
  });

  it("a dismissed card and a trigger with no card leave no dangling reference", async () => {
    const { a, gone } = mountRows();
    enter(a);
    await wait(PEEK_DWELL_MS);
    expect(a.getAttribute("aria-details")).toBe(PEEK_CARD_ID);
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(a.hasAttribute("aria-details")).toBe(false);
    leave(a);
    // No terminal row for this id: no card, so nothing to point at.
    enter(gone);
    await wait(PEEK_DWELL_MS);
    expect(card()).toBeNull();
    expect(gone.hasAttribute("aria-details")).toBe(false);
  });

  it("the pointer can move from the trigger onto the card and rest there; leaving both hides it", async () => {
    const { a } = mountRows();
    enter(a);
    await wait(PEEK_DWELL_MS);
    leave(a);
    // Crossing the gap takes a moment: the card is still there to land on.
    await wait(PEEK_HIDE_MS - 1);
    const el = screen.getByTestId("term-peek");
    enter(el);
    const reads = m.read.mock.calls.length;
    await wait(2 * PEEK_REFRESH_MS);
    expect(card()).toBe(el);
    // It is still the live card: the screen keeps refreshing, the reference stays.
    expect(m.read.mock.calls.length).toBeGreaterThan(reads);
    expect(a.getAttribute("aria-details")).toBe(PEEK_CARD_ID);

    leave(el);
    await wait(PEEK_HIDE_MS - 1);
    expect(card()).not.toBeNull();
    await wait(1);
    expect(card()).toBeNull();
  });

  it("back from the card onto its trigger keeps the same card", async () => {
    const { a } = mountRows();
    enter(a);
    await wait(PEEK_DWELL_MS);
    const el = screen.getByTestId("term-peek");
    leave(a);
    enter(el);
    leave(el);
    await wait(PEEK_HIDE_MS - 1);
    enter(a);
    await wait(10 * PEEK_HIDE_MS);
    expect(card()).toBe(el);
  });

  it("brushing the next row on the way to the card does not take the card away", async () => {
    const { a, b } = mountRows();
    enter(a);
    await wait(PEEK_DWELL_MS);
    const el = screen.getByTestId("term-peek");
    leave(a);
    enter(b);
    await wait(PEEK_SWAP_MS - 1);
    leave(b);
    enter(el);
    await wait(10 * PEEK_HIDE_MS);
    expect(card()).toBe(el);
    expect(el.getAttribute("data-term")).toBe("a");
  });

  it("Escape with the pointer on the card: back on the row, the card shows again the first time", async () => {
    const { a } = mountRows();
    enter(a);
    await wait(PEEK_DWELL_MS);
    leave(a);
    enter(screen.getByTestId("term-peek"));
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(card()).toBeNull();
    enter(a);
    await wait(PEEK_DWELL_MS - 1);
    expect(card()).toBeNull();
    await wait(1);
    expect(card()?.getAttribute("data-term")).toBe("a");
  });

  it("a terminal that leaves the list with the pointer on its card takes the card for good", async () => {
    // A new element each time: the same one would not re-render the host.
    const tree = () => (
      <>
        <Row id="a" />
        <Row id="b" />
        <PeekHost />
      </>
    );
    const r = render(tree());
    const a = screen.getByTestId("row-a");
    enter(a);
    await wait(PEEK_DWELL_MS);
    leave(a);
    enter(screen.getByTestId("term-peek"));
    const reads = m.read.mock.calls.length;

    // The terminal is removed (ended and cleared) while the pointer rests on its card.
    m.rows = [mkRow("b")];
    r.rerender(tree());
    expect(card()).toBeNull();
    expect(peekTarget()).toBeNull();
    expect(a.hasAttribute("aria-details")).toBe(false);

    // The id shows up in the list again (a relaunch, a refetch): no card comes back by itself.
    m.rows = [mkRow("a"), mkRow("b")];
    r.rerender(tree());
    await wait(3 * PEEK_REFRESH_MS);
    expect(card()).toBeNull();
    expect(m.read).toHaveBeenCalledTimes(reads);

    // And the next row behaves as with no card before it: a full dwell.
    const b = screen.getByTestId("row-b");
    enter(b);
    await wait(PEEK_DWELL_MS - 1);
    expect(card()).toBeNull();
    await wait(1);
    expect(card()?.getAttribute("data-term")).toBe("b");
  });

  it("a target that never had a terminal row is dropped at once", async () => {
    const { gone } = mountRows();
    enter(gone);
    await wait(PEEK_DWELL_MS);
    expect(card()).toBeNull();
    expect(peekTarget()).toBeNull();
  });

  it("keyboard focus on the row keeps the card while the pointer wanders over the card and off it", async () => {
    const { a } = mountRows();
    a.matches = ((sel: string) => sel.includes(":focus-visible")) as typeof a.matches;
    fireEvent.focus(a);
    await wait(PEEK_DWELL_MS);
    const el = screen.getByTestId("term-peek");
    enter(el);
    leave(el);
    await wait(10 * PEEK_HIDE_MS);
    expect(card()).toBe(el);
    fireEvent.blur(a);
    await wait(PEEK_HIDE_MS);
    expect(card()).toBeNull();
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
