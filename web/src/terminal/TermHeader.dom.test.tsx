// @vitest-environment jsdom
import { Profiler } from "react";
import { act, cleanup, render, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const h = vi.hoisted(() => ({
  named: null as { title: string; source: string; run: string | null } | null,
  askedFor: [] as string[],
  remember: vi.fn(),
  /** The name of every icon button that rendered, in order. */
  icons: [] as string[],
}));
vi.mock("@kb/ui/IconBtn", async (orig) => {
  const real = await orig<typeof import("@kb/ui/IconBtn")>();
  return {
    ...real,
    IconBtn: (p: React.ComponentProps<typeof real.IconBtn>) => {
      h.icons.push(p.label);
      return <real.IconBtn {...p} />;
    },
  };
});
vi.mock("./useTermTitle", () => ({
  useTermTitle: (id: string) => {
    h.askedFor.push(id);
    return h.named;
  },
}));
vi.mock("./hub/termPrefs", () => ({ rememberOscTitle: h.remember }));

import { forgetProjectHere, setProjectHere } from "../lib/projectHere";
import { TermHeader, sameTitle, type BarAct } from "./TermHeader";
import { statusChips } from "./statusChips";
import type { TermRow } from "../api/terms";
import { mkTerm } from "./hub/switchTestKit";
import { editsOf } from "./termEdits";
import { LISTED, PhoneTitleBar, markFor } from "./phone/PhoneTitleBar";
import { TermRailContext } from "./rail/context";
import { FindNote } from "./FindNote";
import { BAR_HINT_MS, resetHideBarForTest, setHideBar } from "./barHide";

afterEach(() => {
  cleanup();
  h.named = null;
  h.askedFor = [];
  h.remember.mockClear();
  h.icons = [];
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
  it("TERMUI: the state is a StateMark with data-phase and a word for every phase: a run state's own, else the phase", () => {
    const expected: Record<string, [string, string]> = {
      connecting: ["idle", "connecting"],
      live: ["idle", "idle"],
      reconnecting: ["idle", "reconnecting"],
      blocked: ["idle", "blocked"],
      ended: ["ended", "ended"],
      // The browser's login lapsed: the terminal has not ended.
      expired: ["idle", "signed out"],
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
    // A connection state too: its mark is the quiet ring, whose own name ("idle") would be wrong.
    const connecting = render(<TermHeader compact={false} harness="omp" phase="connecting" chips={[]} />);
    expect(q(connecting.container, "kb-term-state")!.querySelector('[role="img"]')!.closest('[aria-hidden="true"]')).not.toBeNull();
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
  });

  it("a terminal that refused us says so, never that it asks something, and the caption says only why; one that is not there is not found", () => {
    const bar = (reason: string) => (
      <TermHeader compact={false} harness="omp" phase="blocked" caption={`blocked: ${reason}`} blockedReason={reason} needsYou working chips={[]} />
    );
    const { container, rerender } = render(bar("not permitted"));
    expect(q(container, "kb-term-state")!.textContent).toBe("blocked");
    expect(q(container, "kb-term-state")!.dataset.mark).not.toBe("needs");
    expect(q(container, "kb-term-caption")!.textContent).toBe("not permitted");
    rerender(bar("terminal not found"));
    expect(q(container, "kb-term-state")!.textContent).toBe("not found");
    expect(q(container, "kb-term-caption")).toBeNull();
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

  it("the panel's needs-you signal wins over the row (it is the freshest); a refused stream is no question", () => {
    expect(pill("working", { needsYou: true })).toEqual(["needs", "needs you"]);
    expect(pill("idle", { needsYou: true, working: true })).toEqual(["needs", "needs you"]);
    expect(pill("needs", { phase: "blocked", needsYou: true })).toEqual(["idle", "blocked"]);
  });

  it("ended and connection phases come from the stream, whatever the row says; on a live stream a row whose program has ended decides", () => {
    expect(pill("working", { phase: "ended" })).toEqual(["ended", "ended"]);
    expect(pill("working", { phase: "expired" })).toEqual(["idle", "signed out"]);
    expect(pill("working", { phase: "connecting" })).toEqual(["idle", "connecting"]);
    expect(pill("needs", { phase: "reconnecting" })).toEqual(["idle", "reconnecting"]);
    // A page opened after the program ended: the screen still streams, the list knows the program is gone.
    expect(pill("ended", { working: true })).toEqual(["ended", "ended"]);
  });

  it("a terminal that is not connected here says what the row says, and with no row nothing", () => {
    expect(pill("working", { phase: LISTED })).toEqual(["working", "working"]);
    expect(pill("idle", { phase: LISTED })).toEqual(["idle", "idle"]);
    expect(pill(null, { phase: LISTED, needsYou: true })).toEqual(["needs", "needs you"]);
    const { container } = inRail(<TermHeader compact={false} harness="omp" phase={LISTED} chips={[]} />);
    expect(q(container, "kb-term-state")).toBeNull();
  });

  it("markFor is that rule as a pure function", () => {
    expect(markFor("live", false, false, "working")).toBe("working");
    expect(markFor("live", false, true, null)).toBe("working");
    expect(markFor("live", false, true, "ended")).toBe("ended");
    expect(markFor("live", true, false, "working")).toBe("needs");
    // A program that died while it asked: its last beat still says blocked, but there is nobody to answer.
    expect(markFor("live", true, false, "ended")).toBe("ended");
    expect(markFor("ended", false, true, "working")).toBe("ended");
    expect(markFor("connecting", false, false, "working")).toBe("idle");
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

  it("a toggle says its state with aria-pressed; a plain action has none, nor has Full screen, which on is Exit full screen with its own icon", () => {
    const off = render(full(everything({ conversation: { pressed: false }, find: { pressed: false }, fullscreen: { pressed: false } })));
    for (const id of ["kb-term-bar-conversation", "kb-term-find-toggle"]) {
      expect(q(off.container, id)!.getAttribute("aria-pressed"), id).toBe("false");
    }
    for (const id of ["kb-term-fullscreen", "kb-term-fit", "kb-term-release", "kb-term-bar-fontDown", "kb-term-bar-fontUp", "kb-term-bar-expand", "kb-term-bar-end"]) {
      expect(q(off.container, id)!.hasAttribute("aria-pressed"), id).toBe(false);
    }
    const offIcon = q(off.container, "kb-term-fullscreen")!.innerHTML;
    off.unmount();
    const on = render(full(everything({ conversation: { pressed: true }, find: { pressed: true }, fullscreen: { pressed: true } })));
    for (const id of ["kb-term-bar-conversation", "kb-term-find-toggle"]) {
      expect(q(on.container, id)!.getAttribute("aria-pressed"), id).toBe("true");
    }
    const fs = q(on.container, "kb-term-fullscreen")!;
    expect(fs.hasAttribute("aria-pressed")).toBe(false);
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
    const what = "Read the session as a conversation. The prompt stays under it.";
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
    // bar `barW`; the app's CSS is not loaded, so the bar's text has no floor and a rule no width: the
    // room for the toolbar is the whole bar.
    let barW = 2000;
    /** A status chip's own width. */
    let chipW = 60;
    let observers: Array<{ cb: () => void; targets: Set<Element> }> = [];
    /** What the browser does when the box with this test id changed size: each observer that watches it is told once. */
    const changed = (testId: string): void => {
      for (const o of observers) if (Array.from(o.targets).some((t) => t.getAttribute("data-testid") === testId)) o.cb();
    };
    const fire = (): void => changed("kb-term-bar");
    let restore: Array<() => void> = [];
    beforeEach(() => {
      barW = 2000;
      chipW = 60;
      observers = [];
      vi.stubGlobal(
        "ResizeObserver",
        class {
          targets = new Set<Element>();
          constructor(cb: () => void) {
            observers.push({ cb, targets: this.targets });
          }
          observe(el: Element) {
            this.targets.add(el);
          }
          disconnect() {
            this.targets.clear();
          }
          unobserve(el: Element) {
            this.targets.delete(el);
          }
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
        // A chip in the row is squeezed by it, as flex does; one out of the row has its own width.
        if (el.classList.contains("kb-term__schip")) return el.closest("[data-chips='0']") ? chipW : 5;
        if (el.classList.contains("kb-term__caption-text")) return 70;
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
      // The one rule of terminal.css the sums need: the chips are a list, which a browser indents on its own.
      const reset = document.createElement("style");
      reset.textContent = ".kb-term__chips { margin: 0; padding: 0; }";
      document.head.append(reset);
      restore.push(() => reset.remove());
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
        // Find unmounts with the keyboard in it: the panel had no icon in sight to give it to.
        rerender(withFind(false));
        expect(findAttr(container)).toBeNull();
        expect(fold(container).split(" ")).toContain("find");
        expect(document.activeElement).toBe(q(container, "kb-term-more"));

        // A bar that is wide again by the time Find closes: its icon is in the bar and takes the focus.
        rerender(withFind(true));
        expect(findAttr(container)).toBe("over");
        q(container, "kb-term-find-input")!.focus();
        barW = ALL;
        rerender(withFind(false));
        expect(fold(container)).toBe("");
        expect(document.activeElement).toBe(q(container, "kb-term-find-toggle"));

        // The panel gave the keyboard to the terminal: it stays there.
        barW = 3 * 24;
        rerender(withFind(true));
        resize(3 * 24);
        expect(findAttr(container)).toBe("over");
        q(container, "pane")!.focus();
        rerender(withFind(false));
        expect(document.activeElement).toBe(q(container, "pane"));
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

    it("the state's caption gets its room before the first chip, and its text is out of the bar while it has none", () => {
      const { container } = render(
        <TermHeader compact={false} harness="omp" phase="ended" caption="exited (code 1)" chips={[{ id: "model", label: "m", title: "model" }]} bar={everything()} moreItems={moreItems} actions={slot}>
          <button data-testid="kb-term-close" aria-label="Close" />
        </TermHeader>,
      );
      // No panels here: 13 icons. The caption's text is 70 px, the chip 60, each with 2 px kept free.
      const icons = 13 * 24;
      const at = (w: number): [string | null, string | null] => {
        resize(w);
        const bar = q(container, "kb-term-bar")!;
        return [bar.getAttribute("data-drop"), bar.getAttribute("data-chips")];
      };
      expect(at(icons)).toEqual(["caption", "0"]);
      expect(at(icons + 72)).toEqual([null, "0"]);
      expect(at(icons + 72 + 61)).toEqual([null, "0"]);
      expect(at(icons + 72 + 62)).toEqual([null, "1"]);
    });

    describe("a drag of the window edge", () => {
      const CHIPS = [
        { id: "model" as const, label: "claude-fable-5", title: "model" },
        { id: "context" as const, label: "ctx 62%", title: "context" },
        { id: "cost" as const, label: "$4.37", title: "cost" },
      ];
      /** Every chip here, with the 2 px the row keeps free before the first. */
      const ALL_CHIPS = 2 + 3 * 60;
      let commits = 0;
      beforeEach(() => {
        commits = 0;
      });
      const rail = { termId: "", harness: "omp", railToggle: { open: true, toggle: noop, controlsId: "r1" } };
      const header = (o: { chips?: typeof CHIPS; bar?: BarAct[]; grid?: string; find?: React.ReactNode; slot?: React.ReactNode } = {}) => (
        <Profiler
          id="header"
          onRender={() => {
            commits += 1;
          }}
        >
          <TermRailContext.Provider value={rail}>
            <TermHeader
              compact={false}
              harness="omp"
              project="kb"
              phase="live"
              progTitle="vim notes.md"
              chips={o.chips ?? CHIPS}
              bar={o.bar ?? everything()}
              moreItems={moreItems}
              actions={"slot" in o ? o.slot : slot}
              find={o.find}
              readouts={<span data-testid="kb-term-grid">{o.grid ?? "80x24"}</span>}
            >
              <button data-testid="kb-term-close" aria-label="Close" />
            </TermHeader>
          </TermRailContext.Provider>
        </Profiler>
      );
      const LAY = ["data-fold", "data-squeeze", "data-chips", "data-drop", "data-find", "data-note"];
      const lay = (c: HTMLElement): Array<string | null> => LAY.map((name) => q(c, "kb-term-bar")!.getAttribute(name));
      const settle = (): void => {
        commits = 0;
        h.icons = [];
      };

      it("renders nothing while no icon folds, though chips and texts come and go; the icon that folds costs one commit and no other icon a render", () => {
        const { container } = render(header());
        resize(ALL + ALL_CHIPS + 60);
        expect(lay(container)).toEqual([null, null, "3", null, null, null]);
        settle();
        const styles = vi.spyOn(window, "getComputedStyle");
        try {
          const seen = new Set<string>();
          for (let w = ALL + ALL_CHIPS + 60; w >= ALL; w -= 11) {
            resize(w);
            seen.add(lay(container).join("|"));
          }
          // The bar did change on the way: the chips, the title and the project each lost their room.
          expect(seen.size).toBeGreaterThan(4);
          expect(commits).toBe(0);
          expect(h.icons).toEqual([]);
          resize(ALL - 1);
          expect(fold(container)).toBe("end");
          expect(commits).toBe(1);
          expect(h.icons).toEqual([]);
          resize(ALL);
          expect(fold(container)).toBe("");
          expect(commits).toBe(2);
          expect(h.icons).toEqual(["End"]);
          // No item was measured again: the widths of what the bar holds do not depend on its own.
          expect(styles).not.toHaveBeenCalled();
        } finally {
          styles.mockRestore();
        }
      });

      it("has at each width, on the way down and back up, the layout a bar mounted at that width gets, one commit per change of the fold", () => {
        // Everything shown; one chip; one icon folded; Find folded; the text squeezed; the last step.
        const widths = [ALL + ALL_CHIPS + 60, ALL + 2 + 60, ALL - 1, ALL - 6 * 24, 6 * 24 - 1, 24];
        const mounted = new Map(
          widths.map((w) => {
            barW = w;
            const fresh = render(header());
            const want = { lay: lay(fresh.container), icons: shown(fresh.container) };
            fresh.unmount();
            return [w, want];
          }),
        );
        expect(new Set([...mounted.values()].map((m) => m.lay.join("|"))).size).toBe(widths.length);
        barW = 2000;
        const { container } = render(header());
        for (const w of [...widths, ...[...widths].reverse()]) {
          const last = fold(container);
          settle();
          resize(w);
          expect({ lay: lay(container), icons: shown(container) }, `at ${w}`).toEqual(mounted.get(w));
          expect(commits, `commits at ${w}`).toBe(fold(container) === last ? 0 : 1);
        }
      });

      it("counts a chip at its own width, not at what a crowded row had squeezed it to", () => {
        barW = ALL + 2 + 60;
        const { container } = render(header());
        expect(lay(container)[2]).toBe("1");
      });

      it("a chip that arrives is laid out at once, with no resize; the readouts, which take no room, are not a change", async () => {
        const { container, rerender } = render(header({ chips: CHIPS.slice(0, 1) }));
        resize(ALL + ALL_CHIPS);
        expect(lay(container)[2]).toBe("1");
        await act(async () => rerender(header()));
        expect(lay(container)[2]).toBe("3");
        const styles = vi.spyOn(window, "getComputedStyle");
        try {
          await act(async () => rerender(header({ grid: "120x40" })));
          expect(q(container, "kb-term-grid")!.textContent).toBe("120x40");
          resize(ALL + ALL_CHIPS - 1);
          expect(lay(container)[2]).toBe("2");
          expect(styles).not.toHaveBeenCalled();
        } finally {
          styles.mockRestore();
        }
      });

      it("text that gets wider with the same words (a web font arriving) is measured again: a box that never flexes tells", () => {
        const { container } = render(header());
        resize(ALL + ALL_CHIPS);
        expect(lay(container)[2]).toBe("3");
        chipW = 80;
        act(() => changed("kb-term-harness"));
        expect(lay(container)[2]).toBe("2");
      });

      it("keeps the focus on the icon until it folds, then on More; the page never gets it", () => {
        const { container } = render(header());
        resize(ALL);
        q(container, "kb-term-find-toggle")!.focus();
        for (let w = ALL; w >= 5 * 24; w -= 7) {
          resize(w);
          const icon = q(container, "kb-term-find-toggle");
          expect(document.activeElement, `at ${w}`).toBe(icon ?? q(container, "kb-term-more"));
        }
        expect(q(container, "kb-term-find-toggle")).toBeNull();
      });

      it("a Find that takes the bar over with nothing to fold renders nothing and still hands the focus over, and back on closing", () => {
        const bar: BarAct[] = [
          { id: "conversation", onClick: noop },
          { id: "fullscreen", onClick: noop },
        ];
        const box = (
          <span className="kb-term__find" role="search">
            <input data-testid="kb-term-find-input" aria-label="Find in terminal" style={{ fontSize: "10px" }} />
            <FindNote note="" />
            <button data-testid="kb-term-find-prev" aria-label="Previous match" />
            <button data-testid="kb-term-find-next" aria-label="Next match" />
            <button data-testid="kb-term-find-close" aria-label="Close find" />
          </span>
        );
        const { container, rerender } = render(header({ bar, find: box, slot: undefined }));
        // Conversation, Full screen, Panels, More and Close, and the Find box.
        const least = 5 * 24 + FIND_W;
        resize(least);
        expect(lay(container)[4]).toBe("inline");
        q(container, "term-rail-toggle")!.focus();
        settle();
        resize(least - 1);
        expect(lay(container)[4]).toBe("over");
        expect(fold(container)).toBe("");
        expect(commits).toBe(0);
        expect(document.activeElement).toBe(q(container, "kb-term-find-input"));
        rerender(header({ bar, slot: undefined }));
        expect(lay(container)[4]).toBeNull();
        expect(document.activeElement).toBe(q(container, "kb-term-more"));
      });

      it("an icon whose look did not change does not render with the panel, and still runs the panel's latest handler", () => {
        const old = vi.fn();
        const now = vi.fn();
        const { container, rerender } = render(header({ bar: everything({ fit: { onClick: old }, find: { pressed: false } }) }));
        settle();
        rerender(header({ bar: everything({ fit: { onClick: now }, find: { pressed: true } }) }));
        expect(h.icons).toEqual(["Find"]);
        act(() => q(container, "kb-term-fit")!.click());
        expect(old).not.toHaveBeenCalled();
        expect(now).toHaveBeenCalledTimes(1);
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
        expect(fold(container)).toBe("fit release fontDown fontUp commands expand end close find conversation terminals");
        // The way out is still there.
        expect(groups(container).window).toEqual(["Full screen"]);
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

      it("is slim: Conversation, the switcher, Find, More and the way out, in that order; the rest is folded into More from the start, and back on leaving", () => {
        const { container, rerender } = render(inFull(false));
        expect(q(container, "kb-term-bar")!.hasAttribute("data-slim")).toBe(false);
        rerender(inFull(true));
        const bar = q(container, "kb-term-bar")!;
        expect(bar.hasAttribute("data-slim")).toBe(true);
        expect(fold(container)).toBe("fit release fontDown fontUp commands expand end close");
        expect(Array.from(container.querySelectorAll<HTMLElement>(".kb-term__tgroup")).map((g) => g.dataset.group)).toEqual(["view", "tools", "tail", "window"]);
        // The Commands button is only not drawn (by the stylesheet): it owns the palette and its shortcut.
        expect(shown(container)).toEqual(["Conversation", "Commands", "Terminals", "Find", "More", "Full screen"]);
        rerender(inFull(false));
        expect(fold(container)).toBe("");
        expect(shown(container)).toHaveLength(14);
      });

      it("a control that leaves the bar on entering hands the keyboard to More; the full screen icon keeps it", () => {
        const { container, rerender } = render(inFull(false));
        q(container, "kb-term-fit")!.focus();
        rerender(inFull(true));
        expect(document.activeElement).toBe(q(container, "kb-term-more"));
        rerender(inFull(false));
        const icon = q(container, "kb-term-fullscreen")!;
        icon.focus();
        rerender(inFull(true));
        expect(q(container, "kb-term-fullscreen")).toBe(icon);
        expect(document.activeElement).toBe(icon);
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


describe("the slim bar of full screen", () => {
  const noop = (): void => {};
  const acts = (over: Partial<BarAct> = {}): BarAct[] => [
    { id: "fit", onClick: noop, ...over },
    { id: "find", onClick: noop },
    { id: "fullscreen", onClick: noop, pressed: true, keys: "Shift+F11" },
  ];
  const more = [{ id: "find", label: "Find", onSelect: noop }];
  const chips = statusChips({ model: "opus", context_pct: 42, cost_usd: 1.5, branch: "main" });
  const slim = (over: Partial<React.ComponentProps<typeof TermHeader>> = {}, binding: Binding = {}) =>
    inShell(
      <TermHeader compact={false} harness="omp" project="demo" phase="live" chips={chips} progTitle="building" bar={acts()} moreItems={more} fullscreen {...over}>
        <button data-testid="kb-term-close" aria-label="Close" />
      </TermHeader>,
      "t1",
      binding,
    );
  beforeEach(() => {
    window.localStorage.clear();
    resetHideBarForTest();
    h.named = { title: "Fix the login form", source: "derived", run: "working" };
  });
  afterEach(() => vi.useRealTimers());

  it("says the state, the name and the context, and nothing else; the rest is in the name's tooltip and description", () => {
    const { container } = render(slim({}, { sid: "s1", presumed: true }));
    expect(q(container, "kb-term-state")!.textContent).toBe("working");
    const name = q(container, "kb-term-name")!;
    expect(name.textContent).toBe("Fix the login form");
    expect(Array.from(container.querySelectorAll<HTMLElement>("[data-chip]")).map((c) => c.dataset.chip)).toEqual(["context"]);
    for (const id of ["kb-term-harness", "kb-term-project", "kb-term-title", "kb-term-caption"]) expect(q(container, id), id).toBeNull();
    expect(name.title).toBe("Fix the login form \u00b7 omp \u00b7 folder demo \u00b7 title building \u00b7 opus \u00b7 $1.50 \u00b7 main \u00b7 session linked by folder");
    expect(name.getAttribute("aria-description")).toBe("omp, folder demo, title building, opus, $1.50, main, session linked by folder");
  });

  it("a terminal with no name yet is headed by its harness, with the same tooltip", () => {
    h.named = null;
    const { container } = render(slim());
    const head = within(container).getByRole("heading", { level: 1 });
    expect(head).toBe(q(container, "kb-term-harness"));
    expect(head.title).toContain("folder demo");
    expect(q(container, "kb-term-project")).toBeNull();
  });

  it("outside full screen the bar is what it was", () => {
    const { container } = render(slim({ fullscreen: false }));
    expect(q(container, "kb-term-bar")!.hasAttribute("data-slim")).toBe(false);
    expect(container.querySelectorAll("[data-chip]")).toHaveLength(4);
    expect(q(container, "kb-term-project")!.textContent).toBe("demo");
    expect(q(container, "kb-term-name")!.title).toBe("Fix the login form");
    expect(q(container, "kb-term-name")!.hasAttribute("aria-description")).toBe(false);
    expect(q(container, "kb-term-close")).not.toBeNull();
  });

  it("the way out is an icon and a word, named whole, with its key", () => {
    const { container } = render(slim());
    const out = q(container, "kb-term-fullscreen")!;
    expect(out.textContent).toBe("Exit");
    expect(out.querySelector("svg")).not.toBeNull();
    expect(out.getAttribute("aria-label")).toBe("Exit full screen");
    expect(out.title).toBe("Exit full screen (Shift+F11)");
  });

  it("Fit asks for attention from More, where its row is", () => {
    const { container } = render(slim({ bar: acts({ attn: "mismatch", hint: "the grid leaves room unused" }) }));
    expect(q(container, "kb-term-fit")).toBeNull();
    const btn = q(container, "kb-term-more")!;
    expect(btn.getAttribute("data-attn")).toBe("mismatch");
    expect(btn.getAttribute("aria-description")).toBe("Fit to window: the grid leaves room unused");
  });

  describe("hidden", () => {
    const bar = (c: HTMLElement): HTMLElement => q(c, "kb-term-bar")!;

    it("only in full screen, and only when it was asked for", () => {
      const { container, rerender } = render(slim());
      expect(bar(container).hasAttribute("data-hide")).toBe(false);
      expect(q(container, "kb-term-bar-edge")).toBeNull();
      act(() => setHideBar(true));
      expect(bar(container).dataset.hide).toBe("away");
      expect(q(container, "kb-term-bar-edge")).not.toBeNull();
      rerender(slim({ fullscreen: false }));
      expect(bar(container).hasAttribute("data-hide")).toBe(false);
      expect(q(container, "kb-term-bar-edge")).toBeNull();
      expect(q(container, "kb-term-bar-over")).toBeNull();
    });

    it("the keyboard, the pointer at the edge, an open menu and an open Find bring it", async () => {
      setHideBar(true);
      const { container } = render(slim());
      expect(bar(container).dataset.hide).toBe("away");
      act(() => void q(container, "kb-term-bar-edge")!.dispatchEvent(new MouseEvent("pointerover", { bubbles: true })));
      expect(bar(container).dataset.hide).toBe("shown");
      cleanup();
      const b = render(slim());
      act(() => q(b.container, "kb-term-find-toggle")!.focus());
      expect(bar(b.container).dataset.hide).toBe("shown");
      cleanup();
      const c = render(slim());
      await act(async () => q(c.container, "kb-term-more")!.click());
      expect(bar(c.container).dataset.hide).toBe("shown");
      cleanup();
      const d = render(slim());
      expect(bar(d.container).dataset.hide).toBe("away");
      d.rerender(slim({ find: <span className="kb-term__find" /> }));
      expect(bar(d.container).dataset.hide).toBe("shown");
    });

    it("a press on the strip at the edge does not take the keyboard from the terminal", () => {
      setHideBar(true);
      const { container } = render(slim());
      const press = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
      act(() => void q(container, "kb-term-bar-edge")!.dispatchEvent(press));
      expect(press.defaultPrevented).toBe(true);
    });

    it("a small notice says that the agent waits, or that the connection is lost, while the bar is away; no other state does", () => {
      setHideBar(true);
      const { container, rerender } = render(slim());
      expect(q(container, "kb-term-bar-notice")).toBeNull();
      rerender(slim({ needsYou: true }));
      expect(q(container, "kb-term-bar-notice")!.textContent).toBe("needs you");
      act(() => q(container, "kb-term-find-toggle")!.focus());
      expect(q(container, "kb-term-bar-notice"), "the pill says it").toBeNull();
      cleanup();
      const b = render(slim({ phase: "connecting" }));
      expect(q(b.container, "kb-term-bar-notice"), "a first connection is not a lost one").toBeNull();
      b.rerender(slim({ phase: "live" }));
      for (const [phase, word] of [["reconnecting", "reconnecting"], ["connecting", "connecting"], ["expired", "signed out"], ["blocked", "blocked"]] as const) {
        b.rerender(slim({ phase }));
        expect(q(b.container, "kb-term-bar-notice")!.textContent, phase).toBe(word);
        expect(q(b.container, "kb-term-bar-notice")!.dataset.kind).toBe("lost");
      }
      b.rerender(slim({ phase: "ended" }));
      expect(q(b.container, "kb-term-bar-notice")).toBeNull();
    });

    it("says for a moment how to get it and how to leave, once, and not again for the next terminal", () => {
      vi.useFakeTimers();
      setHideBar(true);
      const { container } = render(slim());
      expect(q(container, "kb-term-bar-hint")!.textContent).toMatch(/top edge.*F6.*Shift\+F11 leaves full screen/);
      act(() => void vi.advanceTimersByTime(BAR_HINT_MS));
      expect(q(container, "kb-term-bar-hint")).toBeNull();
      cleanup();
      const next = render(slim());
      expect(q(next.container, "kb-term-bar-hint")).toBeNull();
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

  it("tells the list row at once where the runner reports titles, once per title and not per spinner step", () => {
    editsOf(QC).titles.set("t9", { title: "Old task", sid: "s-9", read: 0, noted: 0, saved: true });
    QC.setQueryData(["terms"], [mkTerm("t9", { session_id: "s-9", title: "Old task" })]);
    const row = () => QC.getQueryData<TermRow[]>(["terms"])![0];
    const { rerender } = mountIn("t9", false, "\u2810 New task", { sid: "s-9" });
    const told = row();
    expect(told.title).toBe("New task");
    rerender(tree("t9", false, "\u2819 New task", { sid: "s-9" }));
    expect(row()).toBe(told);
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

  it("what a caption adds to the pill's word still renders, without the word", () => {
    const cases: Array<[string, string, string | null]> = [
      ["connecting", "connecting", null],
      ["reconnecting", "reconnecting in 3s (slow link)", "in 3s (slow link)"],
      ["reconnecting", "cannot reach terminal, retrying (reconnecting in 8s)", "cannot reach terminal, retrying (reconnecting in 8s)"],
      ["ended", "exited (code 3)", "exited (code 3)"],
      ["expired", "signed out, reload", "reload"],
    ];
    for (const [phase, caption, want] of cases) {
      const { container, unmount } = render(<TermHeader compact={false} harness="omp" phase={phase} caption={caption} chips={[]} />);
      expect(q(container, "kb-term-caption")?.textContent ?? null, caption).toBe(want);
      unmount();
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

describe("the Panels button", () => {
  it("does not take the keyboard at a mouse press", () => {
    const { container } = render(
      <TermRailContext.Provider value={{ termId: "", harness: "omp", railToggle: { open: true, toggle: () => {}, controlsId: "r1" } }}>
        <TermHeader compact={false} harness="omp" phase="live" chips={[]} />
      </TermRailContext.Provider>,
    );
    const button = container.querySelector('[data-testid="term-rail-toggle"]')!;
    // False: the press is prevented, so the focus does not move.
    expect(button.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }))).toBe(false);
  });
});

describe("the project's word in the bar", () => {
  afterEach(() => act(forgetProjectHere));
  const bar = () => (
    <MemoryRouter>{inShell(<TermHeader compact={false} harness="omp" project="copy" phase="live" chips={[]} />)}</MemoryRouter>
  );

  it("leads to the documents of the project when it has some, and is a plain word otherwise", () => {
    const { container } = render(bar());
    expect(q(container, "kb-term-project")!.textContent).toBe("copy");
    expect(q(container, "kb-term-project-docs")).toBeNull();
    act(() =>
      setProjectHere({ place: "terminal:t1", onPage: true, project: "garden", label: "garden", corpora: ["plans"], outside: [] }),
    );
    const link = q(container, "kb-term-project-docs")!;
    expect(link.getAttribute("href")).toBe("/?kb=plans");
    expect(link.title).toBe("Documents of garden. Opens plans");
    expect(q(container, "kb-term-project")!.textContent).toBe("copy");
  });
});
