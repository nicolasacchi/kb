// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const h = vi.hoisted(() => ({
  named: null as { title: string; source: string; run: string | null } | null,
  askedFor: [] as string[],
  remember: vi.fn(),
}));
vi.mock("./useTermTitle", () => ({
  useTermTitle: (id: string) => {
    h.askedFor.push(id);
    return h.named;
  },
}));
vi.mock("./hub/termPrefs", () => ({ rememberOscTitle: h.remember }));

import { TermHeader, barMark, nextFolded, sameTitle, UNFOLD_MARGIN_PX, verbsWidthOf } from "./TermHeader";
import { statusChips } from "./statusChips";
import { PhoneTitleBar } from "./phone/PhoneTitleBar";
import { TermRailContext } from "./rail/context";

afterEach(() => {
  cleanup();
  h.named = null;
  h.askedFor = [];
  h.remember.mockClear();
});

const q = (c: HTMLElement, id: string): HTMLElement | null => c.querySelector(`[data-testid="${id}"]`);

/** Where the app mounts a header: in a terminal shell (the rail context) under the query client. */
const QC = new QueryClient();
type Binding = { sid?: string; presumed?: boolean };
const inShell = (ui: React.ReactElement, termId = "t1", binding: Binding = {}): React.ReactElement => (
  <QueryClientProvider client={QC}>
    <TermRailContext.Provider value={{ termId, harness: "omp", ...binding }}>{ui}</TermRailContext.Provider>
  </QueryClientProvider>
);

describe("TermHeader (desktop)", () => {
  it("TERMUI: the state is a StateMark with data-phase for every phase; every run state says its word, a connection phase stays a bare mark", () => {
    const expected: Record<string, [string, string]> = {
      connecting: ["idle", ""],
      live: ["idle", "idle"],
      reconnecting: ["idle", ""],
      ended: ["ended", "ended"],
      expired: ["ended", "ended"],
    };
    for (const [phase, [mark, word]] of Object.entries(expected)) {
      const { container, unmount } = render(<TermHeader compact={false} harness="omp" phase={phase} chips={[]} />);
      const state = q(container, "kb-term-state")!;
      expect(state.dataset.phase).toBe(phase);
      expect(state.dataset.mark, phase).toBe(mark);
      expect(state.title).toBe(phase);
      expect(state.querySelector('[role="img"]')!.getAttribute("data-state"), phase).toBe(mark);
      expect(state.textContent, phase).toBe(word);
      expect(state.querySelector(".kb-term__state-word")?.textContent ?? "", phase).toBe(word);
      expect(state.querySelector(".kb-term__dot")).toBeNull();
      unmount();
    }
  });

  it("TERMUI: a state that says its word is announced once (the mark is hidden from assistive tech)", () => {
    const idle = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(q(idle.container, "kb-term-state")!.querySelector('[role="img"]')!.closest('[aria-hidden="true"]')).not.toBeNull();
    idle.unmount();
    // A connection phase has no word: its mark keeps the accessible name.
    const connecting = render(<TermHeader compact={false} harness="omp" phase="connecting" chips={[]} />);
    expect(q(connecting.container, "kb-term-state")!.querySelector('[role="img"]')!.closest('[aria-hidden="true"]')).toBeNull();
  });

  it("TERMUI: working and needs-you marks, each with its word (needs wins)", () => {
    const working = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} working />);
    expect(q(working.container, "kb-term-state")!.querySelector('[role="img"]')!.getAttribute("data-state")).toBe("working");
    expect(q(working.container, "kb-term-state")!.textContent).toBe("working");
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

  it("TERMUI: a bar outside a terminal shell (no terminal id) never reads the shared caches", () => {
    h.named = { title: "Fix the login form", source: "derived", run: "working" };
    const { container } = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(h.askedFor).toEqual([]);
    expect(q(container, "kb-term-name")).toBeNull();
    expect(q(container, "kb-term-harness")!.textContent).toBe("omp");
  });

  it("TERMUI: a header with a terminal id but no query client has no shared caches to read: it renders from its props", () => {
    h.named = { title: "Fix the login form", source: "derived", run: "working" };
    const { container } = render(
      <TermRailContext.Provider value={{ termId: "t1", harness: "omp" }}>
        <TermHeader compact={false} harness="omp" project="demo" phase="live" chips={[]} />
      </TermRailContext.Provider>,
    );
    expect(h.askedFor).toEqual([]);
    expect(q(container, "kb-term-name")).toBeNull();
    expect(q(container, "kb-term-project")!.textContent).toBe("demo");
    expect(q(container, "kb-term-state")!.textContent).toBe("idle");
  });
});

describe("TERMUI: the automatic name leads the bar", () => {
  const inRail = (ui: React.ReactElement, termId = "t1") => render(inShell(ui, termId));

  // One source of truth with the rows, the rail marks and the strip: on a live terminal the pill
  // shows the shared row's run state; the panel's own flags only speak when there is no row.
  const pill = (run: string | null, props: { phase?: string; working?: boolean; needsYou?: boolean } = {}): [string | undefined, string | null] => {
    h.named = run === null ? null : { title: "demo", source: "fallback", run };
    const { phase = "live", ...flags } = props;
    const { container, unmount } = inRail(<TermHeader compact={false} harness="omp" phase={phase} chips={[]} {...flags} />);
    const state = q(container, "kb-term-state")!;
    const out: [string | undefined, string | null] = [state.dataset.mark, state.textContent];
    unmount();
    return out;
  };

  it("the row says working while the panel does not: the pill says working, like the rail mark", () => {
    expect(pill("working")).toEqual(["working", "working"]);
    expect(pill("working", { working: false })).toEqual(["working", "working"]);
  });

  it("every run state of the row shows on a live terminal, also over a stale working flag", () => {
    expect(pill("needs")).toEqual(["needs", "needs you"]);
    expect(pill("stalled")).toEqual(["stalled", "stalled"]);
    expect(pill("starting")).toEqual(["starting", "starting"]);
    expect(pill("idle")).toEqual(["idle", "idle"]);
    expect(pill("idle", { working: true })).toEqual(["idle", "idle"]);
  });

  it("without a row the panel's own flags decide", () => {
    expect(pill(null, { working: true })).toEqual(["working", "working"]);
    expect(pill(null)).toEqual(["idle", "idle"]);
    expect(pill(null, { needsYou: true })).toEqual(["needs", "needs you"]);
  });

  it("the panel's needs-you signal wins over the row (it is the freshest), and so does a blocked phase", () => {
    expect(pill("working", { needsYou: true })).toEqual(["needs", "needs you"]);
    expect(pill("idle", { needsYou: true, working: true })).toEqual(["needs", "needs you"]);
    expect(pill("working", { phase: "blocked" })).toEqual(["needs", "needs you"]);
  });

  it("ended and connection phases come from the stream, whatever the row says; the stream also decides when a terminal has ended", () => {
    expect(pill("working", { phase: "ended" })).toEqual(["ended", "ended"]);
    expect(pill("working", { phase: "expired" })).toEqual(["ended", "ended"]);
    expect(pill("working", { phase: "connecting" })).toEqual(["idle", ""]);
    expect(pill("needs", { phase: "reconnecting" })).toEqual(["idle", ""]);
    // The list can run ahead of the stream: a row that already says ended does not end a live pane.
    expect(pill("ended", { working: true })).toEqual(["working", "working"]);
    expect(pill("ended")).toEqual(["idle", "idle"]);
  });

  it("barMark is that rule as a pure function", () => {
    expect(barMark("live", false, false, "working")).toBe("working");
    expect(barMark("live", false, true, null)).toBe("working");
    expect(barMark("live", true, false, "working")).toBe("needs");
    expect(barMark("ended", false, true, "working")).toBe("ended");
    expect(barMark("connecting", false, false, "working")).toBe("idle");
  });

  it("a caption that repeats the word the ROW gave the pill is not rendered either", () => {
    h.named = { title: "demo", source: "fallback", run: "working" };
    const { container } = inRail(<TermHeader compact={false} harness="omp" phase="live" caption="working" chips={[]} />);
    expect(q(container, "kb-term-state")!.textContent).toBe("working");
    expect(q(container, "kb-term-caption")).toBeNull();
  });

  it("shows the name first, with the full name as its tooltip, ahead of the harness/project heading", () => {
    h.named = { title: "Fix the login form", source: "derived", run: "working" };
    const { container } = inRail(<TermHeader compact={false} harness="omp" project="demo" phase="live" chips={[]} working />);
    const name = q(container, "kb-term-name")!;
    expect(name.textContent).toBe("Fix the login form");
    expect(name.title).toBe("Fix the login form");
    // A right-to-left name is cut at its end, not at its beginning.
    expect(name.getAttribute("dir")).toBe("auto");
    expect(q(container, "kb-term-bar")!.firstElementChild).toBe(name);
    const harness = q(container, "kb-term-harness")!;
    expect(harness.textContent).toBe("omp");
    expect(q(container, "kb-term-project")!.textContent).toBe("demo");
    expect(name.compareDocumentPosition(harness) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(harness.compareDocumentPosition(q(container, "kb-term-state")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The name is read for the terminal this header sits in.
    expect(h.askedFor).toContain("t1");
  });

  it("shows no name while the terminal has none of its own (fallback) or no row at all", () => {
    h.named = { title: "demo", source: "fallback", run: "idle" };
    const a = inRail(<TermHeader compact={false} harness="omp" project="demo" phase="live" chips={[]} />);
    expect(q(a.container, "kb-term-name")).toBeNull();
    expect(q(a.container, "kb-term-bar")!.firstElementChild!.contains(q(a.container, "kb-term-harness"))).toBe(true);
    a.unmount();
    h.named = null;
    const b = inRail(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(q(b.container, "kb-term-name")).toBeNull();
  });

  it("hides the program title when it says what the name says (status glyph and case aside), and keeps it otherwise", () => {
    h.named = { title: "Fix the login form", source: "osc", run: "working" };
    const same = inRail(<TermHeader compact={false} harness="omp" phase="live" chips={[]} progTitle={"\u2733 fix the Login form"} />);
    expect(q(same.container, "kb-term-name")!.textContent).toBe("Fix the login form");
    expect(q(same.container, "kb-term-title")).toBeNull();
    same.unmount();
    h.named = { title: "release box", source: "label", run: "working" };
    const other = inRail(<TermHeader compact={false} harness="omp" phase="live" chips={[]} progTitle={"\u2733 Fix the login form"} />);
    expect(q(other.container, "kb-term-name")!.textContent).toBe("release box");
    expect(q(other.container, "kb-term-title")!.textContent).toBe("\u2733 Fix the login form");
  });

  it("a name cut short from the program title hides it too, and the tooltip keeps the whole title", () => {
    h.named = { title: "Rewrite the importer so that it streams\u2026", source: "osc", run: "working" };
    const prog = "\u2733 Rewrite the importer so that it streams rows instead of loading them";
    const { container } = inRail(<TermHeader compact={false} harness="omp" phase="live" chips={[]} progTitle={prog} />);
    expect(q(container, "kb-term-title")).toBeNull();
    expect(q(container, "kb-term-name")!.title).toBe("Rewrite the importer so that it streams rows instead of loading them");
  });

  it("sameTitle compares past leading glyphs and case, and never matches a different title", () => {
    expect(sameTitle("Build", "\u2733  build")).toBe(true);
    expect(sameTitle("Build", "\u2733 build the docs")).toBe(false);
    expect(sameTitle("Build the\u2026", "build the docs")).toBe(true);
    expect(sameTitle("\u2026", "anything")).toBe(false);
  });
});

describe("TERMUI: the fold is measured again when the name or the program title takes room", () => {
  const foldable = () => <button data-testid="kb-term-find-toggle">Find</button>;
  const moreItems = [{ id: "find", label: "Find", onSelect: () => {} }];
  // ONE array for every render: the fold's own effect re-runs on a new chips array, which would hide the bug.
  const chips = statusChips({ model: "claude-opus-4-8" });
  const ui = (progTitle?: string) =>
    inShell(<TermHeader compact={false} harness="omp" phase="live" chips={chips} moreItems={moreItems} foldable={foldable} progTitle={progTitle} />);
  const where = (c: HTMLElement) => (q(c, "kb-term-find-toggle") ? "bar" : "menu");

  /**
   * jsdom has no layout: `client(el)` says how wide a chip or the name's text box is drawn (the
   * content is always 200 wide). The bar is 600 wide and no ResizeObserver ever fires, so only the
   * header's own triggers can measure.
   */
  function withLayout(client: (el: HTMLElement) => number, run: () => void): void {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
        unobserve() {}
      },
    );
    const measured = (el: HTMLElement) => el.classList.contains("kb-term__schip") || el.classList.contains("kb-term__name-text");
    const sw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollWidth");
    const cw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
    Object.defineProperty(HTMLElement.prototype, "scrollWidth", {
      configurable: true,
      get(this: HTMLElement) {
        return measured(this) ? 200 : 0;
      },
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get(this: HTMLElement) {
        return measured(this) ? client(this) : 600;
      },
    });
    try {
      run();
    } finally {
      if (sw) Object.defineProperty(HTMLElement.prototype, "scrollWidth", sw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollWidth;
      if (cw) Object.defineProperty(HTMLElement.prototype, "clientWidth", cw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
      vi.unstubAllGlobals();
    }
  }
  const barOf = (el: HTMLElement) => el.closest('[data-testid="kb-term-bar"]')!;

  it("a name that appears and squeezes a chip folds the verbs, with no resize and no chip change", () => {
    // The chip is whole until a name shares the bar with it.
    const client = (el: HTMLElement) => (el.classList.contains("kb-term__schip") && barOf(el).querySelector(".kb-term__name") ? 100 : 200);
    withLayout(client, () => {
      const { container, rerender } = render(ui());
      expect(where(container)).toBe("bar");
      h.named = { title: "Fix the login form", source: "derived", run: "idle" };
      rerender(ui());
      expect(q(container, "kb-term-name")).not.toBeNull();
      expect(where(container)).toBe("menu");
      expect(q(container, "kb-term-bar")!.getAttribute("data-folded")).toBe("1");
    });
  });

  it("a name that changes is measured again", () => {
    // Only the long name squeezes the chip.
    const client = (el: HTMLElement) =>
      el.classList.contains("kb-term__schip") && (barOf(el).querySelector(".kb-term__name")?.textContent ?? "").length > 10 ? 100 : 200;
    withLayout(client, () => {
      h.named = { title: "Fix it", source: "derived", run: "idle" };
      const { container, rerender } = render(ui());
      expect(where(container)).toBe("bar");
      h.named = { title: "Fix the login form and the signup form", source: "derived", run: "idle" };
      rerender(ui());
      expect(where(container)).toBe("menu");
    });
  });

  it("a program title that appears is measured too", () => {
    const client = (el: HTMLElement) => (el.classList.contains("kb-term__schip") && barOf(el).querySelector(".kb-term__progtitle") ? 100 : 200);
    withLayout(client, () => {
      const { container, rerender } = render(ui());
      expect(where(container)).toBe("bar");
      rerender(ui("\u2733 Wire the mini rail"));
      expect(where(container)).toBe("menu");
    });
  });

  it("a name that is itself cut for lack of room folds the verbs (the chips are whole)", () => {
    const client = (el: HTMLElement) => (el.classList.contains("kb-term__name-text") ? 100 : 200);
    withLayout(client, () => {
      h.named = { title: "Fix the login form", source: "derived", run: "idle" };
      const { container } = render(ui());
      expect(where(container)).toBe("menu");
    });
  });
});

describe("TERMUI: the program title is remembered per terminal", () => {
  const phoneProps = { mode: "watch" as const, onMode: () => {}, moreOpen: false, onMore: () => {} };
  const tree = (termId: string, compact: boolean, progTitle: string | undefined, binding: Binding) =>
    inShell(
      <TermHeader compact={compact} harness="omp" phase="live" chips={[]} progTitle={progTitle} phone={compact ? phoneProps : undefined} />,
      termId,
      binding,
    );
  const mountIn = (termId: string, compact: boolean, progTitle?: string, binding: Binding = {}) =>
    render(tree(termId, compact, progTitle, binding));

  it("desktop: remembers the title under the terminal id with its verified session, and again when it changes", () => {
    const { rerender } = mountIn("t1", false, "\u2733 Fix the login form", { sid: "s-1" });
    expect(h.remember.mock.calls).toEqual([["t1", "\u2733 Fix the login form", "s-1"]]);
    rerender(tree("t1", false, "Write the tests", { sid: "s-1" }));
    expect(h.remember.mock.calls[1]).toEqual(["t1", "Write the tests", "s-1"]);
    expect(h.remember).toHaveBeenCalledTimes(2);
  });

  it("a presumed binding (the server's folder guess) vouches for nothing: the session id passed is null", () => {
    mountIn("t1", false, "Deploy", { sid: "s-guess", presumed: true });
    expect(h.remember.mock.calls).toEqual([["t1", "Deploy", null]]);
  });

  it("a terminal with no session bound yet passes no session id, and the title is stamped once one is verified", () => {
    const { rerender } = mountIn("t1", false, "Deploy");
    expect(h.remember.mock.calls).toEqual([["t1", "Deploy", undefined]]);
    // The guess is confirmed, or a first beat binds the session: same title, now with its session.
    rerender(tree("t1", false, "Deploy", { sid: "s-1", presumed: true }));
    rerender(tree("t1", false, "Deploy", { sid: "s-1" }));
    expect(h.remember.mock.calls.slice(1)).toEqual([
      ["t1", "Deploy", null],
      ["t1", "Deploy", "s-1"],
    ]);
  });

  it("phone (compact): remembers it too", () => {
    mountIn("t2", true, "Deploy", { sid: "s-2" });
    expect(h.remember.mock.calls).toEqual([["t2", "Deploy", "s-2"]]);
  });

  it("is remembered without a query client as well (the store is the browser's, not the cache's)", () => {
    render(
      <TermRailContext.Provider value={{ termId: "t3", harness: "omp", sid: "s-3" }}>
        <TermHeader compact harness="omp" phase="live" chips={[]} progTitle="Deploy" phone={phoneProps} />
      </TermRailContext.Provider>,
    );
    expect(h.remember.mock.calls).toEqual([["t3", "Deploy", "s-3"]]);
    expect(h.askedFor).toEqual([]);
  });

  it("remembers nothing without a title or outside a terminal", () => {
    mountIn("t1", false).unmount();
    mountIn("", false, "Deploy").unmount();
    render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} progTitle="Deploy" />);
    expect(h.remember).not.toHaveBeenCalled();
  });
});

describe("TermHeader (compact / phone)", () => {
  const phone = {
    mode: "watch" as const,
    onMode: () => {},
    moreOpen: false,
    onMore: () => {},
  };

  describe("TERMUI: the phone bar's title is the automatic name", () => {
    const chips = statusChips({ model: "opus" });
    const bar = () => render(inShell(<TermHeader compact harness="claude" project="demo" phase="live" chips={chips} phone={phone} />, "t1"));

    it("shows the terminal's automatic name in the project's place; the harness stays and the project is not shown", () => {
      h.named = { title: "Fix the login form", source: "derived", run: "working" };
      const { container } = bar();
      expect(h.askedFor).toContain("t1");
      expect(q(container, "kb-term-phone-title")!.textContent).toBe("Fix the login form");
      expect(q(container, "kb-term-phone-line")!.textContent).toBe("claude \u00b7 opus");
      expect(q(container, "kb-term-phone-bar")!.textContent).not.toContain("demo");
    });

    it("shows the project while the terminal has no name of its own (the fallback) or no row at all", () => {
      h.named = { title: "demo", source: "fallback", run: "idle" };
      const a = bar();
      expect(q(a.container, "kb-term-phone-title")!.textContent).toBe("demo");
      expect(q(a.container, "kb-term-phone-line")!.textContent).toBe("claude \u00b7 opus");
      a.unmount();
      h.named = { title: "starting\u2026", source: "fallback", run: "starting" };
      const b = bar();
      expect(q(b.container, "kb-term-phone-title")!.textContent).toBe("demo");
      b.unmount();
      h.named = null;
      const c = bar();
      expect(q(c.container, "kb-term-phone-title")!.textContent).toBe("demo");
    });

    it("follows the name as it changes, and it is still ONE bar with no extra element", () => {
      h.named = { title: "Fix the login form", source: "osc", run: "working" };
      const { container, rerender } = bar();
      h.named = { title: "Write the tests", source: "osc", run: "working" };
      rerender(inShell(<TermHeader compact harness="claude" project="demo" phase="live" chips={chips} phone={phone} />, "t1"));
      expect(q(container, "kb-term-phone-title")!.textContent).toBe("Write the tests");
      expect(container.children).toHaveLength(1);
      expect(container.querySelectorAll('[data-testid="kb-term-phone-title"]')).toHaveLength(1);
    });
  });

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
  it("a caption equal to the phase is not rendered (the pill is the state: no 'live' word at all)", () => {
    const { container } = render(<TermHeader compact={false} harness="omp" phase="live" caption="live" chips={[]} />);
    expect(q(container, "kb-term-caption")).toBeNull();
    expect(container.textContent?.match(/live/g) ?? []).toHaveLength(0);
  });

  it("a caption that repeats the pill's own word is not rendered (working, idle, needs you, ended)", () => {
    const cases: Array<[string, string, { working?: boolean; needsYou?: boolean }]> = [
      ["live", "working", { working: true }],
      ["live", "idle", {}],
      ["live", "needs you", { needsYou: true }],
      ["ended", "ended", {}],
      ["expired", "expired", {}],
    ];
    for (const [phase, caption, flags] of cases) {
      const { container, unmount } = render(<TermHeader compact={false} harness="omp" phase={phase} caption={caption} chips={[]} {...flags} />);
      expect(q(container, "kb-term-caption"), `${phase}/${caption}`).toBeNull();
      unmount();
    }
    // A word the pill does NOT show is still text: an idle terminal whose caption says working.
    const { container } = render(<TermHeader compact={false} harness="omp" phase="live" caption="working" chips={[]} />);
    expect(q(container, "kb-term-caption")!.textContent).toBe("working");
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
