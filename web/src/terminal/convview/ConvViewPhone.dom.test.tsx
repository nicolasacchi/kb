// @vitest-environment jsdom
// PHUICONV - the phone's Conversation view chrome: the icon toolbar, the one-line banner and footer, the
// floating Latest, and the desktop view staying as it was. The list is stubbed (its measured at-end signal
// and reading place are driven by hand); the turns come from a synthetic in-memory `/view`, so the chip
// counts are real. jsdom has no layout, so the 48x44 / 44x44 sizes are pinned as stylesheet source in
// convPhoneCss.test.ts and measured in the layout probe.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { forwardRef, useImperativeHandle, type ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Turn } from "../../api/generated/Turn";
import { CONV_COMPACT_BELOW_PX } from "./convState";
import { FOLD_WORK_KEY, KINDS_KEY, resetPrefsSnapshotForTests } from "./convViewPrefs";
import { makeServer, mkTurn, stubView } from "./convTurnsFixture.testutil";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const h = vi.hoisted(() => ({ rows: [] as unknown[] }));
const ctl = {
  atEnd: (_a: boolean): void => undefined,
  place: (_p: { turnId: string; offset: number }): void => undefined,
  scrollToEnd: vi.fn(),
  /** CVRICH1: the work-fold preference as the list last received it. */
  foldWork: undefined as boolean | undefined,
};

// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("./ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(
    props: { onAtEnd(a: boolean): void; onPlace(p: { turnId: string; offset: number }): void; foldWork?: boolean },
    ref,
  ): ReactElement {
    ctl.atEnd = props.onAtEnd;
    ctl.place = props.onPlace;
    ctl.foldWork = props.foldWork;
    useImperativeHandle(ref, () => ({
      jumpTo: () => false,
      scrollToEnd: ctl.scrollToEnd,
      scrollByPx: () => undefined,
      isAtEnd: () => true,
      scroller: () => null,
    }));
    return <div data-testid="convview-scroll" className="kb-convview__scroll" />;
  }),
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: h.rows, loading: false }) }));

import { ConvView } from "./ConvView";

const SID = "sid-1";

function tool(i: number): Turn["items"][number] {
  return {
    item: "ToolCall",
    name: "Read",
    kind: "other",
    headline: `src/file-${i}.ts`,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "ok", is_error: false, raw: "" },
    unpaired: false,
    path_for_link: null,
  } as Turn["items"][number];
}

/** 8 prompts, 8 answers, and 130 tool calls on the LAST answer (a three-digit Tools count inside the 12-turn opening window). */
function session(): Turn[] {
  const out: Turn[] = [];
  for (let i = 0; i < 8; i += 1) {
    out.push(mkTurn(2 * i, { items: [{ item: "Prose", text: `prompt ${i}` }] }));
    const items: Turn["items"] = [{ item: "Prose", text: `answer ${i}` }];
    if (i === 7) for (let k = 0; k < 130; k += 1) items.push(tool(k));
    out.push(mkTurn(2 * i + 1, { role: "assistant", items }));
  }
  return out;
}

function mount(over: { phone?: boolean; height?: number } = {}) {
  const gen = `${Math.floor(Date.now() / 1000) - 300}-16`;
  const srv = makeServer(session(), gen);
  stubView(srv);
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const r = render(
    <QueryClientProvider client={qc}>
      <ConvView
        sid={SID}
        presumed={false}
        harness="claude"
        termId="t1"
        rows={30}
        stripRows={8}
        onStripRows={() => undefined}
        onClose={() => undefined}
        height={over.height ?? 400}
        cellPx={17}
        maxStripRows={20}
        onRawScrollback={() => undefined}
        onFocusTerm={() => undefined}
        {...(over.phone === false ? {} : { phone: true })}
      />
    </QueryClientProvider>,
  );
  return Object.assign(r, { srv, qc });
}

const loaded = async (r: ReturnType<typeof mount>): Promise<void> => {
  await waitFor(() => expect(r.getByTestId("convview-kind-tools").getAttribute("aria-label")).toContain("130"));
};
const workingRow = { session_id: SID, holder: "agent", blocked: false, since_unix: 1, state: "working", last_line: "building the thing" };

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  h.rows = [];
  ctl.scrollToEnd.mockClear();
});

describe("the phone toolbar", () => {
  it("is one row in the order back, five kind chips, find, raw scrollback", async () => {
    const r = mount();
    await loaded(r);
    const bar = r.getByTestId("convview-bar");
    const order = Array.from(bar.children).map((c) =>
      c.classList.contains("kb-convview__chips")
        ? "chips"
        : c.classList.contains("kb-convview__findslot")
          ? "find"
          : (c as HTMLElement).dataset.testid,
    );
    expect(order).toEqual(["convview-back", "chips", "find", "convview-raw-scrollback"]);
    const chips = Array.from(bar.querySelectorAll(".kb-convview__chip--kind")).map((c) => (c as HTMLElement).dataset.kbChip);
    expect(chips).toEqual(["mine", "claude", "thinking", "shell", "tools"]);
    // CVRICH1: the work fold is the desktop's; the phone has its own run fold and no toggle.
    expect(r.queryByTestId("convview-foldwork")).toBeNull();
  });

  it("kind chips carry their name, count and state in the aria-label, show no label text, and cap counts at 99+", async () => {
    const r = mount();
    await loaded(r);
    const mine = r.getByTestId("convview-kind-mine");
    const tools = r.getByTestId("convview-kind-tools");
    expect(mine.getAttribute("aria-label")).toBe("Mine, 6, shown");
    expect(mine.getAttribute("aria-pressed")).toBe("true");
    expect(tools.getAttribute("aria-label")).toBe("Tools, 130, folded");
    expect(tools.getAttribute("aria-pressed")).toBe("false");
    // The visible count is drawn from data-count; the chip itself holds an icon and no text.
    expect(mine.querySelector(".kb-convview__count")?.getAttribute("data-count")).toBe("6");
    expect(tools.querySelector(".kb-convview__count")?.getAttribute("data-count")).toBe("99+");
    for (const k of ["mine", "claude", "thinking", "shell", "tools"]) {
      const c = r.getByTestId(`convview-kind-${k}`);
      expect(c.textContent, k).toBe("");
      expect(c.querySelector("svg"), k).not.toBeNull();
    }
    // Pressing a chip folds or opens the kind, and the label follows.
    fireEvent.click(tools);
    expect(r.getByTestId("convview-kind-tools").getAttribute("aria-label")).toBe("Tools, 130, shown");
    expect(r.getByTestId("convview-kind-tools").getAttribute("aria-pressed")).toBe("true");
  });

  it("Back, Find and Raw scrollback are labelled icon buttons", async () => {
    const r = mount();
    await loaded(r);
    const back = r.getByTestId("convview-back");
    const raw = r.getByTestId("convview-raw-scrollback");
    const find = r.getByTestId("convview-find-open");
    expect(back.getAttribute("aria-label")).toBe("Back to live");
    expect(raw.getAttribute("aria-label")).toBe("Raw scrollback");
    expect(find.getAttribute("aria-label")).toBe("Find in conversation");
    for (const b of [back, raw, find]) {
      expect(b.textContent).toBe("");
      expect(b.querySelector("svg")).not.toBeNull();
    }
  });

  it("Back to live shows an accent dot only when the list is not at its end", async () => {
    const r = mount();
    await loaded(r);
    expect(r.queryByTestId("convview-back-dot")).toBeNull();
    act(() => ctl.atEnd(false));
    expect(r.queryByTestId("convview-back-dot")).not.toBeNull();
    act(() => ctl.atEnd(true));
    expect(r.queryByTestId("convview-back-dot")).toBeNull();
  });

  it("Find is an icon button that opens the same field (same ids), with a close button", async () => {
    const r = mount();
    await loaded(r);
    // Closed: the bare field is still the one input of the bar, but out of sight.
    const idle = r.getByTestId("convview-find-input") as HTMLInputElement;
    expect(idle.readOnly).toBe(true);
    expect(idle.closest<HTMLElement>(".kb-convfind")?.style.display).toBe("none");
    expect(r.container.querySelectorAll('[data-testid="convview-find-input"]')).toHaveLength(1);
    fireEvent.click(r.getByTestId("convview-find-open"));
    const input = r.getByTestId("convview-find-input") as HTMLInputElement;
    expect(input.getAttribute("aria-label")).toBe("Find in conversation");
    expect(input.readOnly).toBe(false);
    expect(r.container.querySelectorAll('[data-testid="convview-find-input"]')).toHaveLength(1);
    expect(r.queryByTestId("convview-find-open")).toBeNull();
    expect(r.getByTestId("convview-find-close").getAttribute("aria-label")).toBe("Close find");
    fireEvent.click(r.getByTestId("convview-find-close"));
    expect((r.getByTestId("convview-find-input") as HTMLInputElement).readOnly).toBe(true);
    expect(r.getByTestId("convview-find-open")).not.toBeNull();
  });

  it("a 500 ms press on an icon-only control shows its name", async () => {
    const r = mount();
    await loaded(r);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const ev = new MouseEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 });
    Object.defineProperty(ev, "pointerType", { value: "touch" });
    act(() => void r.getByTestId("convview-back").dispatchEvent(ev));
    act(() => void vi.advanceTimersByTime(500));
    expect(r.container.querySelector(".kb-longlabel")?.textContent).toBe("Back to live");
  });
});

describe("the working banner, the tail row and Latest", () => {
  it("the banner is one line with no button, and Raw scrollback appears exactly once", async () => {
    h.rows = [workingRow];
    const r = mount();
    await loaded(r);
    const banner = r.getByTestId("convview-banner");
    expect(banner.textContent).toContain("Answer in progress");
    expect(banner.querySelector("button")).toBeNull();
    expect(r.queryByTestId("convview-banner-raw")).toBeNull();
    expect(r.container.querySelectorAll('[data-testid="convview-raw-scrollback"]')).toHaveLength(1);
    expect(r.container.textContent).not.toContain("Show raw scrollback");
  });

  it("there is no tail row and no return hint, at the end or away from it", async () => {
    const r = mount();
    await loaded(r);
    expect(r.queryByTestId("convview-tail")).toBeNull();
    expect(r.queryByTestId("convview-hint")).toBeNull();
    act(() => ctl.atEnd(false));
    expect(r.queryByTestId("convview-tail")).toBeNull();
    expect(r.queryByTestId("convview-hint")).toBeNull();
  });

  it("Latest is hidden at the end, floats when scrolled away with a count, and returns to the end", async () => {
    const r = mount();
    await loaded(r);
    expect(r.queryByTestId("convview-latest")).toBeNull();
    act(() => ctl.atEnd(false));
    act(() => ctl.place({ turnId: "t-000000000008", offset: 0 }));
    const latest = r.getByTestId("convview-latest");
    // A direct child of the view (over the list), not in a row of its own.
    expect(latest.parentElement).toBe(r.getByTestId("convview"));
    expect(latest.classList.contains("kb-convview__latest--float")).toBe(true);
    expect(latest.textContent).toBe("");
    expect(latest.querySelector("svg")).not.toBeNull();
    // The opening window holds turns 4..15: 6 blocks. The prompt at ordinal 8 is block index 2, so 3 lie below it.
    expect(latest.getAttribute("aria-label")).toBe("Latest, 3 newer");
    expect(latest.querySelector(".kb-convview__latest-count")?.getAttribute("data-count")).toBe("3");
    fireEvent.click(latest);
    expect(ctl.scrollToEnd).toHaveBeenCalledTimes(1);
    act(() => ctl.atEnd(true));
    expect(r.queryByTestId("convview-latest")).toBeNull();
  });

  it("the Latest count follows new turns arriving, without a new reading place", async () => {
    const r = mount();
    await loaded(r);
    act(() => ctl.atEnd(false));
    act(() => ctl.place({ turnId: "t-000000000008", offset: 0 }));
    expect(r.getByTestId("convview-latest").getAttribute("aria-label")).toBe("Latest, 3 newer");
    // Two more exchanges land on the server and the turns query refetches.
    for (const i of [8, 9]) {
      r.srv.turns.push(mkTurn(2 * i, { items: [{ item: "Prose", text: `prompt ${i}` }] }));
      r.srv.turns.push(mkTurn(2 * i + 1, { role: "assistant", items: [{ item: "Prose", text: `answer ${i}` }] }));
    }
    r.srv.gen = `${Math.floor(Date.now() / 1000) - 10}-20`;
    await act(async () => {
      await r.qc.invalidateQueries({ queryKey: ["sessions", "conversation"] });
    });
    await waitFor(() => expect(r.getByTestId("convview-latest").getAttribute("aria-label")).toBe("Latest, 5 newer"));
    expect(r.getByTestId("convview-latest").querySelector(".kb-convview__latest-count")?.getAttribute("data-count")).toBe("5");
  });

  it("a reading place whose turn is gone shows no count", async () => {
    const r = mount();
    await loaded(r);
    act(() => ctl.atEnd(false));
    act(() => ctl.place({ turnId: "t-000000000008", offset: 0 }));
    expect(r.getByTestId("convview-latest").querySelector(".kb-convview__latest-count")).not.toBeNull();
    act(() => ctl.place({ turnId: "t-gone", offset: 0 }));
    expect(r.getByTestId("convview-latest").getAttribute("aria-label")).toBe("Latest");
    expect(r.getByTestId("convview-latest").querySelector(".kb-convview__latest-count")).toBeNull();
  });

  it("Latest is hidden in compact mode even when the list is away from its end", async () => {
    const r = mount({ height: CONV_COMPACT_BELOW_PX - 1 });
    await loaded(r);
    expect(r.getByTestId("convview").hasAttribute("data-compact")).toBe(true);
    act(() => ctl.atEnd(false));
    expect(r.queryByTestId("convview-latest")).toBeNull();
  });
});

describe("the phone footer", () => {
  it("is one line with a leading mark, the freshness words visible and the long hint in title and aria-label", async () => {
    const r = mount();
    await loaded(r);
    const footer = r.getByTestId("convview-footer");
    expect(footer.getAttribute("data-state")).toBe("idle");
    expect(footer.querySelector(".kb-convview__footmark svg")).not.toBeNull();
    expect(footer.querySelector(".kb-convview__foottext")?.textContent).toMatch(/^As of last capture, \d+ min ago$/);
    expect(footer.querySelector(".kb-convview__hintcap")).toBeNull();
    for (const a of ["title", "aria-label"]) expect(footer.getAttribute(a), a).toContain("Live capture may be off");
    expect(footer.getAttribute("title")).toContain("As of last capture");
  });

  it("the long hint is reachable by a long press on an icon-only Info button", async () => {
    const r = mount();
    await loaded(r);
    const footer = r.getByTestId("convview-footer");
    const info = r.getByTestId("convview-footer-info");
    expect(info.tagName).toBe("BUTTON");
    expect(info.textContent).toBe("");
    expect(info.querySelector("svg")).not.toBeNull();
    expect(footer.contains(info)).toBe(true);
    const hint = info.getAttribute("aria-label") ?? "";
    expect(hint).toContain("Live capture may be off");
    expect(hint).toBe(footer.getAttribute("aria-label"));
    // The visible words still say the view is as of the last capture.
    expect(footer.querySelector(".kb-convview__foottext")?.textContent).toMatch(/^As of last capture/);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const ev = new MouseEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 });
    Object.defineProperty(ev, "pointerType", { value: "touch" });
    act(() => void info.dispatchEvent(ev));
    act(() => void vi.advanceTimersByTime(500));
    expect(r.container.querySelector(".kb-convview__footlabel .kb-longlabel")?.textContent).toBe(hint);
  });

  it("a working session shows the working mark and the progress line; blocked shows a warning mark", async () => {
    h.rows = [workingRow];
    const r = mount();
    await loaded(r);
    const footer = r.getByTestId("convview-footer");
    expect(footer.getAttribute("data-state")).toBe("working");
    expect(footer.querySelector('.kb-convview__footmark [data-state="working"]')).not.toBeNull();
    expect(footer.querySelector(".kb-convview__foottext")?.textContent).toBe("In progress: building the thing");
    cleanup();
    h.rows = [{ ...workingRow, blocked: true }];
    const b = mount();
    await loaded(b);
    expect(b.getByTestId("convview-footer").getAttribute("data-state")).toBe("blocked");
    expect(b.getByTestId("convview-footer").querySelector(".kb-convview__footmark svg")).not.toBeNull();
    expect(b.getByTestId("convview-footer").querySelector('[data-state="working"]')).toBeNull();
  });
});

describe("the desktop view is as it was", () => {
  it("DK-TERM-B: draws icon chips with count badges, the private raw icon, the tail row with its hint and the whole footer sentence", async () => {
    h.rows = [workingRow];
    const r = mount({ phone: false });
    await waitFor(() => expect(r.getByTestId("convview-kind-tools").querySelector(".kb-convview__count")?.getAttribute("data-count")).toBe("99+"));
    const view = r.getByTestId("convview");
    expect(view.hasAttribute("data-phone")).toBe(false);
    // Icon chips: the kind word stays in the DOM (visually hidden), the badge is aria-hidden and adds no
    // text, the name carries the count and state; Back to live stays text and last.
    const mine = r.getByTestId("convview-kind-mine");
    expect(mine.textContent).toBe("Mine");
    expect(mine.querySelector("svg")).not.toBeNull();
    expect(mine.querySelector(".kb-convview__sr")?.textContent).toBe("Mine");
    expect(mine.querySelector(".kb-convview__count")?.getAttribute("aria-hidden")).toBe("true");
    expect(mine.querySelector(".kb-convview__count")?.getAttribute("data-count")).toBe("6");
    expect(mine.getAttribute("aria-label")).toMatch(/^Mine, 6, (shown|folded)$/);
    expect(mine.getAttribute("title")).toMatch(/^Mine: (open|folded)\. Click to (fold|open) them all\.$/);
    expect(r.getByTestId("convview-back").textContent).toBe("Back to live");
    expect(r.getByTestId("convview-bar").lastElementChild).toBe(r.getByTestId("convview-back"));
    // The private raw glyph, icon only: its words stay in the DOM, visually hidden.
    const raw = r.getByTestId("convview-raw-scrollback");
    expect(raw.querySelector("svg.kb-convview__ico")).not.toBeNull();
    expect(raw.querySelector(".kb-convview__lbl")?.textContent).toBe("Raw scrollback");
    expect(raw.querySelector(".kb-convview__lbl")?.classList.contains("kb-convview__sr")).toBe(true);
    expect(raw.getAttribute("aria-label")).toBe("Raw scrollback");
    // Find stays the bare field (the narrow-width CSS draws its magnifier mask), never a button.
    expect(r.getByTestId("convview-find-input")).not.toBeNull();
    expect(r.queryByTestId("convview-find-open")).toBeNull();
    // The banner keeps its sentence and its raw-scrollback link.
    expect(r.getByTestId("convview-banner").textContent).toContain("The current answer is only in the terminal.");
    expect(r.getByTestId("convview-banner-raw")).not.toBeNull();
    // The tail row with the hint, and the plain footer.
    expect(r.getByTestId("convview-tail")).not.toBeNull();
    expect(r.getByTestId("convview-footer").classList.contains("kb-convview__footer--phone")).toBe(false);
    act(() => ctl.atEnd(false));
    expect(r.getByTestId("convview-latest").textContent).toBe("Latest");
    expect(r.getByTestId("convview-latest").parentElement).toBe(r.getByTestId("convview-tail"));
    cleanup();
    h.rows = [];
    const idle = mount({ phone: false });
    await waitFor(() => expect(idle.getByTestId("convview-kind-tools").querySelector(".kb-convview__count")?.getAttribute("data-count")).toBe("99+"));
    expect(idle.getByTestId("convview-footer").querySelector(".kb-convview__hintcap")?.textContent).toContain("Live capture may be off");
    expect(idle.getByTestId("convview-hint").textContent).toBe("keep scrolling to return to live");
    expect(idle.queryByTestId("convview-footer-info")).toBeNull();
  });
});

describe("CVRICH1: the Thinking chip and the Fold work toggle", () => {
  beforeEach(() => {
    window.localStorage.clear();
    resetPrefsSnapshotForTests();
  });
  afterEach(() => {
    window.localStorage.clear();
    resetPrefsSnapshotForTests();
  });

  it("a kinds record stored before the Thinking chip existed yields a folded Thinking chip, on both views", async () => {
    for (const phone of [true, false]) {
      window.localStorage.setItem(KINDS_KEY, JSON.stringify({ shell: "open", mine: "folded" }));
      resetPrefsSnapshotForTests();
      const r = mount({ phone });
      await loaded(r);
      const thinking = r.getByTestId("convview-kind-thinking");
      expect(thinking.getAttribute("aria-pressed")).toBe("false");
      expect(thinking.getAttribute("aria-label")).toBe("Thinking, 0, folded");
      expect(thinking.querySelector("svg")).not.toBeNull();
      // The stored kinds still apply.
      expect(r.getByTestId("convview-kind-shell").getAttribute("aria-pressed")).toBe("true");
      expect(r.getByTestId("convview-kind-mine").getAttribute("aria-pressed")).toBe("false");
      // Pressing it opens the kind and stores it beside the others.
      fireEvent.click(thinking);
      expect(r.getByTestId("convview-kind-thinking").getAttribute("aria-label")).toBe("Thinking, 0, shown");
      expect(JSON.parse(window.localStorage.getItem(KINDS_KEY) ?? "{}")).toEqual({ shell: "open", mine: "folded", thinking: "open" });
      cleanup();
    }
  });

  it("the desktop toolbar has the Fold work toggle after the kind chips: on by default, and it flips the stored preference", async () => {
    const r = mount({ phone: false });
    await loaded(r);
    const toggle = r.getByTestId("convview-foldwork");
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(toggle.getAttribute("aria-label")).toBe("Fold work");
    expect(toggle.textContent).toBe("Fold work");
    expect(toggle.getAttribute("title")).toBe("Group tool calls and thoughts under one line");
    expect(toggle.querySelector("svg")).not.toBeNull();
    // It is not a kind: it sits beside the chip strip, not in it.
    expect(toggle.previousElementSibling?.classList.contains("kb-convview__chips")).toBe(true);
    expect(ctl.foldWork).toBe(true);
    // A mouse press on it never takes the terminal's focus.
    expect(fireEvent.mouseDown(toggle)).toBe(false);

    fireEvent.click(toggle);
    expect(r.getByTestId("convview-foldwork").getAttribute("aria-pressed")).toBe("false");
    expect(window.localStorage.getItem(FOLD_WORK_KEY)).toBe("false");
    expect(ctl.foldWork).toBe(false);

    fireEvent.click(r.getByTestId("convview-foldwork"));
    expect(r.getByTestId("convview-foldwork").getAttribute("aria-pressed")).toBe("true");
    expect(window.localStorage.getItem(FOLD_WORK_KEY)).toBeNull();
    expect(ctl.foldWork).toBe(true);
  });

  it("a stored off is read at mount", async () => {
    window.localStorage.setItem(FOLD_WORK_KEY, "false");
    const r = mount({ phone: false });
    await loaded(r);
    expect(r.getByTestId("convview-foldwork").getAttribute("aria-pressed")).toBe("false");
    expect(ctl.foldWork).toBe(false);
  });
});
