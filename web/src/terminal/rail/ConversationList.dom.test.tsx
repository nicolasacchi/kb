// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { createRef, type Ref } from "react";
import type { ConvRow } from "../../api/generated/ConvRow";
import type { ResendApi } from "./resend/useResend";

// Every row renders exactly one ResendActions, so its renders are the rows' renders.
const rowRenders = vi.hoisted(() => ({ ids: [] as string[] }));
vi.mock("./resend/ResendActions", () => ({
  ResendActions: ({ row }: { row: { id: string } }) => {
    rowRenders.ids.push(row.id);
    return null;
  },
}));
vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));

import { toast } from "../../lib/toast";
import type { CopyAnswer } from "./convAnswer";

import { ConversationList, type ConvListHandle, type VirtualOverrides } from "./ConversationList";
import { WINDOW_THRESHOLD } from "./convPages";
import { mkRow, mkRows } from "./convServer.testkit";
import { clearDrafts } from "../drafts";

const resend = {} as ResendApi;
const NONE = new Set<string>();

// jsdom measures every box as zero, so the virtualiser gets a fixed viewport
// and a fixed row size, and scrolling is a scrollTop write plus a scroll event.
const virtual: VirtualOverrides = {
  observeElementRect: (_instance, cb) => {
    cb({ width: 320, height: 600 });
    return () => undefined;
  },
  measureElement: () => 100,
  scrollToFn: (offset, opts, instance) => {
    const el = instance.scrollElement as HTMLElement | null;
    if (!el) return;
    el.scrollTop = offset + (opts.adjustments ?? 0);
    el.dispatchEvent(new Event("scroll"));
  },
};

function list(rows: ConvRow[], ref?: Ref<ConvListHandle>, current: string | null = null, line: { id: string; text: string } | null = null, newestFirst = false, pendingId: string | null = null) {
  return (
    <ConversationList termId="t1"
      ref={ref}
      rows={rows}
      hrefFor={() => null}
      resend={resend}
      mine={false}
      matches={NONE}
      current={current}
      pendingId={pendingId}
      line={line}
      newestFirst={newestFirst}
      virtualOptions={virtual}
    />
  );
}

beforeEach(() => {
  rowRenders.ids = [];
});
afterEach(() => {
  cleanup();
  clearDrafts();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/** Animation frames held until `run()`: what was scheduled, and when it fires, are the test's to decide. */
function stubFrames() {
  let next = 1;
  const queue = new Map<number, FrameRequestCallback>();
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    queue.set(next, cb);
    return next++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void queue.delete(id));
  return {
    pending: () => queue.size,
    run: () => {
      const due = [...queue.values()];
      queue.clear();
      for (const cb of due) cb(0);
    },
  };
}

describe("ConversationList windowing", () => {
  it("2,000 rows mount as a small window, inside a stated time budget", () => {
    const rows = mkRows(2000);
    const t0 = performance.now();
    const { getByTestId, getAllByTestId } = render(list(rows));
    const ms = performance.now() - t0;
    expect(getByTestId("conv-scroll").getAttribute("data-windowed")).toBe("true");
    const mounted = getAllByTestId("conv-row").length;
    expect(mounted).toBeGreaterThan(0);
    expect(mounted).toBeLessThan(60);
    // The budget is generous (CI jsdom); an unwindowed 2,000-row mount is far over it.
    expect(ms).toBeLessThan(3000);
  });

  it("at or below the threshold the list is plain: every row mounted", () => {
    const rows = mkRows(WINDOW_THRESHOLD);
    const { getByTestId, getAllByTestId } = render(list(rows));
    expect(getByTestId("conv-scroll").getAttribute("data-windowed")).toBe("false");
    expect(getAllByTestId("conv-row")).toHaveLength(WINDOW_THRESHOLD);
  });

  it("one past the threshold switches to the window", () => {
    const { getByTestId, getAllByTestId } = render(list(mkRows(WINDOW_THRESHOLD + 1)));
    expect(getByTestId("conv-scroll").getAttribute("data-windowed")).toBe("true");
    expect(getAllByTestId("conv-row").length).toBeLessThan(WINDOW_THRESHOLD + 1);
  });

  it("a pending row far outside the window is found by data, mounted and focused", async () => {
    const rows = mkRows(2000);
    rows[1500] = mkRow(1501, rows[1500].n, {
      asks: [{ kind: "ask", q: "Which one?", options: [], answer: null, pending: true }],
    });
    const ref = createRef<ConvListHandle>();
    const { container } = render(list(rows, ref, null, null, false, rows[1500].id));
    const sel = `[data-turn="${rows[1500].id}"]`;
    expect(container.querySelector(sel)).toBeNull();
    ref.current?.focusRow(rows[1500].id);
    await waitFor(() => expect(container.querySelector(sel)).not.toBeNull(), { timeout: 3000 });
    await waitFor(() => expect(document.activeElement?.getAttribute("data-turn")).toBe(rows[1500].id), { timeout: 3000 });
    expect(container.querySelector(`${sel} [data-pending="true"]`)).not.toBeNull();
  });

  it("only the turn that is asked now is marked Pending, whatever the capture left open", () => {
    const open = [{ kind: "ask", q: "Which one?", options: [], answer: null, pending: true }];
    const rows = [mkRow(1, 1, { asks: open }), mkRow(2, 2, { asks: open })];
    const { container, rerender } = render(list(rows, undefined, null, null, false, rows[1].id));
    const marked = () => Array.from(container.querySelectorAll('[data-pending="true"]')).map((el) => el.closest("[data-turn]")?.getAttribute("data-turn"));
    expect(marked()).toEqual([rows[1].id]);
    rerender(list(rows));
    expect(marked()).toEqual([]);
  });

  it("focusRow on an unknown id does nothing", () => {
    const ref = createRef<ConvListHandle>();
    render(list(mkRows(5), ref));
    const before = document.activeElement;
    ref.current?.focusRow("t-missing");
    expect(document.activeElement).toBe(before);
  });

  it("scrollToId reports whether the row exists", () => {
    const ref = createRef<ConvListHandle>();
    const rows = mkRows(5);
    render(list(rows, ref));
    expect(ref.current?.scrollToId(rows[3].id)).toBe(true);
    expect(ref.current?.scrollToId("t-missing")).toBe(false);
  });

  it("marks the current and matching rows", () => {
    const rows = mkRows(4);
    const { getAllByTestId } = render(
      <ConversationList termId="t1"
        rows={rows}
        hrefFor={() => null}
        resend={resend}
        mine={false}
        matches={new Set([rows[1].id, rows[3].id])}
        current={rows[3].id}
      />,
    );
    expect(getAllByTestId("conv-row").map((r) => r.getAttribute("data-match"))).toEqual([null, "match", null, "current"]);
  });
});

describe("ConversationList stable scroll", () => {
  /** Lays rows out 100 px tall, 40 more for the one with the line, 60 more for one that says "tall"; `scroller` counts the scroller's own box reads (one per anchor measurement). */
  function geometry() {
    const reads = { scroller: 0 };
    const rect = (top: number, h: number): DOMRect =>
      ({ top, bottom: top + h, left: 0, right: 300, width: 300, height: h, x: 0, y: top, toJSON: () => ({}) }) as DOMRect;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const tid = this.getAttribute("data-testid");
      if (tid === "conv-scroll") {
        reads.scroller += 1;
        return rect(0, 600);
      }
      const sc = this.closest<HTMLElement>('[data-testid="conv-scroll"]');
      if (tid === "conv-row" && sc) {
        const high = (r: Element): number =>
          100 + (r.querySelector('[data-testid="conv-since"]') !== null ? 40 : 0) + (r.textContent!.includes("tall") ? 60 : 0);
        const at = /translateY\(([\d.]+)px\)/.exec(this.style.transform);
        const all = Array.from(sc.querySelectorAll('[data-testid="conv-row"]'));
        const top = at ? Number(at[1]) : all.slice(0, all.indexOf(this)).reduce((sum, r) => sum + high(r), 0);
        return rect(top - sc.scrollTop, high(this));
      }
      return rect(0, 0);
    });
    return reads;
  }

  it("prepending older rows keeps the first visible row where it was", () => {
    geometry();
    const all = mkRows(90);
    const { getByTestId, rerender } = render(list(all.slice(30)));
    const sc = getByTestId("conv-scroll");
    // Row index 25 of the 60 held rows is at the top of the scroller.
    sc.scrollTop = 2500;
    fireEvent.scroll(sc);
    rerender(list(all));
    // That row is now index 55: its top must again be at the scroller top.
    expect(sc.scrollTop).toBe(5500);
  });

  it("a line that comes or goes above what is read keeps the first visible row where it was", () => {
    geometry();
    const rows = mkRows(60);
    const { getByTestId, rerender } = render(list(rows));
    const sc = getByTestId("conv-scroll");
    sc.scrollTop = 2500;
    fireEvent.scroll(sc);
    rerender(list(rows, undefined, null, { id: rows[10].id, text: "New since you looked: 50 prompts" }));
    expect(sc.scrollTop).toBe(2540);
    rerender(list(rows));
    expect(sc.scrollTop).toBe(2500);
  });

  it("rows appended at the end do not move the scroll position", () => {
    geometry();
    const all = mkRows(70);
    const { getByTestId, rerender } = render(list(all.slice(0, 60)));
    const sc = getByTestId("conv-scroll");
    sc.scrollTop = 2500;
    fireEvent.scroll(sc);
    rerender(list(all));
    expect(sc.scrollTop).toBe(2500);
  });

  describe("with the newest on top", () => {
    const newest = (rows: ConvRow[], line: { id: string; text: string } | null = null) => list([...rows].reverse(), undefined, null, line, true);
    const top = (sc: HTMLElement, id: string): number => sc.querySelector(`[data-turn="${id}"]`)!.getBoundingClientRect().top;

    it("a new turn leaves the row that is read where it was", () => {
      geometry();
      const all = mkRows(61);
      const { getByTestId, rerender } = render(newest(all.slice(0, 60)));
      const sc = getByTestId("conv-scroll");
      sc.scrollTop = 2530;
      fireEvent.scroll(sc);
      rerender(newest(all));
      expect(sc.scrollTop).toBe(2630);
    });

    it("a reader who scrolls on right after a new turn is not pulled back", () => {
      const frames = stubFrames();
      geometry();
      const all = mkRows(61);
      const { getByTestId, rerender } = render(newest(all.slice(0, 60)));
      const sc = getByTestId("conv-scroll");
      sc.scrollTop = 2500;
      fireEvent.scroll(sc);
      frames.run();
      rerender(newest(all));
      expect(sc.scrollTop).toBe(2600);
      sc.scrollTop = 2700;
      fireEvent.scroll(sc);
      for (let i = 0; i < 5; i += 1) frames.run();
      expect(sc.scrollTop).toBe(2700);
    });

    it("a reader at the top sees the new turn", () => {
      geometry();
      const all = mkRows(61);
      const { getByTestId, getAllByTestId, rerender } = render(newest(all.slice(0, 60)));
      rerender(newest(all));
      expect(getByTestId("conv-scroll").scrollTop).toBe(0);
      expect(getAllByTestId("conv-row")[0].getAttribute("data-turn")).toBe(all[60].id);
    });

    it("a note that is being written at the top does not move under the hands", () => {
      geometry();
      const all = mkRows(61);
      const notes = { get: () => undefined, save: () => "saved" as const, remove: () => undefined };
      const el = (rows: ConvRow[]) => (
        <ConversationList termId="t1" rows={[...rows].reverse()} hrefFor={() => null} resend={resend} mine={false} matches={NONE} current={null} notes={notes} newestFirst virtualOptions={virtual} />
      );
      const { getByTestId, getAllByTestId, rerender } = render(el(all.slice(0, 60)));
      fireEvent.click(getAllByTestId("conv-note-toggle")[0]);
      expect(document.activeElement).toBe(getByTestId("conv-note-input"));
      rerender(el(all));
      expect(getByTestId("conv-scroll").scrollTop).toBe(100);
    });

    it("the answer that makes the newest turn taller does not move what is read under it", () => {
      geometry();
      const rows = mkRows(60);
      const { getByTestId, rerender } = render(newest(rows));
      const sc = getByTestId("conv-scroll");
      sc.scrollTop = 2500;
      fireEvent.scroll(sc);
      rerender(newest([...rows.slice(0, 59), { ...rows[59], answer: "a tall answer" }]));
      expect(sc.scrollTop).toBe(2560);
    });

    it("older rows come at the end and move nothing", () => {
      geometry();
      const all = mkRows(90);
      const { getByTestId, rerender } = render(newest(all.slice(30)));
      const sc = getByTestId("conv-scroll");
      sc.scrollTop = 2500;
      fireEvent.scroll(sc);
      rerender(newest(all));
      expect(sc.scrollTop).toBe(2500);
    });

    it("the line stands under its row, and its coming moves nothing below it", () => {
      geometry();
      const rows = mkRows(60);
      const { getByTestId, rerender } = render(newest(rows));
      const sc = getByTestId("conv-scroll");
      sc.scrollTop = 2500;
      fireEvent.scroll(sc);
      rerender(newest(rows, { id: rows[55].id, text: "Above: 5 new prompts since you looked" }));
      expect(getByTestId("conv-since").parentElement!.lastElementChild).toBe(getByTestId("conv-since"));
      expect(sc.scrollTop).toBe(2540);
    });

    it("turning the list over goes to its top", () => {
      geometry();
      const rows = mkRows(60);
      const { getByTestId, rerender } = render(newest(rows));
      const sc = getByTestId("conv-scroll");
      sc.scrollTop = 2500;
      fireEvent.scroll(sc);
      rerender(list(rows));
      expect(sc.scrollTop).toBe(0);
    });

    it("the windowed list behaves the same: what is read stays, the top shows the new turn", async () => {
      geometry();
      const all = mkRows(402);
      const { getByTestId, getAllByTestId, rerender } = render(newest(all.slice(0, 400)));
      const sc = getByTestId("conv-scroll");
      expect(sc.getAttribute("data-windowed")).toBe("true");
      rerender(newest(all.slice(0, 401)));
      expect(sc.scrollTop).toBe(0);
      expect(getAllByTestId("conv-row")[0].getAttribute("data-turn")).toBe(all[400].id);

      sc.scrollTop = 5000;
      fireEvent.scroll(sc);
      await waitFor(() => expect(getAllByTestId("conv-row").some((r) => r.getBoundingClientRect().top <= 0)).toBe(true));
      const read = getAllByTestId("conv-row").find((r) => r.getBoundingClientRect().bottom > 1)!.getAttribute("data-turn")!;
      const was = top(sc, read);
      rerender(newest(all));
      await waitFor(() => expect(Math.abs(top(sc, read) - was)).toBeLessThanOrEqual(1));
    });
  });

  it("many scroll events in one frame measure the rows once, on the next frame", () => {
    const frames = stubFrames();
    const reads = geometry();
    const { getByTestId } = render(list(mkRows(60)));
    const sc = getByTestId("conv-scroll");
    reads.scroller = 0;
    for (let i = 1; i <= 5; i += 1) {
      sc.scrollTop = i * 100;
      fireEvent.scroll(sc);
    }
    expect(reads.scroller).toBe(0);
    expect(frames.pending()).toBe(1);
    frames.run();
    expect(reads.scroller).toBe(1);
    expect(frames.pending()).toBe(0);

    // The next frame's scrolling is measured again, once.
    fireEvent.scroll(sc);
    fireEvent.scroll(sc);
    frames.run();
    expect(reads.scroller).toBe(2);
  });

  it("a prepend that lands before the frame still restores the row that was at the top", () => {
    const frames = stubFrames();
    geometry();
    const all = mkRows(90);
    const { getByTestId, rerender } = render(list(all.slice(30)));
    const sc = getByTestId("conv-scroll");
    sc.scrollTop = 2500;
    fireEvent.scroll(sc);
    frames.run();
    // Scrolled on to row index 30 of the 60 held; this frame's measurement has not run yet.
    sc.scrollTop = 3000;
    fireEvent.scroll(sc);
    expect(frames.pending()).toBe(1);
    rerender(list(all));
    // That row is now index 60, not the stale index 25 + 30.
    expect(sc.scrollTop).toBe(6000);
  });

  it("a frame still pending when the list goes away measures nothing", () => {
    const frames = stubFrames();
    const reads = geometry();
    const { getByTestId, unmount } = render(list(mkRows(60)));
    fireEvent.scroll(getByTestId("conv-scroll"));
    reads.scroller = 0;
    unmount();
    expect(frames.pending()).toBe(0);
    frames.run();
    expect(reads.scroller).toBe(0);
  });
});

describe("ConversationList memoised rows", () => {
  it("a parent re-render with the same rows re-renders no row", () => {
    const rows = mkRows(10);
    const { rerender } = render(list(rows));
    expect(rowRenders.ids).toHaveLength(10);
    rowRenders.ids = [];
    // `list()` hands over a new hrefFor each time, as a ticking parent would: the answers are equal.
    rerender(list(rows));
    rerender(list(rows));
    expect(rowRenders.ids).toEqual([]);
  });

  it("a match mark that moved re-renders only the rows whose mark changed", () => {
    const rows = mkRows(10);
    const marked = (matches: ReadonlySet<string>, current: string | null) => (
      <ConversationList termId="t1" rows={rows} hrefFor={() => null} resend={resend} mine={false} matches={matches} current={current} virtualOptions={virtual} />
    );
    const { rerender, getAllByTestId } = render(marked(NONE, null));
    rowRenders.ids = [];
    rerender(marked(new Set([rows[3].id, rows[7].id]), rows[3].id));
    expect(rowRenders.ids.sort()).toEqual([rows[3].id, rows[7].id].sort());
    rowRenders.ids = [];
    // Stepping to the next match touches the two rows that trade marks, nothing else.
    rerender(marked(new Set([rows[3].id, rows[7].id]), rows[7].id));
    expect(rowRenders.ids.sort()).toEqual([rows[3].id, rows[7].id].sort());
    expect(getAllByTestId("conv-row").map((r) => r.getAttribute("data-match"))).toEqual([null, null, null, "match", null, null, null, "current", null, null]);
  });

  it("a row whose own data changed re-renders alone", () => {
    const rows = mkRows(10);
    const { rerender, getAllByTestId } = render(list(rows));
    rowRenders.ids = [];
    const next = rows.map((r, i) => (i === 4 ? { ...r, prompt: "edited prompt" } : r));
    rerender(list(next));
    expect(rowRenders.ids).toEqual([rows[4].id]);
    expect(getAllByTestId("conv-row")[4].textContent).toContain("edited prompt");
  });

  it("windowed rows hold too: a parent re-render re-renders none of the mounted window", () => {
    const rows = mkRows(WINDOW_THRESHOLD + 50);
    const { rerender, getAllByTestId } = render(list(rows));
    expect(getAllByTestId("conv-row").length).toBeGreaterThan(0);
    rowRenders.ids = [];
    rerender(list(rows));
    expect(rowRenders.ids).toEqual([]);
  });
});

describe("ConversationList bookmark star", () => {
  const bm = { has: () => false, cursor: null, toggle: vi.fn() };
  const withBm = (rows: ConvRow[]) => (
    <ConversationList termId="t1" rows={rows} hrefFor={() => null} resend={resend} mine={false} matches={NONE} current={null} bookmarks={bm} virtualOptions={virtual} />
  );

  it("shows a star for any id the server can emit (short, uppercase) and none for a row whose id cannot be toggled", () => {
    const rows = [mkRow(1, 3, { id: "t-abc" }), mkRow(2, 6, { id: "t-ABCDEF012345" }), mkRow(3, 9, { id: "not-a-turn" }), mkRow(4, 12, { id: "t-" })];
    const { getAllByTestId } = render(withBm(rows));
    const rowEls = getAllByTestId("conv-row");
    expect(rowEls).toHaveLength(4);
    const starred = rowEls.map((r) => r.querySelector('[data-testid="conv-bookmark"]') !== null);
    expect(starred).toEqual([true, true, false, false]);
  });
});

describe("ConversationList Copy answer (CONVCOPY)", () => {
  const withCopy = (rows: ConvRow[], copyAnswer?: CopyAnswer) => (
    <ConversationList termId="t1" rows={rows} hrefFor={() => null} resend={resend} mine={false} matches={NONE} current={null} copyAnswer={copyAnswer} virtualOptions={virtual} />
  );
  const write = vi.fn(async (_t: string) => undefined);
  const setup = () => {
    write.mockReset();
    write.mockImplementation(async () => undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText: write } });
    vi.mocked(toast.ok).mockClear();
    vi.mocked(toast.err).mockClear();
    vi.mocked(toast.info).mockClear();
  };
  afterEach(() => vi.unstubAllGlobals());

  it("is absent without the prop and when the row has no answer; nothing runs on render or hover", () => {
    setup();
    const fn = vi.fn(async () => ({ kind: "ok" as const, text: "x" }));
    const a = render(withCopy([mkRow(1, 3)]));
    expect(a.queryByTestId("conv-copy-answer")).toBeNull();
    a.unmount();
    const b = render(withCopy([mkRow(1, 3, { answer: null })], fn));
    expect(b.queryByTestId("conv-copy-answer")).toBeNull();
    b.unmount();
    const c = render(withCopy([mkRow(1, 3)], fn));
    fireEvent.mouseEnter(c.getByTestId("conv-row"));
    fireEvent.mouseOver(c.getByTestId("conv-copy-answer"));
    expect(fn).not.toHaveBeenCalled();
  });

  it("click shows the busy state then copies the FULL text; Copy excerpt still copies the preview", async () => {
    setup();
    let release: (v: { kind: "ok"; text: string }) => void = () => undefined;
    const fn = vi.fn(() => new Promise<{ kind: "ok"; text: string }>((r) => (release = r)));
    const { getByTestId } = render(withCopy([mkRow(1, 3)], fn));
    const btn = getByTestId("conv-copy-answer");
    fireEvent.click(btn);
    await waitFor(() => expect(btn.getAttribute("aria-busy")).toBe("true"));
    expect(btn.textContent).toBe("Copying...");
    expect(btn.getAttribute("aria-disabled")).toBe("true");
    release({ kind: "ok", text: "the full answer ".repeat(100) });
    await waitFor(() => expect(write).toHaveBeenCalledWith("the full answer ".repeat(100)));
    await waitFor(() => expect(btn.textContent).toBe("Copy answer"));
    expect(toast.ok).toHaveBeenCalledWith("Copied answer");
    fireEvent.click(getByTestId("conv-copy"));
    await waitFor(() => expect(write).toHaveBeenLastCalledWith("synthetic prompt 1\n\nsynthetic answer 1"));
  });

  it("a double click makes one call", async () => {
    setup();
    const fn = vi.fn(async () => ({ kind: "ok" as const, text: "t" }));
    const { getByTestId } = render(withCopy([mkRow(1, 3)], fn));
    fireEvent.click(getByTestId("conv-copy-answer"));
    fireEvent.click(getByTestId("conv-copy-answer"));
    await waitFor(() => expect(write).toHaveBeenCalledTimes(1));
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it("a rejected fetch shows the error toast and copies nothing", async () => {
    setup();
    const { getByTestId } = render(withCopy([mkRow(1, 3)], vi.fn(async () => Promise.reject(new Error("500")))));
    fireEvent.click(getByTestId("conv-copy-answer"));
    await waitFor(() => expect(toast.err).toHaveBeenCalledWith("Could not load the full answer"));
    expect(write).not.toHaveBeenCalled();
  });

  it("none shows the info toast and the caption, which the next click clears", async () => {
    setup();
    const fn = vi.fn<CopyAnswer>(async () => ({ kind: "none" }));
    const { getByTestId, queryByTestId } = render(withCopy([mkRow(1, 3)], fn));
    fireEvent.click(getByTestId("conv-copy-answer"));
    await waitFor(() => expect(getByTestId("conv-copy-answer-note").textContent).toMatch(/not captured yet/));
    expect(toast.info).toHaveBeenCalled();
    expect(write).not.toHaveBeenCalled();
    fn.mockImplementation(async () => ({ kind: "ok", text: "now" }));
    fireEvent.click(getByTestId("conv-copy-answer"));
    await waitFor(() => expect(write).toHaveBeenCalledWith("now"));
    expect(queryByTestId("conv-copy-answer-note")).toBeNull();
  });

  it("a clipboard refusal shows the clipboard error toast; a very large answer still copies and names its size", async () => {
    setup();
    write.mockImplementation(async () => {
      throw new Error("denied");
    });
    const big = "y".repeat(250_000);
    const { getByTestId } = render(withCopy([mkRow(1, 3)], vi.fn(async () => ({ kind: "ok" as const, text: big }))));
    fireEvent.click(getByTestId("conv-copy-answer"));
    await waitFor(() => expect(toast.err).toHaveBeenCalledWith("Could not copy to the clipboard"));
    write.mockImplementation(async () => undefined);
    fireEvent.click(getByTestId("conv-copy-answer"));
    await waitFor(() => expect(toast.ok).toHaveBeenCalledWith("Copied answer (245 KB)"));
    expect(write).toHaveBeenLastCalledWith(big);
  });
});
