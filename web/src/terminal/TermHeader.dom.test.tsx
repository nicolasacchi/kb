// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import { TermHeader, nextFolded, UNFOLD_MARGIN_PX, verbsWidthOf } from "./TermHeader";
import { statusChips } from "./statusChips";
import { PhoneTitleBar } from "./phone/PhoneTitleBar";
import { TermRailContext } from "./rail/context";

afterEach(cleanup);

const q = (c: HTMLElement, id: string): HTMLElement | null => c.querySelector(`[data-testid="${id}"]`);

describe("TermHeader (desktop)", () => {
  it("DK-TERM-A: the state is a StateMark with data-phase for every phase; only needs-you and ended carry a word", () => {
    const expected: Record<string, [string, string]> = {
      connecting: ["idle", ""],
      live: ["idle", ""],
      reconnecting: ["idle", ""],
      ended: ["ended", "ended"],
      expired: ["ended", "ended"],
    };
    for (const [phase, [mark, word]] of Object.entries(expected)) {
      const { container, unmount } = render(<TermHeader compact={false} harness="omp" phase={phase} chips={[]} />);
      const state = q(container, "kb-term-state")!;
      expect(state.dataset.phase).toBe(phase);
      expect(state.querySelector('[role="img"]')!.getAttribute("data-state"), phase).toBe(mark);
      expect(state.textContent, phase).toBe(word);
      expect(state.querySelector(".kb-term__dot")).toBeNull();
      unmount();
    }
  });

  it("DK-TERM-A: working and needs-you marks (needs wins and says so in words)", () => {
    const working = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} working />);
    expect(q(working.container, "kb-term-state")!.querySelector('[role="img"]')!.getAttribute("data-state")).toBe("working");
    expect(q(working.container, "kb-term-state")!.textContent).toBe("");
    working.unmount();
    const needs = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} working needsYou />);
    const st = q(needs.container, "kb-term-state")!;
    expect(st.querySelector('[role="img"]')!.getAttribute("data-state")).toBe("needs");
    expect(st.textContent).toBe("needs you");
    needs.unmount();
    // A blocked PHASE is the same needs-you state (the stream says the harness waits).
    const blocked = render(<TermHeader compact={false} harness="omp" phase="blocked" caption="blocked: plan" chips={[]} />);
    expect(q(blocked.container, "kb-term-state")!.textContent).toBe("needs you");
    expect(q(blocked.container, "kb-term-caption")!.textContent).toBe("blocked: plan");
  });

  it("renders no chips element when there are none, and plain-text chips with titles otherwise", () => {
    const none = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(q(none.container, "kb-term-status-chips")).toBeNull();
    none.unmount();
    const chips = statusChips({ model: "<b>m</b>", branch: "main" });
    const { container } = render(<TermHeader compact={false} harness="omp" phase="live" chips={chips} />);
    const list = q(container, "kb-term-status-chips")!;
    expect(list.tagName).toBe("UL");
    expect(list.querySelectorAll("li")).toHaveLength(2);
    expect(list.querySelector("b")).toBeNull();
    expect(list.querySelector("li")!.title).toContain("harness hook");
  });

  it("puts the actions slot before the pane verbs and keeps the verbs inside the bar", () => {
    const { container } = render(
      <TermHeader compact={false} harness="omp" project="demo" phase="live" chips={[]} actions={<button data-testid="a">a</button>}>
        <button data-testid="kb-term-close">Close</button>
      </TermHeader>,
    );
    const actions = q(container, "kb-term-actions")!;
    const close = q(container, "kb-term-close")!;
    expect(actions.compareDocumentPosition(close) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(q(container, "kb-term-bar")!.contains(close)).toBe(true);
    expect(q(container, "kb-term-project")!.textContent).toBe("demo");
  });

  it("keeps the OSC title as its own text-only element, absent when empty", () => {
    const a = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(q(a.container, "kb-term-title")).toBeNull();
    a.unmount();
    const b = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} progTitle="build" />);
    expect(q(b.container, "kb-term-title")!.textContent).toBe("build");
  });
});

describe("TermHeader (compact / phone)", () => {
  const phone = {
    mode: "watch" as const,
    onMode: () => {},
    moreOpen: false,
    onMore: () => {},
  };

  it("PHUI-TERM: renders the ONE title bar: no actions, extra or sub row, only the bar", () => {
    const { container } = render(
      <TermHeader compact harness="claude" project="demo" phase="live" chips={[]} phone={{ ...phone, switcher: <button data-testid="sw" aria-label="Terminals" />, onClose: () => {} }} />,
    );
    const bar = q(container, "kb-term-phone-bar")!;
    expect(bar.className).toContain("kb-term-phone__bar");
    expect(container.children).toHaveLength(1);
    expect(container.querySelector(".kb-term-phone__extra, .kb-term-phone__sub, [data-testid='kb-term-phone-extra']")).toBeNull();
    expect(q(container, "kb-term-phone-title")!.textContent).toBe("demo");
    expect(q(container, "kb-term-state")!.dataset.phase).toBe("live");
    expect(bar.querySelector('[data-testid="sw"]')).not.toBeNull();
  });

  it("the title bar has no text button: every button is icon-only with an aria-label and a title", () => {
    const { container } = render(
      <TermHeader compact harness="claude" phase="live" chips={[]} phone={{ ...phone, switcher: <button data-testid="sw" aria-label="Terminals" title="Terminals" />, onClose: () => {} }} />,
    );
    const buttons = Array.from(container.querySelectorAll("button")).filter((b) => b.dataset.testid !== undefined);
    expect(buttons.map((b) => b.dataset.testid)).toEqual(["sw", "kb-term-phone-mode", "kb-term-phone-more", "kb-term-close"]);
    for (const b of buttons) {
      expect(b.textContent, b.dataset.testid).toBe("");
      expect(b.getAttribute("aria-label"), b.dataset.testid).toBeTruthy();
      expect(b.getAttribute("title"), b.dataset.testid).toBe(b.getAttribute("aria-label"));
    }
    expect(q(container, "kb-term-phone-mode")!.getAttribute("aria-label")).toBe("Read mode");
    expect(q(container, "kb-term-phone-more")!.getAttribute("aria-haspopup")).toBe("dialog");
    expect(q(container, "kb-term-close")!.getAttribute("aria-label")).toBe("Hide panel");
  });

  it("Read keeps ONE name and says its state with aria-pressed; More says it is open with aria-expanded", () => {
    const { container, rerender } = render(<TermHeader compact harness="c" phase="live" chips={[]} phone={phone} />);
    const mode = (): HTMLElement => q(container, "kb-term-phone-mode")!;
    expect(mode().getAttribute("aria-pressed")).toBe("false");
    rerender(<TermHeader compact harness="c" phase="live" chips={[]} phone={{ ...phone, mode: "read", moreOpen: true }} />);
    expect(mode().getAttribute("aria-label")).toBe("Read mode");
    expect(mode().getAttribute("aria-pressed")).toBe("true");
    expect(q(container, "kb-term-phone-more")!.getAttribute("aria-expanded")).toBe("true");
  });

  it("More wears an accent dot (data-cropped) while the grid is cropped", () => {
    const { container, rerender } = render(<TermHeader compact harness="c" phase="live" chips={[]} phone={phone} />);
    expect(q(container, "kb-term-phone-more")!.getAttribute("data-cropped")).toBeNull();
    rerender(<TermHeader compact harness="c" phase="live" chips={[]} phone={{ ...phone, cropped: true }} />);
    expect(q(container, "kb-term-phone-more")!.getAttribute("data-cropped")).toBe("1");
  });

  it("renders nothing without the phone props", () => {
    const { container } = render(<TermHeader compact harness="claude" phase="live" chips={[]} />);
    expect(container.innerHTML).toBe("");
  });
});

describe("VIS2: caption only when it says more than the phase", () => {
  it("a caption equal to the phase is not rendered (the mark is the state: no 'live' word at all)", () => {
    const { container } = render(<TermHeader compact={false} harness="omp" phase="live" caption="live" chips={[]} />);
    expect(q(container, "kb-term-caption")).toBeNull();
    expect(container.textContent?.match(/live/g) ?? []).toHaveLength(0);
  });

  it("a connecting or reconnecting caption that equals its phase still renders (the mark has no word for it)", () => {
    const { container } = render(<TermHeader compact={false} harness="omp" phase="connecting" caption="connecting" chips={[]} />);
    expect(q(container, "kb-term-caption")!.textContent).toBe("connecting");
  });

  it("a different caption (reconnecting, blocked, exit code) still renders", () => {
    const { container } = render(
      <TermHeader compact={false} harness="omp" phase="reconnecting" caption="reconnecting in 3s" chips={[]} />,
    );
    expect(q(container, "kb-term-caption")!.textContent).toBe("reconnecting in 3s");
  });
});

describe("VIS2: width pressure folds Fit / Find / Full screen into More", () => {
  // DK-TERM-A: the More menu always carries these verbs as rows, so a fold only removes the bar's copy.
  const foldable = () => (
    <>
      <button data-testid="kb-term-find-toggle">Find</button>
      <button data-testid="kb-term-fullscreen">Full screen</button>
    </>
  );
  const moreItems = [{ id: "find", label: "Find", onSelect: () => {} }];

  it("nextFolded folds on truncation and unfolds only 48 px past the fold width", () => {
    expect(nextFolded(false, true, 900, 0)).toBe(true);
    expect(nextFolded(false, false, 900, 0)).toBe(false);
    expect(nextFolded(true, false, 900, 900)).toBe(true);
    expect(nextFolded(true, false, 900 + UNFOLD_MARGIN_PX - 1, 900)).toBe(true);
    expect(nextFolded(true, false, 900 + UNFOLD_MARGIN_PX, 900)).toBe(false);
  });

  it("nextFolded unfolds only once the measured verbs fit (never by less than the margin)", () => {
    // folded at 900 with 300 px of verbs: 1100 is past the 48 px margin but the verbs do not fit yet.
    expect(nextFolded(true, false, 1100, 900, 300)).toBe(true);
    expect(nextFolded(true, false, 1199, 900, 300)).toBe(true);
    expect(nextFolded(true, false, 1200, 900, 300)).toBe(false);
    // tiny verbs: the margin is still the floor.
    expect(nextFolded(true, false, 900 + UNFOLD_MARGIN_PX - 1, 900, 10)).toBe(true);
    expect(nextFolded(true, false, 900 + UNFOLD_MARGIN_PX, 900, 10)).toBe(false);
    // unfolded: only truncation matters, the extra arguments are ignored.
    expect(nextFolded(false, true, 5000, 900, 300)).toBe(true);
    expect(nextFolded(false, false, 100, 900, 300)).toBe(false);
  });

  it("verbsWidthOf sums the verbs' boxes and is 0 without a wrapper", () => {
    const bar = document.createElement("div");
    expect(verbsWidthOf(bar, null)).toBe(0);
  });

  it("does not oscillate: fold, small grow stays folded, big grow unfolds with no truncated chip", () => {
    const VERBS = 75; // each of the two verbs
    const NEED = 700; // bar width the chips need with the verbs in the bar
    let barW = 600;
    let fire: () => void = () => {};
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(cb: () => void) {
          fire = cb;
        }
        observe() {}
        disconnect() {}
        unobserve() {}
      },
    );
    const barOf = (el: HTMLElement) => el.closest('[data-testid="kb-term-bar"]') as HTMLElement | null;
    const verbsInBar = (el: HTMLElement) => barOf(el)?.getAttribute("data-folded") !== "1";
    const chipRoom = (el: HTMLElement) => (barW >= (verbsInBar(el) ? NEED : NEED - 2 * VERBS) ? 200 : 100);
    const sw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollWidth");
    const cw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
    const ow = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth");
    Object.defineProperty(HTMLElement.prototype, "scrollWidth", {
      configurable: true,
      get(this: HTMLElement) {
        return this.classList.contains("kb-term__schip") ? 200 : 0;
      },
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get(this: HTMLElement) {
        if (this.classList.contains("kb-term__schip")) return chipRoom(this);
        return this.getAttribute("data-testid") === "kb-term-bar" ? barW : 0;
      },
    });
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
      configurable: true,
      get(this: HTMLElement) {
        return this.tagName === "BUTTON" && this.dataset.testid !== "kb-term-close" ? VERBS : 0;
      },
    });
    const resize = (w: number) => {
      barW = w;
      act(() => fire());
    };
    const truncatedChips = (c: HTMLElement) =>
      Array.from(c.querySelectorAll<HTMLElement>(".kb-term__schip")).some((e) => e.scrollWidth > e.clientWidth);
    try {
      const { container } = render(
        <TermHeader
          compact={false}
          harness="omp"
          phase="live"
          chips={statusChips({ model: "claude-opus-4-8" })}
          moreItems={moreItems}
          foldable={foldable}
        />,
      );
      const bar = q(container, "kb-term-bar")!;
      const find = () => (q(container, "kb-term-find-toggle") ? "bar" : "menu");
      // 600 < 700: the chips are cut, so the verbs fold; with them gone the chips fit.
      expect(find()).toBe("menu");
      expect(bar.getAttribute("data-folded")).toBe("1");
      expect(truncatedChips(container)).toBe(false);
      // A small grow (still short of fold width + both verbs = 750) stays folded: unfolding
      // here would put the verbs back and re-cut the chips.
      resize(660);
      resize(740);
      expect(find()).toBe("menu");
      expect(truncatedChips(container)).toBe(false);
      // A big grow unfolds, and the chips are still whole afterwards (re-measured, stays unfolded).
      resize(760);
      expect(find()).toBe("bar");
      expect(bar.getAttribute("data-folded")).toBeNull();
      expect(truncatedChips(container)).toBe(false);
      // Shrinking again folds again, once.
      resize(650);
      expect(find()).toBe("menu");
    } finally {
      if (sw) Object.defineProperty(HTMLElement.prototype, "scrollWidth", sw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollWidth;
      if (cw) Object.defineProperty(HTMLElement.prototype, "clientWidth", cw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
      if (ow) Object.defineProperty(HTMLElement.prototype, "offsetWidth", ow);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).offsetWidth;
      vi.unstubAllGlobals();
    }
  });

  it("folds the bar's copy of each verb away (the More menu keeps the rows) when a chip is truncated", () => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
        unobserve() {}
      },
    );
    const sw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollWidth");
    const cw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
    Object.defineProperty(HTMLElement.prototype, "scrollWidth", {
      configurable: true,
      get(this: HTMLElement) {
        return this.classList.contains("kb-term__schip") ? 200 : 0;
      },
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get(this: HTMLElement) {
        return this.classList.contains("kb-term__schip") ? 100 : 500;
      },
    });
    try {
      const chips = statusChips({ model: "claude-opus-4-8" });
      const { container } = render(
        <TermHeader compact={false} harness="omp" phase="live" chips={chips} moreItems={moreItems} foldable={foldable}>
          <button data-testid="kb-term-close">Close</button>
        </TermHeader>,
      );
      expect(container.querySelectorAll('[data-testid="kb-term-find-toggle"]')).toHaveLength(0);
      expect(container.querySelectorAll('[data-testid="kb-term-fullscreen"]')).toHaveLength(0);
      expect(q(container, "kb-term-bar")!.getAttribute("data-folded")).toBe("1");
      expect(q(container, "kb-term-bar")!.contains(q(container, "kb-term-more"))).toBe(true);
      expect(q(container, "kb-term-bar")!.contains(q(container, "kb-term-close"))).toBe(true);
      act(() => q(container, "kb-term-more")!.click());
      expect(container.querySelector(".kb-menu__surface")!.textContent).toContain("Find");
    } finally {
      // jsdom defines these on Element.prototype, so without an own descriptor the override is deleted.
      if (sw) Object.defineProperty(HTMLElement.prototype, "scrollWidth", sw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollWidth;
      if (cw) Object.defineProperty(HTMLElement.prototype, "clientWidth", cw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
      vi.unstubAllGlobals();
    }
  });

  it("without truncation the verbs stay in the bar", () => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
        unobserve() {}
      },
    );
    try {
      const { container } = render(
        <TermHeader compact={false} harness="omp" phase="live" chips={statusChips({ model: "m" })} moreItems={moreItems} foldable={foldable} />,
      );
      const find = q(container, "kb-term-find-toggle")!;
      expect(q(container, "kb-term-bar")!.contains(find)).toBe(true);
      expect(q(container, "kb-term-bar")!.getAttribute("data-folded")).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("DK-TERM-A: the More menu, Find slot and rail toggle", () => {
  it("More is a Menu button (no <details>): aria-haspopup, opens a role=menu with the rows, End as a danger row", () => {
    const sel = vi.fn();
    const { container } = render(
      <TermHeader
        compact={false}
        harness="omp"
        phase="live"
        chips={[]}
        moreItems={[
          { id: "find", label: "Find", onSelect: () => {} },
          { rule: true },
          { id: "end", label: "End", tone: "danger", onSelect: sel, attrs: { "data-testid": "kb-term-end" } },
        ]}
      />,
    );
    expect(container.querySelector("details")).toBeNull();
    const more = q(container, "kb-term-more")!;
    expect(more.tagName).toBe("BUTTON");
    expect(more.getAttribute("aria-label")).toBe("More");
    expect(more.getAttribute("aria-haspopup")).toBe("menu");
    expect(container.querySelector('[role="menu"]')).toBeNull();
    act(() => more.click());
    expect(container.querySelector('[role="menu"]')).not.toBeNull();
    const end = q(container, "kb-term-end")!;
    expect(end.className).toContain("kb-menu__item--danger");
    act(() => end.click());
    expect(sel).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[role="menu"]')).toBeNull();
  });

  it("no moreItems means no More button", () => {
    const { container } = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(q(container, "kb-term-more")).toBeNull();
  });

  it("the find slot renders inside the bar", () => {
    const { container } = render(
      <TermHeader compact={false} harness="omp" phase="live" chips={[]} find={<input data-testid="kb-term-find-input" />} />,
    );
    expect(q(container, "kb-term-bar")!.contains(q(container, "kb-term-find-input"))).toBe(true);
  });

  it("the readouts are rendered hidden and never as visible bar text", () => {
    const { container } = render(
      <TermHeader compact={false} harness="omp" phase="live" chips={[]} readouts={<span data-testid="kb-term-grid">201x48</span>} />,
    );
    expect(q(container, "kb-term-readouts")!.hidden).toBe(true);
    expect(q(container, "kb-term-grid")!.textContent).toBe("201x48");
  });

  const withToggle = (open: boolean, toggle: () => void, compact = false) =>
    render(
      <TermRailContext.Provider value={{ termId: "t", harness: "omp", railToggle: { open, toggle, controlsId: "r1-rail" } }}>
        <TermHeader
          compact={compact}
          harness="omp"
          phase="live"
          chips={[]}
          phone={compact ? { mode: "watch", onMode: () => {}, moreOpen: false, onMore: () => {} } : undefined}
        />
      </TermRailContext.Provider>,
    );

  it("the rail toggle is drawn iff the context provides it: its name, aria-expanded and aria-controls follow the rail", () => {
    const toggle = vi.fn();
    const a = withToggle(true, toggle);
    const btn = q(a.container, "term-rail-toggle")!;
    expect(btn.getAttribute("aria-label")).toBe("Hide panels");
    expect(btn.getAttribute("aria-expanded")).toBe("true");
    expect(btn.getAttribute("aria-controls")).toBe("r1-rail");
    expect(btn.textContent).toBe("");
    expect(q(a.container, "kb-term-bar")!.contains(btn)).toBe(true);
    act(() => btn.click());
    expect(toggle).toHaveBeenCalledTimes(1);
    a.unmount();
    const b = withToggle(false, toggle);
    expect(q(b.container, "term-rail-toggle")!.getAttribute("aria-label")).toBe("Show panels");
    expect(q(b.container, "term-rail-toggle")!.getAttribute("aria-expanded")).toBe("false");
    b.unmount();
    const none = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(q(none.container, "term-rail-toggle")).toBeNull();
  });

  it("the phone header never draws the toggle, even when a context offers one", () => {
    const { container } = withToggle(true, () => {}, true);
    expect(q(container, "term-rail-toggle")).toBeNull();
  });

  it("the compact header is exactly the phone title bar: DOM-string equal, no wrapper, no desktop control", () => {
    const phone = { mode: "watch" as const, onMode: () => {}, moreOpen: false, onMore: () => {} };
    const props = { harness: "claude", project: "demo", phase: "live", chips: statusChips({ model: "m" }) };
    const viaHeader = renderToString(<TermHeader compact {...props} phone={phone} moreItems={[{ id: "x", label: "x", onSelect: () => {} }]} find={<i />} />);
    const direct = renderToString(<PhoneTitleBar {...props} {...phone} />);
    expect(viaHeader).toBe(direct);
    expect(viaHeader).not.toContain("kb-term__bar");
    expect(viaHeader).not.toContain("kb-menu");
  });
});
