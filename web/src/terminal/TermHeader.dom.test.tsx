// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TermHeader, nextFolded, UNFOLD_MARGIN_PX, verbsWidthOf } from "./TermHeader";
import { statusChips } from "./statusChips";

afterEach(cleanup);

const q = (c: HTMLElement, id: string): HTMLElement | null => c.querySelector(`[data-testid="${id}"]`);

describe("TermHeader (desktop)", () => {
  it("renders a dot and the phase word with data-phase for every phase", () => {
    for (const phase of ["connecting", "live", "reconnecting", "ended"]) {
      const { container, unmount } = render(<TermHeader compact={false} harness="omp" phase={phase} chips={[]} />);
      const state = q(container, "kb-term-state")!;
      expect(state.dataset.phase).toBe(phase);
      expect(state.textContent).toBe(phase);
      expect(state.querySelector(".kb-term__dot")).not.toBeNull();
      unmount();
    }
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
  it("a caption equal to the phase is not rendered (one 'live' in the bar)", () => {
    const { container } = render(<TermHeader compact={false} harness="omp" phase="live" caption="live" chips={[]} />);
    expect(q(container, "kb-term-caption")).toBeNull();
    expect(container.textContent?.match(/live/g)).toHaveLength(1);
  });

  it("a different caption (reconnecting, blocked, exit code) still renders", () => {
    const { container } = render(
      <TermHeader compact={false} harness="omp" phase="reconnecting" caption="reconnecting in 3s" chips={[]} />,
    );
    expect(q(container, "kb-term-caption")!.textContent).toBe("reconnecting in 3s");
  });
});

describe("VIS2: width pressure folds Fit / Find / Full screen into More", () => {
  const foldable = (placement: "bar" | "menu") => (
    <>
      <button data-testid="kb-term-find-toggle" data-placement={placement}>
        Find
      </button>
      <button data-testid="kb-term-fullscreen" data-placement={placement}>
        Full screen
      </button>
    </>
  );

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
          more={<span>readouts</span>}
          foldable={foldable}
        />,
      );
      const bar = q(container, "kb-term-bar")!;
      const find = () => q(container, "kb-term-find-toggle")!.getAttribute("data-placement");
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

  it("renders each folded verb once, inside the More body, when a chip is truncated", () => {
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
        <TermHeader compact={false} harness="omp" phase="live" chips={chips} more={<span>readouts</span>} foldable={foldable}>
          <button data-testid="kb-term-close">Close</button>
        </TermHeader>,
      );
      const body = container.querySelector(".kb-term__more-body")!;
      expect(container.querySelectorAll('[data-testid="kb-term-find-toggle"]')).toHaveLength(1);
      expect(container.querySelectorAll('[data-testid="kb-term-fullscreen"]')).toHaveLength(1);
      expect(body.querySelector('[data-testid="kb-term-find-toggle"]')!.getAttribute("data-placement")).toBe("menu");
      expect(body.querySelector('[data-testid="kb-term-fullscreen"]')).not.toBeNull();
      expect(q(container, "kb-term-bar")!.contains(q(container, "kb-term-close"))).toBe(true);
      expect(body.contains(q(container, "kb-term-close"))).toBe(false);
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
        <TermHeader compact={false} harness="omp" phase="live" chips={statusChips({ model: "m" })} more={<span>x</span>} foldable={foldable} />,
      );
      const find = q(container, "kb-term-find-toggle")!;
      expect(find.getAttribute("data-placement")).toBe("bar");
      expect(container.querySelector(".kb-term__more-body")!.contains(find)).toBe(false);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
