// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { createRef, type Ref } from "react";
import type { ConvRow } from "../../api/generated/ConvRow";
import type { ResendApi } from "./resend/useResend";

vi.mock("./resend/ResendActions", () => ({ ResendActions: () => null }));
vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));

import { toast } from "../../lib/toast";
import type { CopyAnswer } from "./convAnswer";

import { ConversationList, type ConvListHandle, type VirtualOverrides } from "./ConversationList";
import { WINDOW_THRESHOLD } from "./convPages";
import { mkRow, mkRows } from "./convServer.testkit";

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

function list(rows: ConvRow[], ref?: Ref<ConvListHandle>, current: string | null = null) {
  return (
    <ConversationList
      ref={ref}
      rows={rows}
      hrefFor={() => null}
      resend={resend}
      mine={false}
      matches={NONE}
      current={current}
      virtualOptions={virtual}
    />
  );
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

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
    const { container } = render(list(rows, ref));
    const sel = `[data-turn="${rows[1500].id}"]`;
    expect(container.querySelector(sel)).toBeNull();
    ref.current?.focusRow(rows[1500].id);
    await waitFor(() => expect(container.querySelector(sel)).not.toBeNull(), { timeout: 3000 });
    await waitFor(() => expect(document.activeElement?.getAttribute("data-turn")).toBe(rows[1500].id), { timeout: 3000 });
    expect(container.querySelector(`${sel} [data-pending="true"]`)).not.toBeNull();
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
      <ConversationList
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
  function geometry() {
    const rect = (top: number, h: number): DOMRect =>
      ({ top, bottom: top + h, left: 0, right: 300, width: 300, height: h, x: 0, y: top, toJSON: () => ({}) }) as DOMRect;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const tid = this.getAttribute("data-testid");
      if (tid === "conv-scroll") return rect(0, 600);
      const sc = this.closest<HTMLElement>('[data-testid="conv-scroll"]');
      if (tid === "conv-row" && sc) {
        const idx = Array.from(sc.querySelectorAll('[data-testid="conv-row"]')).indexOf(this);
        return rect(idx * 100 - sc.scrollTop, 100);
      }
      return rect(0, 0);
    });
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
});

describe("ConversationList bookmark star", () => {
  const bm = { has: () => false, cursor: null, toggle: vi.fn() };
  const withBm = (rows: ConvRow[]) => (
    <ConversationList rows={rows} hrefFor={() => null} resend={resend} mine={false} matches={NONE} current={null} bookmarks={bm} virtualOptions={virtual} />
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
    <ConversationList rows={rows} hrefFor={() => null} resend={resend} mine={false} matches={NONE} current={null} copyAnswer={copyAnswer} virtualOptions={virtual} />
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
