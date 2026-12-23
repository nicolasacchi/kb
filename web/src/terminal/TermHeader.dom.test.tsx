// @vitest-environment jsdom
import { act, cleanup, render, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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

import { TermHeader, barMark, sameTitle, type BarAct } from "./TermHeader";
import { statusChips } from "./statusChips";
import { PhoneTitleBar } from "./phone/PhoneTitleBar";
import { TermRailContext } from "./rail/context";
import { FindNote } from "./FindNote";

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

  it("the terminal's name is the page's level-one heading; a terminal with no name yet is headed by its harness", () => {
    h.named = { title: "Fix the login form", source: "derived", run: "working" };
    const named = render(inShell(<TermHeader compact={false} harness="omp" project="demo" phase="live" chips={[]} />));
    const head = within(named.container).getByRole("heading", { level: 1 });
    expect(head).toBe(q(named.container, "kb-term-name"));
    expect(head.textContent).toBe("Fix the login form");
    expect(within(named.container).getAllByRole("heading")).toHaveLength(1);
    named.unmount();
    h.named = null;
    const bare = render(<TermHeader compact={false} harness="omp" phase="live" chips={[]} />);
    expect(q(bare.container, "kb-term-name")).toBeNull();
    expect(within(bare.container).getByRole("heading", { level: 1 })).toBe(q(bare.container, "kb-term-harness"));
    expect(within(bare.container).getAllByRole("heading")).toHaveLength(1);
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

  it("puts the actions slot before Close and keeps both inside the bar", () => {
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

describe("TERMUI: the icon toolbar", () => {
  const noop = (): void => {};
  /** Everything the panel can offer at once. */
  const everything = (over: Partial<Record<string, Partial<BarAct>>> = {}): BarAct[] =>
    (["conversation", "fit", "release", "fontDown", "fontUp", "find", "expand", "fullscreen", "end"] as const).map((id) => ({ id, onClick: noop, ...over[id] }));
  const moreItems = [{ id: "find", label: "Find", onSelect: noop }];
  /** The host's slot as the terminal page fills it: the Commands button and the switcher. */
  const slot = (
    <>
      <button data-testid="kb-term-commands-btn" data-bar-verb="commands" aria-label="Commands" />
      <button data-testid="kb-term-switcher-btn" data-bar-verb="terminals" aria-label="Terminals" />
    </>
  );
  const full = (bar: BarAct[], withSlot = true) => (
    <TermRailContext.Provider value={{ termId: "", harness: "omp", railToggle: { open: true, toggle: noop, controlsId: "r1" } }}>
      <TermHeader compact={false} harness="omp" phase="live" chips={[]} bar={bar} moreItems={moreItems} actions={withSlot ? slot : undefined}>
        <button data-testid="kb-term-close" aria-label="Close" />
      </TermHeader>
    </TermRailContext.Provider>
  );
  const groups = (c: HTMLElement): Record<string, string[]> =>
    Object.fromEntries(
      Array.from(c.querySelectorAll<HTMLElement>(".kb-term__tgroup")).map((g) => [
        g.dataset.group!,
        Array.from(g.querySelectorAll("button")).map((b) => b.getAttribute("aria-label") ?? ""),
      ]),
    );

  it("draws every offered verb as an icon button, grouped view / grid / text / tools / window / end, then More and Close", () => {
    const { container } = render(full(everything()));
    expect(groups(container)).toEqual({
      view: ["Conversation"],
      grid: ["Fit to window", "Release grid"],
      text: ["Smaller text", "Larger text"],
      tools: ["Commands", "Terminals", "Find", "Expand output"],
      window: ["Full screen", "Hide panels"],
      end: ["End"],
      tail: ["More", "Close"],
    });
    // The groups are named for assistive tech, inside one named toolbar group.
    const tools = q(container, "kb-term-tools")!;
    expect(tools.getAttribute("aria-label")).toBe("Terminal actions");
    expect(Array.from(tools.querySelectorAll(".kb-term__tgroup")).map((g) => g.getAttribute("aria-label"))).toEqual([
      "View",
      "Grid",
      "Text",
      "Tools",
      "Window",
      "End",
      "Menu and close",
    ]);
    expect(q(container, "kb-term-bar")!.contains(tools)).toBe(true);
  });

  it("every icon has its accessible name, a tooltip and no text; the older buttons keep their test ids", () => {
    const { container } = render(full(everything()));
    const ids: Record<string, string> = {
      "kb-term-bar-conversation": "Conversation",
      "kb-term-fit": "Fit to window",
      "kb-term-release": "Release grid",
      "kb-term-bar-fontDown": "Smaller text",
      "kb-term-bar-fontUp": "Larger text",
      "kb-term-find-toggle": "Find",
      "kb-term-bar-expand": "Expand output",
      "kb-term-fullscreen": "Full screen",
      "kb-term-bar-end": "End",
      "term-rail-toggle": "Hide panels",
      "kb-term-more": "More",
    };
    for (const [id, name] of Object.entries(ids)) {
      const b = q(container, id)!;
      expect(b.tagName, id).toBe("BUTTON");
      expect(b.getAttribute("aria-label"), id).toBe(name);
      // The tooltip is the name, or starts with it (Conversation adds what it opens).
      expect(b.getAttribute("title")!.startsWith(name), id).toBe(true);
      expect(b.textContent, id).toBe("");
      expect(b.querySelector("svg"), id).not.toBeNull();
      expect(b.className, id).toContain("kb-term__vbtn");
    }
  });

  it("a toggle says its state with aria-pressed; a plain action has none; Full screen on is Exit full screen with its own icon", () => {
    const off = render(full(everything({ conversation: { pressed: false }, find: { pressed: false }, fullscreen: { pressed: false } })));
    for (const id of ["kb-term-bar-conversation", "kb-term-find-toggle", "kb-term-fullscreen"]) {
      expect(q(off.container, id)!.getAttribute("aria-pressed"), id).toBe("false");
    }
    for (const id of ["kb-term-fit", "kb-term-release", "kb-term-bar-fontDown", "kb-term-bar-fontUp", "kb-term-bar-expand", "kb-term-bar-end"]) {
      expect(q(off.container, id)!.hasAttribute("aria-pressed"), id).toBe(false);
    }
    const offIcon = q(off.container, "kb-term-fullscreen")!.innerHTML;
    off.unmount();
    const on = render(full(everything({ conversation: { pressed: true }, find: { pressed: true }, fullscreen: { pressed: true } })));
    for (const id of ["kb-term-bar-conversation", "kb-term-find-toggle", "kb-term-fullscreen"]) {
      expect(q(on.container, id)!.getAttribute("aria-pressed"), id).toBe("true");
    }
    const fs = q(on.container, "kb-term-fullscreen")!;
    expect(fs.getAttribute("aria-label")).toBe("Exit full screen");
    expect(fs.getAttribute("title")).toBe("Exit full screen");
    expect(fs.innerHTML).not.toBe(offIcon);
  });

  it("a disabled verb is a disabled button whose tooltip says why; an enabled one may say what it does; a shortcut is shown", () => {
    const { container } = render(
      full(
        everything({
          conversation: { disabled: true, reason: "Not available while a full-screen program runs" },
          fit: { disabled: true },
          expand: { hint: "Sends Ctrl-O to the agent" },
          release: { hint: "The local terminal sets the size again", keys: "Alt R" },
        }),
      ),
    );
    const conv = q(container, "kb-term-bar-conversation") as HTMLButtonElement;
    expect(conv.disabled).toBe(true);
    expect(conv.title).toBe("Conversation: Not available while a full-screen program runs");
    expect(conv.getAttribute("aria-label")).toBe("Conversation");
    // Busy has no sentence of its own: the name is the tooltip.
    const fit = q(container, "kb-term-fit") as HTMLButtonElement;
    expect(fit.disabled).toBe(true);
    expect(fit.title).toBe("Fit to window");
    expect((q(container, "kb-term-bar-expand") as HTMLButtonElement).disabled).toBe(false);
    expect(q(container, "kb-term-bar-expand")!.title).toBe("Expand output: Sends Ctrl-O to the agent");
    expect(q(container, "kb-term-release")!.title).toBe("Release grid: The local terminal sets the size again (Alt R)");
  });

  it("a verb with a hint of its own says it when the panel gives none: Conversation says what it opens", () => {
    const what = "Read the session as a conversation, full screen. The prompt stays under it.";
    const { container, rerender } = render(full(everything()));
    const conv = (): HTMLElement => q(container, "kb-term-bar-conversation")!;
    expect(conv().getAttribute("aria-label")).toBe("Conversation");
    expect(conv().title).toBe(`Conversation: ${what}`);
    // The panel's own hint, and a reason while disabled, come first.
    rerender(full(everything({ conversation: { hint: "Close the reader" } })));
    expect(conv().title).toBe("Conversation: Close the reader");
    rerender(full(everything({ conversation: { disabled: true, reason: "Not available in full screen" } })));
    expect(conv().title).toBe("Conversation: Not available in full screen");
  });

  it("the two text sizes say the size they are at in their tooltip, keep their names, and are disabled at the ends", () => {
    const sizes = (px: number, o: { down?: boolean; up?: boolean } = {}) =>
      full(
        everything({
          fontDown: { tip: `Smaller text, now ${px} px`, disabled: o.down === false },
          fontUp: { tip: `Larger text, now ${px} px`, disabled: o.up === false },
        }),
      );
    const { container, rerender } = render(sizes(14));
    const down = (): HTMLButtonElement => q(container, "kb-term-bar-fontDown") as HTMLButtonElement;
    const up = (): HTMLButtonElement => q(container, "kb-term-bar-fontUp") as HTMLButtonElement;
    expect(down().getAttribute("aria-label")).toBe("Smaller text");
    expect(up().getAttribute("aria-label")).toBe("Larger text");
    expect(down().title).toBe("Smaller text, now 14 px");
    expect(up().title).toBe("Larger text, now 14 px");
    expect(down().textContent).toBe("");
    expect(down().querySelector("svg")).not.toBeNull();
    expect(down().innerHTML).not.toBe(up().innerHTML);
    // They sit side by side in a group of their own, right after Grid.
    expect(down().closest(".kb-term__tgroup")!.getAttribute("data-group")).toBe("text");
    expect(down().nextElementSibling).toBe(up());
    expect(down().closest(".kb-term__tgroup")!.previousElementSibling!.getAttribute("data-group")).toBe("grid");
    // At the largest size Larger is disabled and still says the size.
    rerender(sizes(24, { up: false }));
    expect(up().disabled).toBe(true);
    expect(up().title).toBe("Larger text, now 24 px");
    expect(down().disabled).toBe(false);
    rerender(sizes(9, { down: false }));
    expect(down().disabled).toBe(true);
    expect(down().title).toBe("Smaller text, now 9 px");
  });

  it("an icon that asks for attention carries data-attn, and says why in its tooltip and its accessible description", () => {
    const why = "the grid leaves room unused in this window";
    const { container, rerender } = render(full(everything({ fit: { attn: "mismatch", hint: why } })));
    const fit = (): HTMLButtonElement => q(container, "kb-term-fit") as HTMLButtonElement;
    expect(fit().getAttribute("data-attn")).toBe("mismatch");
    expect(fit().getAttribute("aria-label")).toBe("Fit to window");
    expect(fit().title).toBe("Fit to window: the grid leaves room unused in this window");
    expect(fit().getAttribute("aria-description")).toBe("The grid leaves room unused in this window");
    // No other icon is marked.
    expect(container.querySelectorAll("[data-attn]")).toHaveLength(1);
    // The reason gone, the mark and the description go with it.
    rerender(full(everything()));
    expect(fit().hasAttribute("data-attn")).toBe(false);
    expect(fit().hasAttribute("aria-description")).toBe(false);
    expect(fit().title).toBe("Fit to window");
  });

  it("a disabled icon asks for no attention: its action cannot be taken", () => {
    const { container } = render(full(everything({ fit: { attn: "mismatch", hint: "the grid is larger than this window", disabled: true } })));
    const fit = q(container, "kb-term-fit") as HTMLButtonElement;
    expect(fit.hasAttribute("data-attn")).toBe(false);
    expect(fit.hasAttribute("aria-description")).toBe(false);
    expect(fit.title).toBe("Fit to window");
  });

  it("a disabled verb's reason replaces its hint", () => {
    const { container } = render(full(everything({ expand: { hint: "Sends Ctrl-O to the agent", disabled: true, reason: "Waiting on your answer" } })));
    expect(q(container, "kb-term-bar-expand")!.title).toBe("Expand output: Waiting on your answer");
  });

  it("End wears the danger tone, runs the host's handler and reads Remove for an ended terminal", () => {
    const end = vi.fn();
    const { container } = render(full(everything({ end: { onClick: end, label: "Remove" } })));
    const b = q(container, "kb-term-bar-end")!;
    expect(b.className).toContain("kb-term__vbtn--danger");
    expect(b.getAttribute("aria-label")).toBe("Remove");
    act(() => b.click());
    expect(end).toHaveBeenCalledTimes(1);
    // No other icon is dangerous.
    expect(container.querySelectorAll(".kb-term__vbtn--danger")).toHaveLength(1);
  });

  it("a click runs the verb's own handler", () => {
    const fit = vi.fn();
    const find = vi.fn();
    const { container } = render(full(everything({ fit: { onClick: fit }, find: { onClick: find } })));
    act(() => q(container, "kb-term-fit")!.click());
    act(() => q(container, "kb-term-find-toggle")!.click());
    expect([fit.mock.calls.length, find.mock.calls.length]).toEqual([1, 1]);
  });

  it("a verb that is not offered has no button, and a group with nothing in it has no box and no rule", () => {
    const some: BarAct[] = [
      { id: "fit", onClick: noop },
      { id: "fullscreen", onClick: noop },
    ];
    const { container } = render(full(some, false));
    expect(groups(container)).toEqual({ grid: ["Fit to window"], window: ["Full screen", "Hide panels"], tail: ["More", "Close"] });
    for (const id of ["kb-term-bar-conversation", "kb-term-bar-fontDown", "kb-term-bar-fontUp", "kb-term-release", "kb-term-bar-expand", "kb-term-bar-end", "kb-term-actions"]) {
      expect(q(container, id), id).toBeNull();
    }
  });

  it("without a panel's verbs the bar still draws what the header owns: the slot, More and Close", () => {
    const { container } = render(
      <TermHeader compact={false} harness="omp" phase="live" chips={[]} moreItems={moreItems} actions={slot}>
        <button data-testid="kb-term-close" aria-label="Close" />
      </TermHeader>,
    );
    expect(groups(container)).toEqual({ tools: ["Commands", "Terminals"], tail: ["More", "Close"] });
  });

  describe("folding into More when the bar is too narrow", () => {
    // jsdom has no layout. Every button is 24 px wide, the host's slot as wide as its buttons, and the
    // bar `barW`; no CSS is loaded, so the bar's text has no floor and a rule no width: the room for
    // the toolbar is the whole bar.
    let barW = 2000;
    let fire: () => void = () => {};
    let restore: Array<() => void> = [];
    beforeEach(() => {
      barW = 2000;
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
      const define = (prop: "offsetWidth" | "clientWidth", get: (el: HTMLElement) => number): void => {
        const old = Object.getOwnPropertyDescriptor(HTMLElement.prototype, prop);
        Object.defineProperty(HTMLElement.prototype, prop, {
          configurable: true,
          get(this: HTMLElement) {
            return get(this);
          },
        });
        restore.push(() => {
          if (old) Object.defineProperty(HTMLElement.prototype, prop, old);
          else delete (HTMLElement.prototype as unknown as Record<string, unknown>)[prop];
        });
      };
      define("offsetWidth", (el) => {
        if (el.tagName === "BUTTON") return 24;
        if (el.classList.contains("kb-term__actions")) return 24 * el.querySelectorAll("button").length;
        if (el.classList.contains("kb-term__schip")) return 60;
        return 0;
      });
      // The texts that are measured by what they hold: the match note's words, the project, the program title.
      const oldScroll = Object.getOwnPropertyDescriptor(Element.prototype, "scrollWidth");
      Object.defineProperty(Element.prototype, "scrollWidth", {
        configurable: true,
        get(this: Element) {
          if (this.classList.contains("kb-term__findnote-rest")) return 50;
          if (this.classList.contains("kb-term__project-text")) return 40;
          if (this.classList.contains("kb-term__progtitle-text")) return 80;
          return 0;
        },
      });
      restore.push(() => {
        if (oldScroll) Object.defineProperty(Element.prototype, "scrollWidth", oldScroll);
      });
      define("clientWidth", (el) => (el.getAttribute("data-testid") === "kb-term-bar" ? barW : 0));
    });
    afterEach(() => {
      for (const r of restore) r();
      restore = [];
      vi.unstubAllGlobals();
    });
    const resize = (w: number): void => {
      barW = w;
      act(() => fire());
    };
    const shown = (c: HTMLElement): string[] => Object.values(groups(c)).flat();
    const fold = (c: HTMLElement): string => q(c, "kb-term-bar")!.getAttribute("data-fold") ?? "";
    /** The Find box as the panel draws it: the input at its least (8em of its own 10 px font), the note, three buttons. */
    const FIND_W = 8 * 10 + 3 * 24;
    const withFind = (open: boolean, note = "") => (
      <>
        <TermRailContext.Provider value={{ termId: "", harness: "omp", railToggle: { open: true, toggle: noop, controlsId: "r1" } }}>
          <TermHeader
            compact={false}
            harness="omp"
            phase="live"
            chips={[]}
            bar={everything()}
            moreItems={moreItems}
            actions={slot}
            find={
              open ? (
                <span className="kb-term__find" role="search">
                  <input data-testid="kb-term-find-input" aria-label="Find in terminal" style={{ fontSize: "10px" }} />
                  <FindNote note={note} />
                  <button data-testid="kb-term-find-prev" aria-label="Previous match" />
                  <button data-testid="kb-term-find-next" aria-label="Next match" />
                  <button data-testid="kb-term-find-close" aria-label="Close find" />
                </span>
              ) : null
            }
          >
            <button data-testid="kb-term-close" aria-label="Close" />
          </TermHeader>
        </TermRailContext.Provider>
        <textarea data-testid="pane" className="xterm-helper-textarea" />
      </>
    );
    const squeeze = (c: HTMLElement): string => q(c, "kb-term-bar")!.getAttribute("data-squeeze") ?? "";
    // 14 buttons of 24 px: the 9 verbs, Commands and the switcher, Panels, More, Close.
    const ALL = 14 * 24;

    it("everything shows while it fits, also exactly at the fit", () => {
      barW = ALL;
      const { container } = render(full(everything()));
      expect(fold(container)).toBe("");
      expect(shown(container)).toHaveLength(14);
    });

    it("folds one icon at a time as the bar narrows, lowest priority first, and brings them back as it widens", () => {
      const { container } = render(full(everything()));
      const steps: Array<[number, string]> = [
        [ALL - 1, "end"],
        [ALL - 24, "end"],
        [ALL - 25, "end expand"],
        [ALL - 3 * 24, "end expand release"],
        // One px short: the two text sizes go together, though one alone would have been enough.
        [ALL - 3 * 24 - 1, "end expand release fontDown fontUp"],
        [ALL - 5 * 24, "end expand release fontDown fontUp"],
        [ALL - 6 * 24, "end expand release fontDown fontUp find"],
        [ALL - 7 * 24, "end expand release fontDown fontUp find commands"],
        [ALL - 8 * 24, "end expand release fontDown fontUp find commands fit"],
        // Conversation is the last ordinary icon in the bar.
        [ALL - 8 * 24 - 1, "end expand release fontDown fontUp find commands fit conversation"],
        [ALL - 9 * 24, "end expand release fontDown fontUp find commands fit conversation"],
      ];
      for (const [w, want] of steps) {
        resize(w);
        expect(fold(container), `at ${w}`).toBe(want);
      }
      // Widening undoes it step by step: the answer depends on the width alone.
      for (const [w, want] of [...steps].reverse()) {
        resize(w);
        expect(fold(container), `back at ${w}`).toBe(want);
      }
      resize(ALL);
      expect(fold(container)).toBe("");
      expect(shown(container)).toHaveLength(14);
    });

    it("Conversation, the switcher, Full screen and Panels fold only after every other icon has: one step narrower each, in that order", () => {
      const { container } = render(full(everything()));
      // The eight ordinary icons are folded; Conversation, the switcher, Full screen, Panels, More and Close fit exactly.
      resize(6 * 24);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit");
      expect(squeeze(container)).toBe("");
      expect(q(container, "kb-term-bar-conversation")).not.toBeNull();
      expect(q(container, "kb-term-fullscreen")).not.toBeNull();
      expect(q(container, "term-rail-toggle")).not.toBeNull();
      // One px less: the labels and the name's room go first (they take nothing here: jsdom lays out no text), then Conversation.
      resize(6 * 24 - 1);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit conversation");
      expect(squeeze(container)).toBe("chip labels name");
      expect(q(container, "kb-term-bar-conversation")).toBeNull();
      resize(5 * 24 - 1);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit conversation terminals");
      resize(4 * 24 - 1);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit conversation terminals fullscreen");
      expect(q(container, "kb-term-fullscreen")).toBeNull();
      expect(q(container, "term-rail-toggle")).not.toBeNull();
      resize(3 * 24 - 1);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit conversation terminals fullscreen panels");
      expect(q(container, "term-rail-toggle")).toBeNull();
      expect(squeeze(container)).toBe("chip labels name");
    });

    it("More and Close never fold, however narrow the bar; the name's floor is the last thing given up", () => {
      const { container } = render(full(everything()));
      resize(2 * 24);
      expect(squeeze(container)).toBe("chip labels name");
      resize(0);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit conversation terminals fullscreen panels");
      expect(squeeze(container)).toBe("chip labels name free");
      expect(q(container, "kb-term-more")).not.toBeNull();
      expect(q(container, "kb-term-close")).not.toBeNull();
      // The host's two buttons stay mounted (their shortcuts, and the menu rows that press them).
      expect(shown(container)).toEqual(["Commands", "Terminals", "More", "Close"]);
      // And it all comes back, in one step, when the bar does.
      resize(ALL);
      expect(fold(container)).toBe("");
      expect(squeeze(container)).toBe("");
      expect(shown(container)).toHaveLength(14);
    });

    it("the folded switcher and the folded Panels toggle get menu rows, shown only while they are folded", () => {
      const pressed = vi.fn();
      const toggled = vi.fn();
      const ui = (
        <TermRailContext.Provider value={{ termId: "", harness: "omp", railToggle: { open: true, toggle: toggled, controlsId: "r1" } }}>
          <TermHeader
            compact={false}
            harness="omp"
            phase="live"
            chips={[]}
            bar={everything()}
            moreItems={[...moreItems, { rule: true }, { id: "guide", label: "Icon guide", onSelect: noop }]}
            actions={<button data-testid="kb-term-switcher-btn" data-bar-verb="terminals" aria-label="Terminals" onClick={pressed} />}
          >
            <button data-testid="kb-term-close" aria-label="Close" />
          </TermHeader>
        </TermRailContext.Provider>
      );
      const { container } = render(ui);
      const rows = (): string[] => {
        if (q(container, "kb-term-more")!.getAttribute("aria-expanded") !== "true") act(() => q(container, "kb-term-more")!.click());
        return Array.from(container.querySelectorAll(".kb-menu__surface [role='menuitem']")).map((r) => r.textContent ?? "");
      };
      // Everything in the bar: the menu is the panel's own rows.
      expect(rows()).toEqual(["Find", "Icon guide"]);
      act(() => q(container, "kb-term-more")!.click());
      // The switcher folded, Panels still in the bar: one row more, after the verbs and before the rule.
      resize(3 * 24);
      expect(fold(container).split(" ")).toContain("terminals");
      expect(fold(container).split(" ")).not.toContain("panels");
      expect(rows()).toEqual(["Find", "Terminals", "Icon guide"]);
      expect(q(container, "kb-term-more-panels")).toBeNull();
      // The row presses the switcher's own trigger: one list, one open path.
      act(() => q(container, "kb-term-more-terminals")!.click());
      expect(pressed).toHaveBeenCalledTimes(1);
      // Panels folded too.
      resize(0);
      expect(rows()).toEqual(["Find", "Terminals", "Hide panels", "Icon guide"]);
      act(() => q(container, "kb-term-more-panels")!.click());
      expect(toggled).toHaveBeenCalledTimes(1);
      // Back in the bar: the rows are gone.
      resize(ALL);
      expect(rows()).toEqual(["Find", "Icon guide"]);
    });

    it("an icon that asks for attention outlasts every ordinary icon: Fit stays while the grid does not match, and is the last ordinary icon to fold again after", () => {
      const asking = everything({ fit: { attn: "mismatch", hint: "the grid leaves room unused in this window" } });
      const { container, rerender } = render(full(everything()));
      // Room for Conversation, the switcher, Full screen, Panels, More and Close, and no more: Fit is folded.
      resize(6 * 24);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit");
      expect(q(container, "kb-term-fit")).toBeNull();
      // With room for one more it is in the bar.
      resize(7 * 24);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands");
      // The mismatch arrives with no resize: nothing folds for it, the icon is marked.
      rerender(full(asking));
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands");
      expect(q(container, "kb-term-fit")!.getAttribute("data-attn")).toBe("mismatch");
      expect(shown(container)).toContain("Fit to window");
      // The others keep folding in their order around it.
      resize(ALL - 24);
      expect(fold(container)).toBe("end");
      // Fitted: nothing asks any more, and Fit folds in its turn again.
      resize(6 * 24);
      rerender(full(everything()));
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit");
    });

    it("Conversation outlasts a Fit held for attention: the held Fit folds first (More asks in its place), Conversation one step later", () => {
      const asking = everything({ fit: { attn: "mismatch", hint: "the grid leaves room unused in this window" } });
      const { container, rerender } = render(full(asking));
      const more = (): HTMLElement => q(container, "kb-term-more")!;
      // Conversation, the held Fit, the switcher, Full screen, Panels, More and Close fit exactly.
      resize(7 * 24);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands");
      expect(q(container, "kb-term-fit")!.getAttribute("data-attn")).toBe("mismatch");
      expect(q(container, "kb-term-bar-conversation")).not.toBeNull();
      expect(more().hasAttribute("data-attn")).toBe(false);
      expect(more().title).toBe("More");
      // One px short: the held Fit folds, its mark moves to More, and Conversation is still in the bar.
      resize(7 * 24 - 1);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit");
      expect(squeeze(container)).toBe("chip labels name");
      expect(q(container, "kb-term-fit")).toBeNull();
      expect(q(container, "kb-term-bar-conversation")).not.toBeNull();
      expect(more().getAttribute("data-attn")).toBe("mismatch");
      expect(more().getAttribute("aria-label")).toBe("More");
      expect(more().title).toBe("More (Fit to window: the grid leaves room unused in this window)");
      expect(more().getAttribute("aria-description")).toBe("Fit to window: the grid leaves room unused in this window");
      resize(6 * 24);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit");
      expect(q(container, "kb-term-bar-conversation")).not.toBeNull();
      // Only now does Conversation go, before the switcher.
      resize(6 * 24 - 1);
      expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit conversation");
      expect(q(container, "kb-term-switcher-btn")).not.toBeNull();
      expect(fold(container).split(" ")).not.toContain("terminals");
      // The grid fitted: More is plain again, also while Fit is still folded.
      rerender(full(everything()));
      expect(fold(container).split(" ")).toContain("fit");
      expect(more().hasAttribute("data-attn")).toBe(false);
      expect(more().hasAttribute("aria-description")).toBe(false);
      expect(more().title).toBe("More");
    });

    it("a folded icon is gone from the bar, but the Commands button only stops being drawn: it stays mounted for its shortcut and the menu row", () => {
      const { container } = render(full(everything()));
      resize(0);
      for (const id of ["kb-term-bar-end", "kb-term-bar-expand", "kb-term-release", "kb-term-bar-fontDown", "kb-term-bar-fontUp", "kb-term-bar-conversation", "kb-term-find-toggle", "kb-term-fit"]) {
        expect(q(container, id), id).toBeNull();
      }
      expect(q(container, "kb-term-commands-btn")).not.toBeNull();
      expect(fold(container).split(" ")).toContain("commands");
      // The menu still names what the bar no longer shows.
      act(() => q(container, "kb-term-more")!.click());
      expect(container.querySelector(".kb-menu__surface")!.textContent).toContain("Find");
    });

    it("is measured on mount, before any resize", () => {
      barW = ALL - 30;
      const { container } = render(full(everything()));
      expect(fold(container)).toBe("end expand");
    });

    it("is measured again when what is on offer changes, with no resize", () => {
      barW = 12 * 24;
      const { container, rerender } = render(full(everything().filter((a) => a.id !== "release" && a.id !== "expand")));
      expect(fold(container)).toBe("");
      // Release grid and Expand output are offered now: two more icons than the bar holds.
      rerender(full(everything()));
      expect(fold(container)).toBe("end expand");
      rerender(full(everything().filter((a) => a.id !== "release" && a.id !== "expand")));
      expect(fold(container)).toBe("");
    });

    it("measures once per resize callback and never because of a re-render alone", () => {
      const { container, rerender } = render(full(everything()));
      let reads = 0;
      const old = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth")!;
      Object.defineProperty(HTMLElement.prototype, "clientWidth", {
        configurable: true,
        get(this: HTMLElement) {
          if (this.getAttribute("data-testid") === "kb-term-bar") reads += 1;
          return (old.get as () => number).call(this);
        },
      });
      try {
        const acts = everything();
        rerender(full(acts));
        rerender(full(acts));
        expect(reads).toBe(0);
        resize(ALL - 1);
        expect(reads).toBe(1);
        expect(fold(container)).toBe("end");
      } finally {
        Object.defineProperty(HTMLElement.prototype, "clientWidth", old);
      }
    });

    describe("keyboard focus when the focused icon folds", () => {
      const more = (c: HTMLElement): HTMLElement => q(c, "kb-term-more")!;

      it("the Panels sequence: Enter on Panels opens the panels, the bar shrinks, the icon folds, and focus is on More, not on the page", () => {
        // Pressing the toggle is what narrows the bar: the panels take their room back from it.
        const withToggle = (
          <TermRailContext.Provider
            value={{
              termId: "",
              harness: "omp",
              railToggle: {
                open: false,
                toggle: () => {
                  barW = 2 * 24;
                },
                controlsId: "r1",
              },
            }}
          >
            <TermHeader compact={false} harness="omp" phase="live" chips={[]} bar={everything()} moreItems={moreItems} actions={slot}>
              <button data-testid="kb-term-close" aria-label="Close" />
            </TermHeader>
          </TermRailContext.Provider>
        );
        const { container } = render(withToggle);
        // Room for Panels, More and Close only.
        resize(3 * 24);
        const panels = q(container, "term-rail-toggle")!;
        panels.focus();
        expect(document.activeElement).toBe(panels);
        // Enter on a focused button is its click.
        act(() => panels.click());
        act(() => fire());
        expect(fold(container).split(" ")).toContain("panels");
        expect(q(container, "term-rail-toggle")).toBeNull();
        expect(document.activeElement).toBe(more(container));
      });

      it("a resize that folds the focused Find icon moves focus to More; one that folds another icon leaves it alone", () => {
        const { container } = render(full(everything()));
        const find = q(container, "kb-term-find-toggle")!;
        find.focus();
        // End folds; Find is still in the bar and keeps the focus.
        resize(ALL - 24);
        expect(fold(container)).toBe("end");
        expect(document.activeElement).toBe(q(container, "kb-term-find-toggle"));
        // Now Find folds too.
        resize(ALL - 6 * 24);
        expect(fold(container)).toBe("end expand release fontDown fontUp find");
        expect(document.activeElement).toBe(more(container));
        // Wider again: the focus stays where the reader has it, on More.
        resize(ALL);
        expect(document.activeElement).toBe(more(container));
      });

      it("an icon that folds out of sight but stays mounted (the host's Commands button) gives its focus to More as well", () => {
        const { container } = render(full(everything()));
        const commands = q(container, "kb-term-commands-btn")!;
        commands.focus();
        resize(ALL - 7 * 24);
        expect(fold(container).split(" ")).toContain("commands");
        expect(document.activeElement).toBe(more(container));
      });

      it("never steals focus that is not on a folding icon: the terminal, More itself and Close keep it through any fold", () => {
        const { container } = render(
          <>
            {full(everything())}
            <textarea data-testid="pane" className="xterm-helper-textarea" />
          </>,
        );
        for (const id of ["pane", "kb-term-more", "kb-term-close"]) {
          resize(ALL);
          q(container, id)!.focus();
          resize(ALL - 6 * 24);
          expect(document.activeElement, `${id} at a partial fold`).toBe(q(container, id));
          resize(0);
          expect(fold(container), id).toBe("end expand release fontDown fontUp find commands fit conversation terminals fullscreen panels");
          expect(document.activeElement, `${id} at the full fold`).toBe(q(container, id));
        }
      });

      it("focus in the Find box stays there through a fold and through Find taking the bar over", () => {
        const { container } = render(withFind(true));
        for (const id of ["kb-term-find-input", "kb-term-find-close"]) {
          resize(ALL + FIND_W);
          q(container, id)!.focus();
          resize(ALL + FIND_W - 6 * 24);
          expect(fold(container).split(" ")).toContain("find");
          expect(document.activeElement, `${id} at a partial fold`).toBe(q(container, id));
          resize(0);
          expect(q(container, "kb-term-bar")!.getAttribute("data-find")).toBe("over");
          expect(document.activeElement, `${id} with the bar taken over`).toBe(q(container, id));
        }
      });
    });

    describe("an open Find: inline while it fits, the whole bar when it does not", () => {
      const findAttr = (c: HTMLElement): string | null => q(c, "kb-term-bar")!.getAttribute("data-find");
      /** Conversation, the switcher, Full screen, Panels, More and Close with the Find box: the least an inline Find needs here. */
      const INLINE_LEAST = 6 * 24 + FIND_W;

      it("is inline in a bar with room, and folds ordinary icons like any other text that needs its room", () => {
        const { container } = render(withFind(true));
        resize(ALL + FIND_W);
        expect(findAttr(container)).toBe("inline");
        expect(fold(container)).toBe("");
        resize(ALL + FIND_W - 1);
        expect(findAttr(container)).toBe("inline");
        expect(fold(container)).toBe("end");
        resize(INLINE_LEAST);
        expect(findAttr(container)).toBe("inline");
        // Every ordinary icon is folded for it; Conversation is not one of them.
        expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit");
        expect(q(container, "kb-term-bar-conversation")).not.toBeNull();
      });

      it("takes the whole bar the moment it would cost Conversation, the switcher, Full screen or Panels: nothing is folded then, so the bar comes back as it was", () => {
        const { container } = render(withFind(true));
        resize(INLINE_LEAST - 1);
        expect(findAttr(container)).toBe("over");
        expect(fold(container)).toBe("");
        expect(squeeze(container)).toBe("");
        // The Find box is the bar's own child; the rest is still in the tree (the stylesheet takes it out of sight).
        const bar = q(container, "kb-term-bar")!;
        expect(q(container, "kb-term-find-input")!.closest(".kb-term__find")!.parentElement).toBe(bar);
        expect(q(container, "kb-term-more")).not.toBeNull();
        // Wider again: inline again.
        resize(INLINE_LEAST);
        expect(findAttr(container)).toBe("inline");
      });

      it("an inline Find that takes the bar over hands the focus to its input when a control it puts out of sight had it", () => {
        const { container } = render(withFind(true));
        const narrow = (): void => {
          resize(INLINE_LEAST);
          expect(findAttr(container)).toBe("inline");
        };
        const over = (): void => {
          resize(INLINE_LEAST - 1);
          expect(findAttr(container)).toBe("over");
        };
        // Enter on Panels opens the panels: the bar narrows and Find takes it. Nothing is folded,
        // so no fold catches the focus; the icon is out of sight all the same.
        for (const id of ["term-rail-toggle", "kb-term-more", "kb-term-close", "kb-term-bar-conversation"]) {
          narrow();
          q(container, id)!.focus();
          over();
          expect(document.activeElement, id).toBe(q(container, "kb-term-find-input"));
        }
        // Focus that is not in the part that goes out of sight stays where it is: the terminal, and the Find box's own controls.
        for (const id of ["pane", "kb-term-find-close"]) {
          narrow();
          q(container, id)!.focus();
          over();
          expect(document.activeElement, id).toBe(q(container, id));
        }
      });

      it("has no data-find at all while Find is closed, at any width", () => {
        const { container } = render(withFind(false));
        for (const w of [ALL, 5 * 24, 0]) {
          resize(w);
          expect(findAttr(container), `at ${w}`).toBeNull();
        }
      });

      it("closing a Find that had the bar puts focus on More when the Find icon is folded, and on the Find icon when it is in the bar", () => {
        const { container, rerender } = render(withFind(true));
        // Narrow: Find has the bar; once it closes the Find icon is folded.
        resize(3 * 24);
        expect(findAttr(container)).toBe("over");
        q(container, "kb-term-find-input")!.focus();
        // What the panel does on Close find or Escape: the terminal takes the focus, and Find unmounts.
        q(container, "pane")!.focus();
        rerender(withFind(false));
        expect(findAttr(container)).toBeNull();
        expect(fold(container).split(" ")).toContain("find");
        expect(document.activeElement).toBe(q(container, "kb-term-more"));

        // A bar that is wide again by the time Find closes: its icon is in the bar and takes the focus.
        rerender(withFind(true));
        expect(findAttr(container)).toBe("over");
        q(container, "pane")!.focus();
        barW = ALL;
        rerender(withFind(false));
        expect(fold(container)).toBe("");
        expect(document.activeElement).toBe(q(container, "kb-term-find-toggle"));
      });

      it("closing an inline Find leaves the focus where the panel put it (the terminal), as before", () => {
        const { container, rerender } = render(withFind(true));
        resize(ALL + FIND_W);
        expect(findAttr(container)).toBe("inline");
        q(container, "pane")!.focus();
        rerender(withFind(false));
        expect(document.activeElement).toBe(q(container, "pane"));
      });

      it("the match note: its words show only while nothing had to give; a tight bar and a taken-over bar that is short of them show the number alone", () => {
        const note = (c: HTMLElement): string | null => q(c, "kb-term-bar")!.getAttribute("data-note");
        const { container } = render(withFind(true, "18 matches"));
        // The words are 50 px here: one px short of them, the number alone.
        resize(ALL + FIND_W + 50);
        expect(note(container)).toBeNull();
        expect(fold(container)).toBe("");
        resize(ALL + FIND_W + 49);
        expect(note(container)).toBe("short");
        expect(fold(container)).toBe("");
        // The whole text is still in the tree, and in the tooltip.
        expect(q(container, "kb-term-find-note")!.textContent).toBe("18 matches");
        expect(q(container, "kb-term-find-note")!.title).toBe("18 matches");
        // Over: the words show when the bar holds them.
        resize(FIND_W + 49);
        expect(findAttr(container)).toBe("over");
        expect(note(container)).toBe("short");
        resize(FIND_W + 50);
        expect(findAttr(container)).toBe("over");
        expect(note(container)).toBeNull();
      });
    });

    describe("the room that is left: chips whole, pieces whole or gone", () => {
      const chips = [
        { id: "model" as const, label: "claude-fable-5", title: "model" },
        { id: "context" as const, label: "ctx 62%", title: "context" },
        { id: "cost" as const, label: "$4.37", title: "cost" },
      ];
      const withChips = (
        <TermRailContext.Provider value={{ termId: "", harness: "omp", railToggle: { open: true, toggle: noop, controlsId: "r1" } }}>
          <TermHeader compact={false} harness="omp" project="kb" phase="live" progTitle="vim notes.md" chips={chips} bar={everything()} moreItems={moreItems} actions={slot}>
            <button data-testid="kb-term-close" aria-label="Close" />
          </TermHeader>
        </TermRailContext.Provider>
      );
      const attr = (c: HTMLElement, name: string): string | null => q(c, "kb-term-bar")!.getAttribute(name);

      // Each chip is 60 px here, and the row keeps 2 px free before its first chip (the widths are rounded).
      const CHIPS = (n: number): number => (n > 0 ? 2 + n * 60 : 0);

      it("counts the chips that fit whole and says so on the bar", () => {
        const { container } = render(withChips);
        resize(ALL + CHIPS(3));
        expect(attr(container, "data-chips")).toBe("3");
        resize(ALL + CHIPS(3) - 1);
        expect(attr(container, "data-chips")).toBe("2");
        resize(ALL + CHIPS(1));
        expect(attr(container, "data-chips")).toBe("1");
        resize(ALL + CHIPS(1) - 1);
        expect(attr(container, "data-chips")).toBe("0");
        // An icon folded: no chip.
        resize(ALL - 1);
        expect(fold(container)).toBe("end");
        expect(attr(container, "data-chips")).toBe("0");
        // Every chip stays in the tree whatever the count (the stylesheet takes the rest out of sight).
        expect(container.querySelectorAll(".kb-term__schip")).toHaveLength(3);
      });

      it("drops the project and the program title whole while they have no room (40 and 80 px of text here), the title first", () => {
        const { container } = render(withChips);
        // No stylesheet here, so neither piece has a least of its own: it shows as soon as any room is left.
        resize(ALL + CHIPS(3));
        expect(attr(container, "data-drop")).toBe("project title");
        resize(ALL + CHIPS(3) + 1);
        expect(attr(container, "data-drop")).toBe("title");
        // The project's whole text comes before the title gets anything.
        resize(ALL + CHIPS(3) + 40);
        expect(attr(container, "data-drop")).toBe("title");
        resize(ALL + CHIPS(3) + 41);
        expect(attr(container, "data-drop")).toBeNull();
        expect(q(container, "kb-term-project")).not.toBeNull();
        expect(q(container, "kb-term-title")).not.toBeNull();
      });
    });

    describe("full screen", () => {
      const inFull = (fullscreen: boolean) => (
        <TermRailContext.Provider value={{ termId: "", harness: "omp", railToggle: { open: true, toggle: noop, controlsId: "r1" } }}>
          <TermHeader compact={false} harness="omp" phase="live" chips={[]} bar={everything()} moreItems={moreItems} actions={slot} fullscreen={fullscreen}>
            <button data-testid="kb-term-close" aria-label="Close" />
          </TermHeader>
        </TermRailContext.Provider>
      );

      it("has no Panels control: not in the bar, and not as a row of More however narrow the bar; it is back on leaving", () => {
        const { container, rerender } = render(inFull(false));
        expect(q(container, "term-rail-toggle")).not.toBeNull();
        rerender(inFull(true));
        expect(q(container, "term-rail-toggle")).toBeNull();
        expect(groups(container).window).toEqual(["Full screen"]);
        // The narrowest bar: Panels is not folded (it is not there), and More has no row for it.
        resize(0);
        expect(fold(container)).toBe("end expand release fontDown fontUp find commands fit conversation terminals fullscreen");
        act(() => q(container, "kb-term-more")!.click());
        expect(q(container, "kb-term-more-terminals")).not.toBeNull();
        expect(q(container, "kb-term-more-panels")).toBeNull();
        act(() => q(container, "kb-term-more")!.click());
        // Leaving full screen: the row while folded, the icon when the bar has room.
        rerender(inFull(false));
        expect(fold(container).split(" ")).toContain("panels");
        act(() => q(container, "kb-term-more")!.click());
        expect(q(container, "kb-term-more-panels")).not.toBeNull();
        act(() => q(container, "kb-term-more")!.click());
        resize(ALL);
        expect(q(container, "term-rail-toggle")).not.toBeNull();
      });
    });

    it("nothing folds where no menu could reach it (no More)", () => {
      barW = 0;
      const { container } = render(
        <TermHeader compact={false} harness="omp" phase="live" chips={[]} bar={everything()}>
          <button data-testid="kb-term-close" aria-label="Close" />
        </TermHeader>,
      );
      expect(fold(container)).toBe("");
      expect(q(container, "kb-term-bar-end")).not.toBeNull();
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
    // A guess is still no session: nothing new to say about the same title.
    rerender(tree("t1", false, "Deploy", { sid: "s-1", presumed: true }));
    expect(h.remember).toHaveBeenCalledTimes(1);
    // The guess is confirmed, or a first beat binds the session: same title, now with its session.
    rerender(tree("t1", false, "Deploy", { sid: "s-1" }));
    expect(h.remember.mock.calls.slice(1)).toEqual([["t1", "Deploy", "s-1"]]);
  });

  it("a re-bind to ANOTHER session never carries the old title over: it is saved under the new session only once it changes", () => {
    const { rerender } = mountIn("t1", false, "Task A", { sid: "s-1" });
    expect(h.remember.mock.calls).toEqual([["t1", "Task A", "s-1"]]);
    // The terminal re-binds to s-2 while the program's title still says Task A.
    rerender(tree("t1", false, "Task A", { sid: "s-2" }));
    expect(h.remember).toHaveBeenCalledTimes(1);
    // More renders under s-2 with the same title change nothing either.
    rerender(tree("t1", false, "Task A", { sid: "s-2" }));
    expect(h.remember).toHaveBeenCalledTimes(1);
    // The program titles itself anew: that title is s-2's.
    rerender(tree("t1", false, "Task B", { sid: "s-2" }));
    expect(h.remember.mock.calls.slice(1)).toEqual([["t1", "Task B", "s-2"]]);
  });

  it("losing the session and binding to a different one does not re-stamp the old title either", () => {
    const { rerender } = mountIn("t1", false, "Task A", { sid: "s-1" });
    rerender(tree("t1", false, "Task A", {}));
    rerender(tree("t1", false, "Task A", { sid: "s-2" }));
    expect(h.remember.mock.calls).toEqual([["t1", "Task A", "s-1"]]);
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
