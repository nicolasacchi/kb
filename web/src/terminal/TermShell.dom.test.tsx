// @vitest-environment jsdom
//
// BSHELL — the shell's layout contract: slots, the desktop rail (roving tabs,
// its three modes open / mini / closed, persistence) and the phone's non-modal
// bottom layer (collapsed by default, content mounted only while expanded).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { TermShell, RAIL_TAB_KEY } from "./TermShell";
import { RAIL_MINI_KEY, RAIL_OPEN_KEY } from "./sideChoice";
import { __resetPaneRoom } from "./usePaneRoom";
import { onLayout } from "./layoutSignal";
const closeReq = vi.hoisted(() => vi.fn());
vi.mock("@kb/ui/useCloseRequest", () => ({ useCloseRequest: closeReq }));
// The real Conversation tab needs a query client; these tests pin the shell
// itself against the placeholders (the tab has its own tests).
vi.mock("./rail/registerTabs", () => ({}));
// DISP24: the control banner (a query consumer) has its own tests; here the shell is pinned without a client.
vi.mock("../components/dispatch/ControlBanner", () => ({ ControlBanner: () => null }));
// The mini rail reads its terminal's row from the shared hub join (two queries); its facts have their own tests.
const hub = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("./hub/useSwitchRows", () => ({ useSwitchRows: () => hub.rows }));
// CONVNEED: the banner has its own tests; here only the shell wiring is pinned.
vi.mock("./needs/NeedsYouBanner", () => ({
  NeedsYouBanner: ({ onJump }: { onJump: () => void }) => (
    <div data-testid="needs-you">
      <button type="button" data-testid="needs-you-jump" onClick={onJump} />
    </div>
  ),
}));
// Where the strip's button goes is `useAskJump`'s; here it is the turn that asks.
vi.mock("./needs/useAskJump", () => ({
  useAskJump: (o: { toConversation: () => void }) => ({ busy: null, go: () => o.toConversation() }),
}));
vi.mock("../hooks/useConversation", () => ({ useConversation: () => ({ data: undefined }) }));
vi.mock("../hooks/useDispatch", () => ({ useBoardAsk: () => null }));
import { hasPendingJump, missPendingJump, resetPendingJumpForTests } from "./needs/pendingJump";
import { registerRailTab, resetRailTabs } from "./rail/registry";
import { useTermRail } from "./rail/context";
import { noteAttached, resetJustAttached } from "./files/justAttachedStore";

function media(matches: boolean) {
  vi.stubGlobal(
    "matchMedia",
    (q: string) =>
      ({ matches, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
}

beforeEach(() => {
  window.localStorage.clear();
  // Wide enough that the terminal never needs the rail's room (usePaneRoom.dom.test.tsx has the narrow window).
  vi.stubGlobal("innerWidth", 1920);
  __resetPaneRoom();
  media(false);
  hub.rows = [];
});
afterEach(() => {
  cleanup();
  resetJustAttached();
  resetPendingJumpForTests();
  resetRailTabs();
  vi.unstubAllGlobals();
});

const shell = (extra: Partial<React.ComponentProps<typeof TermShell>> = {}) => (
  <TermShell termId="t1" harness="claude" {...extra}>
    <div data-testid="pane">pane</div>
  </TermShell>
);

describe("the picture that was just attached", () => {
  const card = () => screen.queryByTestId("just-attached");
  const put = () => act(() => noteAttached("t1", [{ path: "/up/a.png", bytes: 9_000_000 }]));

  it.each(["claude", "omp"])("with %s it has its card in the open panel, whichever tab is open; the tab stays until Show in Files", (harness) => {
    render(shell({ harness }));
    fireEvent.click(screen.getByTestId("term-tab-knowledge"));
    const at = document.activeElement;
    put();
    expect(card()!.closest("aside")).toBe(screen.getByTestId("term-shell").querySelector(".kb-termshell__rail"));
    expect(screen.getByTestId("term-tab-knowledge").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(at);
    fireEvent.click(screen.getByTestId("term-tab-changes"));
    expect(card()).not.toBeNull();
    fireEvent.click(screen.getByTestId("just-attached-show"));
    expect(screen.getByTestId("term-tab-files").getAttribute("aria-selected")).toBe("true");
    expect(card()).toBeNull();
  });

  it("a shrunk panel has the mark, a closed one stays closed, and the phone's sheet has no card", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    const { unmount } = render(shell());
    put();
    expect(card()).toBeNull();
    expect(screen.getByTestId("mini-fresh")).toBeTruthy();
    unmount();
    window.localStorage.setItem(RAIL_OPEN_KEY, "0");
    const closed = render(shell());
    put();
    expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("closed");
    expect(card()).toBeNull();
    closed.unmount();
    media(true);
    render(shell());
    put();
    expect(screen.getByTestId("term-sheet").getAttribute("data-open")).toBe("0");
    fireEvent.click(screen.getByTestId("term-sheet-handle"));
    expect(card()).toBeNull();
  });
});

describe("TermShell slots", () => {
  it("carries the workspace label and renders header, pane, rail in order", () => {
    render(shell({ header: <div data-testid="hdr">h</div> }));
    const root = screen.getByTestId("term-shell");
    expect(root.getAttribute("aria-label")).toBe("Terminal workspace");
    expect(root.getAttribute("data-kb-term-layout")).toBe("desktop");
    const order = ["hdr", "pane"].map((id) => screen.getByTestId(id));
    expect(order[0].compareDocumentPosition(order[1]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const rail = root.querySelector("aside") as HTMLElement;
    expect(order[1].compareDocumentPosition(rail) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("renders no shell status chips: they have one home, the header", () => {
    render(shell());
    expect(screen.queryByRole("list")).toBeNull();
  });
});

describe("TermShell desktop rail", () => {
  it("has six tabs with the placeholder panel and roving arrow keys", () => {
    render(shell());
    const tabs = screen.getAllByRole("tab");
    // VIS2: icon-only tabs keep their name through aria-label; only the selected one shows its label.
    expect(tabs.map((t) => t.getAttribute("aria-label") ?? t.textContent)).toEqual([
      "Now",
      "Conversation",
      "Agents",
      "Changes",
      "Files",
      "Knowledge",
    ]);
    expect(tabs.map((t) => t.textContent)).toEqual(["", "Conversation", "", "", "", ""]);
    expect(tabs.map((t) => t.getAttribute("title"))).toEqual(["Now", "Conversation", "Agents", "Changes", "Files", "Knowledge"]);
    expect(tabs.every((t) => t.querySelector("svg") !== null)).toBe(true);
    expect(tabs[1].getAttribute("aria-label")).toBeNull();
    expect(tabs[0].getAttribute("aria-label")).toBe("Now");
    expect(screen.getByRole("tablist")).toBeTruthy();
    expect(screen.getByTestId("rail-placeholder-conversation").textContent).toBe("Coming soon");
    expect(tabs.map((t) => t.getAttribute("tabindex"))).toEqual(["-1", "0", "-1", "-1", "-1", "-1"]);
    fireEvent.keyDown(tabs[1], { key: "ArrowRight" });
    expect(screen.getByTestId("rail-placeholder-agents")).toBeTruthy();
    expect(screen.getAllByRole("tab")[2].getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(screen.getAllByRole("tab")[2]);
    fireEvent.keyDown(screen.getAllByRole("tab")[2], { key: "End" });
    expect(screen.getByTestId("rail-placeholder-knowledge")).toBeTruthy();
    fireEvent.keyDown(screen.getAllByRole("tab")[5], { key: "ArrowRight" });
    expect(screen.getByTestId("rail-placeholder-now")).toBeTruthy();
    fireEvent.keyDown(screen.getAllByRole("tab")[0], { key: "ArrowLeft" });
    expect(screen.getByTestId("rail-placeholder-knowledge")).toBeTruthy();
    fireEvent.keyDown(screen.getAllByRole("tab")[5], { key: "Home" });
    expect(screen.getByTestId("rail-placeholder-now")).toBeTruthy();
  });

  it("the rail context carries the terminal id, harness and bound session id", () => {
    function Probe() {
      const c = useTermRail();
      return <div data-testid="ctx">{`${c.termId}|${c.harness}|${c.sid ?? "-"}`}</div>;
    }
    registerRailTab({ id: "conversation", label: "Conversation", node: <Probe /> });
    render(shell({ sid: "sid-9" }));
    expect(screen.getByTestId("ctx").textContent).toBe("t1|claude|sid-9");
    cleanup();
    render(shell());
    expect(screen.getByTestId("ctx").textContent).toBe("t1|claude|-");
  });

  it("the rail context's selectTab switches the shell to the named tab and persists it", () => {
    function Opener() {
      const { selectTab } = useTermRail();
      return (
        <button type="button" data-testid="open-knowledge" onClick={() => selectTab?.("knowledge")}>
          go
        </button>
      );
    }
    registerRailTab({ id: "now", label: "Now", node: <Opener /> });
    registerRailTab({ id: "knowledge", label: "Knowledge", node: <div data-testid="real-knowledge" /> });
    window.localStorage.setItem(RAIL_TAB_KEY, "now");
    render(shell());
    expect(screen.queryByTestId("real-knowledge")).toBeNull();
    fireEvent.click(screen.getByTestId("open-knowledge"));
    expect(screen.getByTestId("real-knowledge")).toBeTruthy();
    expect(screen.getByTestId("term-tab-knowledge").getAttribute("aria-selected")).toBe("true");
    expect(window.localStorage.getItem(RAIL_TAB_KEY)).toBe("knowledge");
  });

  it("the stored tab Board, which is gone, opens Now, where its questions are; Commands is the first choice again", () => {
    for (const [stored, shown] of [["board", "now"], ["commands", "conversation"]]) {
      window.localStorage.setItem(RAIL_TAB_KEY, stored);
      render(shell());
      expect(screen.getByTestId(`term-tab-${shown}`).getAttribute("aria-selected"), stored).toBe("true");
      cleanup();
    }
  });

  it("the closed panel's button says how many questions wait; an open one, or its strip, has the number itself", () => {
    let n = 0;
    registerRailTab({ id: "now", label: "Now", useQuestions: () => n, node: <div /> });
    const { rerender } = render(shell());
    const toggle = screen.getByTestId("term-rail-toggle");
    n = 2;
    rerender(shell());
    expect(toggle.textContent).toBe("Hide panels");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-label")).toBe("Show panels, 2 questions for you");
    expect(toggle.querySelector(".kb-panel__badge")?.textContent).toBe("2");
    n = 0;
    rerender(shell());
    expect(toggle.textContent).toBe("Show panels");
    expect(toggle.getAttribute("aria-label")).toBeNull();
  });

  it("on a phone the closed sheet's handle says it", () => {
    media(true);
    registerRailTab({ id: "now", label: "Now", useQuestions: () => 1, node: <div /> });
    render(shell());
    const handle = screen.getByTestId("term-sheet-handle");
    expect(handle.getAttribute("aria-label")).toBe("Show panels, 1 question for you");
    expect(handle.querySelector(".kb-panel__badge")?.textContent).toBe("1");
    fireEvent.click(handle);
    expect(handle.getAttribute("aria-label")).toBe("Hide panels, Conversation");
    expect(handle.querySelector(".kb-panel__badge")).toBeNull();
  });

  it("a registered tab replaces its placeholder", () => {
    registerRailTab({ id: "files", label: "Files", badge: 2, node: <div data-testid="real-files" /> });
    render(shell());
    fireEvent.click(screen.getByTestId("term-tab-files"));
    expect(screen.getByTestId("real-files")).toBeTruthy();
    expect(screen.getByTestId("term-tab-files").textContent).toContain("2");
  });

  it("a useBadge hook badges its tab live and only above zero", () => {
    let n: number | undefined = 0;
    registerRailTab({ id: "knowledge", label: "Knowledge", useBadge: () => n, node: <div /> });
    const { rerender } = render(shell());
    expect(screen.getByTestId("term-tab-knowledge").querySelector(".kb-panel__badge")).toBeNull();
    n = 3;
    rerender(shell());
    expect(screen.getByTestId("term-tab-knowledge").querySelector(".kb-panel__badge")?.textContent).toBe("3");
    n = undefined;
    rerender(shell());
    expect(screen.getByTestId("term-tab-knowledge").querySelector(".kb-panel__badge")).toBeNull();
    expect(screen.getByTestId("term-tab-files").querySelector(".kb-panel__badge")).toBeNull();
  });

  it("the toggle collapses the rail, hides the panel and persists across a remount", () => {
    const { unmount } = render(shell());
    const toggle = screen.getByTestId("term-rail-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("tabpanel")).toBeNull();
    expect(window.localStorage.getItem(RAIL_OPEN_KEY)).toBe("0");
    unmount();
    render(shell());
    expect(screen.getByTestId("term-rail-toggle").getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("tabpanel")).toBeNull();
  });

  it("persists the open tab, and corrupt stored values fall back", () => {
    const { unmount } = render(shell());
    fireEvent.click(screen.getByTestId("term-tab-knowledge"));
    expect(window.localStorage.getItem(RAIL_TAB_KEY)).toBe("knowledge");
    unmount();
    render(shell());
    expect(screen.getByTestId("rail-placeholder-knowledge")).toBeTruthy();
    cleanup();
    window.localStorage.setItem(RAIL_TAB_KEY, "bogus");
    window.localStorage.setItem(RAIL_OPEN_KEY, "maybe");
    window.localStorage.setItem(RAIL_MINI_KEY, "maybe");
    render(shell());
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
    expect(screen.getByTestId("term-rail-toggle").getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("open");
  });

  // The Commands tab is gone (its list is the palette's), and a browser may still have it as its open tab.
  it.each(["claude", "omp", "shell"])("a stored Commands tab opens Conversation, on the computer and on the phone (%s)", (harness) => {
    window.localStorage.setItem(RAIL_TAB_KEY, "commands");
    const { unmount } = render(shell({ harness }));
    expect(screen.queryByTestId("term-tab-commands")).toBeNull();
    expect(screen.getByTestId("term-tab-conversation").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
    unmount();
    media(true);
    render(shell({ harness }));
    fireEvent.click(screen.getByTestId("term-sheet-handle"));
    expect(screen.queryByTestId("term-tab-commands")).toBeNull();
    expect(screen.getByRole("tabpanel").textContent).toBe("Coming soon");
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
  });
});

describe("TermShell tells the layout signal about the reader's own panel gestures, and about nothing else", () => {
  const heard: string[] = [];
  let stop: () => void = () => {};
  beforeEach(() => {
    heard.length = 0;
    stop = onLayout((cause) => heard.push(cause));
  });
  afterEach(() => stop());

  it("mounting, in any stored mode, announces nothing", () => {
    for (const [open, mini] of [["1", "0"], ["1", "1"], ["0", "0"]]) {
      window.localStorage.setItem(RAIL_OPEN_KEY, open);
      window.localStorage.setItem(RAIL_MINI_KEY, mini);
      const { unmount } = render(shell());
      unmount();
    }
    expect(heard).toEqual([]);
  });

  it("the toggle, Shrink, Expand, a mini tab and Hide each announce once, as the right panel", () => {
    render(shell());
    fireEvent.click(screen.getByTestId("term-rail-toggle"));
    fireEvent.click(screen.getByTestId("term-rail-toggle"));
    expect(heard).toEqual(["right-panel", "right-panel"]);
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(heard).toHaveLength(4);
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(screen.getByTestId("mini-tab-knowledge"));
    expect(heard).toHaveLength(6);
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(screen.getByTestId("term-rail-hide"));
    expect(heard).toHaveLength(8);
    expect(heard.every((cause) => cause === "right-panel")).toBe(true);
  });

  it("choosing a tab in the open panel moves nothing and announces nothing", () => {
    render(shell());
    fireEvent.click(screen.getAllByRole("tab")[1]);
    expect(heard).toEqual([]);
  });
});

describe("TermShell rail modes: open, mini, closed", () => {
  const root = (): HTMLElement => screen.getByTestId("term-shell");
  const mode = (): string | null => root().getAttribute("data-rail");

  it("starts open with nothing stored, and the shrink control is not a tab and sits outside the tablist", () => {
    render(shell());
    expect(mode()).toBe("open");
    expect(screen.queryByTestId("term-rail-mini")).toBeNull();
    const shrink = screen.getByTestId("term-rail-shrink");
    expect(shrink.tagName).toBe("BUTTON");
    expect(shrink.getAttribute("aria-label")).toBe("Shrink panels");
    expect(shrink.getAttribute("role")).toBeNull();
    const tablist = screen.getByRole("tablist");
    expect(tablist.contains(shrink)).toBe(false);
    expect(tablist.compareDocumentPosition(shrink) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(shrink.compareDocumentPosition(screen.getByRole("tabpanel")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The tablist still holds exactly the six tabs, and its keys ignore the control.
    expect(Array.from(tablist.children).every((c) => c.getAttribute("role") === "tab")).toBe(true);
    fireEvent.keyDown(shrink, { key: "End" });
    expect(screen.getAllByRole("tab")[1].getAttribute("aria-selected")).toBe("true");
  });

  it("shrink turns the rail into the mini strip: stored, no tab body mounted, and it survives a remount", () => {
    registerRailTab({ id: "conversation", label: "Conversation", node: <div data-testid="conv-body" /> });
    const { unmount } = render(shell());
    expect(screen.getByTestId("conv-body")).toBeTruthy();
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    expect(mode()).toBe("mini");
    expect(window.localStorage.getItem(RAIL_MINI_KEY)).toBe("1");
    expect(window.localStorage.getItem(RAIL_OPEN_KEY)).toBe("1");
    expect(screen.getByTestId("term-rail-mini").getAttribute("aria-label")).toBe("Terminal panels, compact");
    expect(screen.queryByRole("tabpanel")).toBeNull();
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.queryByTestId("conv-body")).toBeNull();
    expect(root().querySelector(".kb-termshell__rail")).toBeNull();
    expect(screen.queryByTestId("term-rail-shrink")).toBeNull();
    // Mini is a visible mode: the toggle still says so, and still names a mounted element.
    const toggle = screen.getByTestId("term-rail-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.textContent).toBe("Hide panels");
    expect(toggle.getAttribute("aria-controls")).toBe(screen.getByTestId("term-rail-mini").id);
    unmount();
    render(shell());
    expect(mode()).toBe("mini");
    expect(screen.getByTestId("term-rail-mini")).toBeTruthy();
    expect(screen.queryByRole("tabpanel")).toBeNull();
  });

  it("the mini strip stands where the rail stood: after the pane, inside the body", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    render(shell());
    const pane = screen.getByTestId("pane");
    const strip = screen.getByTestId("term-rail-mini");
    expect(strip.parentElement).toBe(root().querySelector(".kb-termshell__body"));
    expect(pane.compareDocumentPosition(strip) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("expand brings the full rail back on the tab it had, and stores it", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    window.localStorage.setItem(RAIL_TAB_KEY, "files");
    render(shell());
    expect(mode()).toBe("mini");
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(mode()).toBe("open");
    expect(window.localStorage.getItem(RAIL_MINI_KEY)).toBe("0");
    expect(screen.queryByTestId("term-rail-mini")).toBeNull();
    expect(screen.getByRole("tabpanel")).toBeTruthy();
    expect(screen.getByTestId("rail-placeholder-files")).toBeTruthy();
    expect(screen.getByTestId("term-tab-files").getAttribute("aria-selected")).toBe("true");
  });

  it("a mini tab icon opens the full rail on that tab, and stores both", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    render(shell());
    fireEvent.click(screen.getByTestId("mini-tab-knowledge"));
    expect(mode()).toBe("open");
    expect(screen.getByTestId("rail-placeholder-knowledge")).toBeTruthy();
    expect(screen.getByTestId("term-tab-knowledge").getAttribute("aria-selected")).toBe("true");
    expect(window.localStorage.getItem(RAIL_TAB_KEY)).toBe("knowledge");
    expect(window.localStorage.getItem(RAIL_MINI_KEY)).toBe("0");
  });

  it("the mini strip shows the badge its tab shows", () => {
    registerRailTab({ id: "knowledge", label: "Knowledge", useBadge: () => 4, node: <div /> });
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    render(shell());
    expect(screen.getByTestId("mini-tab-knowledge").textContent).toBe("4");
    expect(screen.getByTestId("mini-tab-files").textContent).toBe("");
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(screen.getByTestId("term-tab-knowledge").querySelector(".kb-panel__badge")?.textContent).toBe("4");
  });

  it("hide closes the rail from mini, and the toggle returns to mini: the last visible mode", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    const { unmount } = render(shell());
    fireEvent.click(screen.getByTestId("term-rail-hide"));
    expect(mode()).toBe("closed");
    expect(window.localStorage.getItem(RAIL_OPEN_KEY)).toBe("0");
    expect(window.localStorage.getItem(RAIL_MINI_KEY)).toBe("1");
    expect(screen.queryByTestId("term-rail-mini")).toBeNull();
    const rail = root().querySelector("aside") as HTMLElement;
    expect(rail.hidden).toBe(true);
    expect(screen.queryByRole("tablist")).toBeNull();
    const toggle = screen.getByTestId("term-rail-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.getAttribute("aria-controls")).toBe(rail.id);
    // Closed survives a remount, and so does which mode comes back.
    unmount();
    render(shell());
    expect(mode()).toBe("closed");
    fireEvent.click(screen.getByTestId("term-rail-toggle"));
    expect(mode()).toBe("mini");
    expect(screen.getByTestId("term-rail-mini")).toBeTruthy();
    expect(screen.queryByRole("tabpanel")).toBeNull();
    expect(window.localStorage.getItem(RAIL_OPEN_KEY)).toBe("1");
  });

  it("the toggle from closed returns to the full rail when that was the last visible mode", () => {
    render(shell());
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    const toggle = screen.getByTestId("term-rail-toggle");
    fireEvent.click(toggle);
    expect(mode()).toBe("closed");
    fireEvent.click(toggle);
    expect(mode()).toBe("open");
    expect(screen.getByRole("tabpanel")).toBeTruthy();
    // And the toggle hides the mini strip as it hides the full rail.
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(toggle);
    expect(mode()).toBe("closed");
    expect(screen.queryByTestId("term-rail-mini")).toBeNull();
  });

  it("a control that replaces itself hands focus to its counterpart", () => {
    render(shell());
    const shrink = screen.getByTestId("term-rail-shrink");
    shrink.focus();
    fireEvent.click(shrink);
    expect(document.activeElement).toBe(screen.getByTestId("term-rail-expand"));
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(document.activeElement).toBe(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(screen.getByTestId("mini-tab-changes"));
    expect(document.activeElement).toBe(screen.getByTestId("term-tab-changes"));
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    fireEvent.click(screen.getByTestId("term-rail-hide"));
    expect(document.activeElement).toBe(screen.getByTestId("term-rail-toggle"));
  });

  it("the toggle itself never moves focus into the rail", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    window.localStorage.setItem(RAIL_OPEN_KEY, "0");
    render(shell());
    const toggle = screen.getByTestId("term-rail-toggle");
    toggle.focus();
    fireEvent.click(toggle);
    expect(screen.getByTestId("term-rail-mini")).toBeTruthy();
    expect(document.activeElement).toBe(toggle);
  });
});

describe("TermShell phone layer", () => {
  beforeEach(() => media(true));

  it("renders the pane unchanged, marks the layout phone, and starts collapsed", () => {
    render(shell());
    expect(screen.getByTestId("term-shell").getAttribute("data-kb-term-layout")).toBe("phone");
    expect(screen.getByTestId("pane")).toBeTruthy();
    expect(screen.queryByTestId("term-rail-toggle")).toBeNull();
    expect(screen.getByTestId("term-sheet-handle").getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.queryByTestId("rail-placeholder-conversation")).toBeNull();
  });

  it("has no mini strip and no shrink control, whatever desktop mode is stored, collapsed or expanded", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    render(shell());
    const root = screen.getByTestId("term-shell");
    expect(root.getAttribute("data-rail")).toBeNull();
    expect(screen.queryByTestId("term-rail-mini")).toBeNull();
    expect(screen.queryByTestId("term-rail-shrink")).toBeNull();
    expect(root.querySelector("aside")).toBeNull();
    fireEvent.click(screen.getByTestId("term-sheet-handle"));
    expect(screen.getAllByRole("tab")).toHaveLength(6);
    expect(screen.getByRole("tabpanel")).toBeTruthy();
    expect(screen.queryByTestId("term-rail-mini")).toBeNull();
    expect(screen.queryByTestId("term-rail-shrink")).toBeNull();
    expect(screen.queryByTestId("term-rail-expand")).toBeNull();
    // The sheet's tablist is the sheet body's own first child, as it always was (no desktop strip wrapper).
    expect(screen.getByRole("tablist").parentElement?.classList.contains("kb-termshell__sheet-body")).toBe(true);
    expect(window.localStorage.getItem(RAIL_MINI_KEY)).toBe("1");
  });

  it("registers a close request only while expanded, and invoking it collapses", () => {
    render(shell());
    const last = () => closeReq.mock.calls[closeReq.mock.calls.length - 1];
    expect(last()[0]).toBe(false);
    fireEvent.click(screen.getByTestId("term-sheet-handle"));
    expect(last()[0]).toBe(true);
    act(() => last()[1]());
    expect(screen.getByTestId("term-sheet-handle").getAttribute("aria-expanded")).toBe("false");
    expect(last()[0]).toBe(false);
  });

  it("expanding mounts the tab content; collapsing unmounts it again", () => {
    render(shell());
    const handle = screen.getByTestId("term-sheet-handle");
    fireEvent.click(handle);
    expect(handle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getAllByRole("tab")).toHaveLength(6);
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
    fireEvent.click(handle);
    expect(handle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByTestId("rail-placeholder-conversation")).toBeNull();
  });

  it("the open sheet's handle row has the open tab's name (sheetTouch.css shows it where the strip cannot); closed it has none", () => {
    render(shell());
    const handle = screen.getByTestId("term-sheet-handle");
    expect(handle.textContent).toBe("");
    fireEvent.click(handle);
    expect(handle.textContent).toBe("Conversation");
    // What a press does comes first in its name for a screen reader.
    expect(handle.getAttribute("aria-label")).toBe("Hide panels, Conversation");
    fireEvent.click(screen.getByTestId("term-tab-files"));
    expect(handle.textContent).toBe("Files");
    fireEvent.click(handle);
    expect(handle.textContent).toBe("");
  });

  it("another tab starts at the top of the panel", () => {
    render(shell());
    fireEvent.click(screen.getByTestId("term-sheet-handle"));
    const panel = screen.getByRole("tabpanel");
    panel.scrollTop = 60;
    fireEvent.click(screen.getByTestId("term-tab-conversation"));
    expect(panel.scrollTop).toBe(60);
    fireEvent.click(screen.getByTestId("term-tab-files"));
    expect(screen.getByRole("tabpanel")).toBe(panel);
    expect(panel.scrollTop).toBe(0);
  });

  it("Esc collapses only when focus is inside the layer", () => {
    render(shell());
    fireEvent.click(screen.getByTestId("term-sheet-handle"));
    const handle = screen.getByTestId("term-sheet-handle");
    handle.focus();
    fireEvent.keyDown(handle, { key: "Escape" });
    expect(handle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(handle);
    (document.activeElement as HTMLElement).blur();
    fireEvent.keyDown(screen.getByTestId("term-sheet"), { key: "Escape" });
    expect(screen.getByTestId("term-sheet-handle").getAttribute("aria-expanded")).toBe("true");
  });
});

describe("TermShell openTab (rail context): one line elsewhere on the page shows a tab", () => {
  function Pane() {
    const { openTab } = useTermRail();
    return (
      <>
        <textarea data-testid="proxy" />
        <button type="button" data-testid="line" onClick={(e) => openTab?.("agents", e.currentTarget)}>
          Agents: 2 running
        </button>
      </>
    );
  }
  const mountPane = () => {
    registerRailTab({ id: "agents", label: "Agents", node: <div data-testid="agents-body" /> });
    return render(
      <TermShell termId="t1" harness="claude">
        <Pane />
      </TermShell>,
    );
  };

  it("selects the tab in the full panel, also from the mini strip and from hidden panels", () => {
    for (const from of ["open", "mini", "closed"] as const) {
      window.localStorage.setItem(RAIL_TAB_KEY, "files");
      window.localStorage.setItem(RAIL_OPEN_KEY, from === "closed" ? "0" : "1");
      window.localStorage.setItem(RAIL_MINI_KEY, from === "mini" ? "1" : "0");
      mountPane();
      expect(screen.getByTestId("term-shell").getAttribute("data-rail"), from).toBe(from);
      fireEvent.click(screen.getByTestId("line"));
      expect(screen.getByTestId("term-shell").getAttribute("data-rail"), from).toBe("open");
      expect(screen.getByTestId("term-tab-agents").getAttribute("aria-selected")).toBe("true");
      expect(screen.getByTestId("agents-body")).toBeTruthy();
      cleanup();
    }
  });

  it("the focus goes along when it was on the line, and stays in the terminal when it was there", () => {
    mountPane();
    screen.getByTestId("proxy").focus();
    fireEvent.click(screen.getByTestId("line"));
    expect(document.activeElement).toBe(screen.getByTestId("proxy"));
    screen.getByTestId("line").focus();
    fireEvent.click(screen.getByTestId("line"));
    expect(document.activeElement).toBe(screen.getByTestId("term-tab-agents"));
  });

  it("on a phone opens the sheet on the tab, names it in the handle row, and Escape gives the focus back to the line", () => {
    media(true);
    mountPane();
    expect(screen.getByTestId("term-sheet-handle").getAttribute("aria-label")).toBe("Show panels");
    expect(screen.getByTestId("term-sheet-handle").textContent).toBe("");
    fireEvent.click(screen.getByTestId("line"));
    expect(screen.getByTestId("term-sheet").getAttribute("data-open")).toBe("1");
    expect(screen.getByTestId("agents-body")).toBeTruthy();
    const handle = screen.getByTestId("term-sheet-handle");
    expect(handle.getAttribute("aria-label")).toBe("Hide panels, Agents");
    expect(handle.textContent).toBe("Agents");
    fireEvent.click(screen.getByTestId("term-tab-files"));
    expect(handle.textContent).toBe("Files");
    fireEvent.keyDown(handle, { key: "Escape" });
    expect(document.activeElement).toBe(screen.getByTestId("line"));
  });

  it("a stored choice of the tab is read back", () => {
    window.localStorage.setItem(RAIL_TAB_KEY, "agents");
    mountPane();
    expect(screen.getByTestId("term-tab-agents").getAttribute("aria-selected")).toBe("true");
  });
});

describe("TermShell openPanels (rail context): the phone More sheet's Panels row", () => {
  function Pane() {
    const { openPanels } = useTermRail();
    return (
      <>
        <textarea data-testid="proxy" />
        <button type="button" data-testid="more" data-has={openPanels ? "1" : "0"} onClick={(e) => openPanels?.(e.currentTarget)}>
          More
        </button>
      </>
    );
  }
  const mountPane = () =>
    render(
      <TermShell termId="t1" harness="claude">
        <Pane />
      </TermShell>,
    );

  it("opens the sheet, and an input that has the focus keeps it, open and closed", () => {
    media(true);
    mountPane();
    const proxy = screen.getByTestId("proxy");
    proxy.focus();
    fireEvent.click(screen.getByTestId("more"));
    expect(screen.getByTestId("term-sheet").getAttribute("data-open")).toBe("1");
    expect(screen.getAllByRole("tab")).toHaveLength(6);
    expect(document.activeElement).toBe(proxy);
    fireEvent.click(screen.getByTestId("term-sheet-handle"));
    expect(screen.getByTestId("term-sheet").getAttribute("data-open")).toBe("0");
    expect(document.activeElement).toBe(proxy);
  });

  it("with no input focused the sheet takes the focus, and Escape gives it back to the opener without a platform close", () => {
    media(true);
    mountPane();
    fireEvent.click(screen.getByTestId("more"));
    const handle = screen.getByTestId("term-sheet-handle");
    expect(document.activeElement).toBe(handle);
    // `fireEvent` returns false when the key's default was prevented.
    expect(fireEvent.keyDown(handle, { key: "Escape" })).toBe(false);
    expect(handle.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(screen.getByTestId("more"));
  });

  it("a later close of a sheet opened by its handle does not send the focus to the old opener", () => {
    media(true);
    mountPane();
    fireEvent.click(screen.getByTestId("more"));
    const handle = screen.getByTestId("term-sheet-handle");
    fireEvent.click(handle);
    handle.focus();
    fireEvent.click(handle);
    fireEvent.click(handle);
    expect(document.activeElement).toBe(handle);
  });

  it("the desktop shell does not offer it", () => {
    mountPane();
    expect(screen.getByTestId("more").getAttribute("data-has")).toBe("0");
  });
});

describe("TermShell layout switch", () => {
  it("crossing the phone breakpoint keeps the pane mounted (same node, no remount)", () => {
    let narrow = false;
    const listeners: Array<() => void> = [];
    vi.stubGlobal(
      "matchMedia",
      (q: string) =>
        ({
          get matches() {
            return narrow;
          },
          media: q,
          addEventListener: (_: string, l: () => void) => listeners.push(l),
          removeEventListener() {},
          addListener() {},
          removeListener() {},
        }) as unknown as MediaQueryList,
    );
    render(shell());
    const pane = screen.getByTestId("pane");
    expect(screen.getByTestId("term-shell").getAttribute("data-kb-term-layout")).toBe("desktop");
    narrow = true;
    act(() => listeners.forEach((l) => l()));
    expect(screen.getByTestId("term-shell").getAttribute("data-kb-term-layout")).toBe("phone");
    expect(screen.getByTestId("pane")).toBe(pane);
    expect(pane.isConnected).toBe(true);
  });
});

describe("TermShell needs-you banner", () => {
  const follows = (a: HTMLElement, b: HTMLElement) =>
    !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);

  it("sits between the bar and the body, outside the rail", () => {
    render(shell({ header: <div data-testid="hdr">h</div> }));
    const root = screen.getByTestId("term-shell");
    const banner = screen.getByTestId("needs-you");
    expect(banner.parentElement).toBe(screen.getByTestId("term-needs-slot"));
    expect(screen.getByTestId("term-needs-slot").parentElement).toBe(root);
    expect(follows(screen.getByTestId("hdr"), banner)).toBe(true);
    expect(follows(banner, screen.getByTestId("pane"))).toBe(true);
  });

  it("is still present on the phone with the sheet collapsed, and not inside the sheet", () => {
    media(true);
    render(shell());
    expect(screen.getByTestId("term-sheet-handle").getAttribute("aria-expanded")).toBe("false");
    const banner = screen.getByTestId("needs-you");
    expect(screen.getByTestId("term-sheet").contains(banner)).toBe(false);
  });

  it("jump (desktop) selects the conversation tab, reopens a collapsed rail and requests the row focus", () => {
    window.localStorage.setItem(RAIL_TAB_KEY, "knowledge");
    window.localStorage.setItem(RAIL_OPEN_KEY, "0");
    render(shell());
    expect(screen.getByTestId("term-rail-toggle").getAttribute("aria-expanded")).toBe("false");
    expect(hasPendingJump()).toBe(false);
    fireEvent.click(screen.getByTestId("needs-you-jump"));
    expect(window.localStorage.getItem(RAIL_TAB_KEY)).toBe("conversation");
    expect(window.localStorage.getItem(RAIL_OPEN_KEY)).toBe("1");
    expect(screen.getByTestId("term-rail-toggle").getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
    expect(hasPendingJump()).toBe(true);
  });

  it("jump (desktop) from the mini strip, or from a closed rail whose last mode was mini, opens the FULL rail", () => {
    window.localStorage.setItem(RAIL_TAB_KEY, "knowledge");
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    render(shell());
    expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("mini");
    fireEvent.click(screen.getByTestId("needs-you-jump"));
    expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("open");
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
    expect(window.localStorage.getItem(RAIL_MINI_KEY)).toBe("0");
    expect(hasPendingJump()).toBe(true);
    cleanup();
    resetPendingJumpForTests();
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    window.localStorage.setItem(RAIL_OPEN_KEY, "0");
    render(shell());
    expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("closed");
    fireEvent.click(screen.getByTestId("needs-you-jump"));
    expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("open");
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
    expect(hasPendingJump()).toBe(true);
  });

  describe("from the mini strip's own 'Go to the request'", () => {
    // The strip's button is this terminal's blocked row; it is gone once the full rail replaces the strip.
    const blocked = {
      term: { id: "t1" },
      live: { session_id: "s1", blocked: true },
      run: "needs",
      activity: { run: "needs", since: null, contextPct: null, costUsd: null, background: 0 },
    };

    it("opens the full rail on Conversation and lands focus on that tab, never on the page body", () => {
      hub.rows = [blocked];
      window.localStorage.setItem(RAIL_TAB_KEY, "knowledge");
      window.localStorage.setItem(RAIL_MINI_KEY, "1");
      render(shell());
      const go = screen.getByTestId("mini-state");
      go.focus();
      fireEvent.click(go);
      expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("open");
      const tab = screen.getByTestId("term-tab-conversation");
      expect(tab.getAttribute("aria-selected")).toBe("true");
      expect(document.activeElement).toBe(tab);
      expect(hasPendingJump()).toBe(true);
    });

    it("leaves focus with the Conversation tab's own content when that took it (the pending row)", () => {
      hub.rows = [blocked];
      registerRailTab({ id: "conversation", label: "Conversation", node: <button type="button" autoFocus data-testid="pending-row" /> });
      window.localStorage.setItem(RAIL_MINI_KEY, "1");
      render(shell());
      fireEvent.click(screen.getByTestId("mini-state"));
      expect(document.activeElement).toBe(screen.getByTestId("pending-row"));
    });

    it("the banner's jump keeps focus on the banner (its button is still there)", () => {
      hub.rows = [blocked];
      window.localStorage.setItem(RAIL_MINI_KEY, "1");
      render(shell());
      const jump = screen.getByTestId("needs-you-jump");
      jump.focus();
      fireEvent.click(jump);
      expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("open");
      expect(document.activeElement).toBe(jump);
    });
  });

  it("a jump that finds no such turn puts the panel and the rail back as they were", () => {
    for (const [open, mini, rail] of [["1", "1", "mini"], ["0", "0", "closed"], ["1", "0", "open"]] as const) {
      window.localStorage.setItem(RAIL_TAB_KEY, "knowledge");
      window.localStorage.setItem(RAIL_OPEN_KEY, open);
      window.localStorage.setItem(RAIL_MINI_KEY, mini);
      render(shell());
      fireEvent.click(screen.getByTestId("needs-you-jump"));
      expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("open");
      act(() => missPendingJump());
      expect(screen.getByTestId("term-shell").getAttribute("data-rail"), rail).toBe(rail);
      expect(window.localStorage.getItem(RAIL_TAB_KEY)).toBe("knowledge");
      cleanup();
    }
  });

  it("a panel chosen after the jump stays when the jump finds nothing", () => {
    window.localStorage.setItem(RAIL_TAB_KEY, "changes");
    render(shell());
    fireEvent.click(screen.getByTestId("needs-you-jump"));
    fireEvent.click(screen.getByTestId("term-tab-knowledge"));
    act(() => missPendingJump());
    expect(window.localStorage.getItem(RAIL_TAB_KEY)).toBe("knowledge");
  });

  it("jump (phone) expands the sheet on the conversation tab", () => {
    media(true);
    window.localStorage.setItem(RAIL_TAB_KEY, "knowledge");
    render(shell());
    fireEvent.click(screen.getByTestId("needs-you-jump"));
    expect(screen.getByTestId("term-sheet-handle").getAttribute("aria-expanded")).toBe("true");
    expect(window.localStorage.getItem(RAIL_TAB_KEY)).toBe("conversation");
    expect(screen.getByTestId("rail-placeholder-conversation")).toBeTruthy();
    expect(hasPendingJump()).toBe(true);
  });
});

describe("BA11Y: rail tabs follow the WAI-ARIA tabs pattern", () => {
  const stops = (): string[] => screen.getAllByRole("tab").map((t) => t.getAttribute("tabindex") ?? "");
  const active = (): number => screen.getAllByRole("tab").findIndex((t) => t.getAttribute("aria-selected") === "true");

  it("key table: Left/Right wrap, Home/End jump, Up/Down and modified arrows are ignored, one tab stop always", () => {
    render(shell());
    const tab = (i: number): HTMLElement => screen.getAllByRole("tab")[i];
    expect(active()).toBe(1);
    fireEvent.keyDown(tab(1), { key: "ArrowDown" });
    fireEvent.keyDown(tab(1), { key: "ArrowUp" });
    fireEvent.keyDown(tab(1), { key: "ArrowRight", ctrlKey: true });
    fireEvent.keyDown(tab(1), { key: "ArrowRight", shiftKey: true });
    expect(active()).toBe(1);
    fireEvent.keyDown(tab(1), { key: "Home" });
    expect(active()).toBe(0);
    expect(stops().filter((s) => s === "0")).toHaveLength(1);
    fireEvent.keyDown(tab(0), { key: "ArrowLeft" });
    expect(active()).toBe(5);
    fireEvent.keyDown(tab(5), { key: "ArrowRight" });
    expect(active()).toBe(0);
    fireEvent.keyDown(tab(0), { key: "End" });
    expect(active()).toBe(5);
    expect(stops().filter((s) => s === "0")).toHaveLength(1);
    expect(stops()[5]).toBe("0");
  });

  it("keys from a non-tab target in the tablist are not taken", () => {
    render(shell());
    fireEvent.keyDown(screen.getByRole("tablist"), { key: "End" });
    expect(active()).toBe(1);
  });

  it("wires orientation, aria-controls and a labelled focusable tabpanel", () => {
    render(shell());
    expect(screen.getByRole("tablist").getAttribute("aria-orientation")).toBe("horizontal");
    const panel = screen.getByRole("tabpanel");
    const on = screen.getAllByRole("tab")[active()];
    expect(on.getAttribute("aria-controls")).toBe(panel.id);
    expect(panel.getAttribute("aria-labelledby")).toBe(on.id);
    expect(panel.getAttribute("tabindex")).toBe("0");
  });
});

describe("PHONEMIN onPasted (rail context)", () => {
  function PasteProbe() {
    const { onPasted } = useTermRail();
    return (
      <button type="button" data-testid="probe-paste" data-has={onPasted ? "1" : "0"} onClick={() => onPasted?.()}>
        paste
      </button>
    );
  }

  it("phone: a successful paste collapses the open sheet to its grip", () => {
    media(true);
    registerRailTab({ id: "conversation", label: "Conversation", node: <PasteProbe /> });
    render(shell());
    const handle = screen.getByTestId("term-sheet-handle");
    fireEvent.click(handle);
    expect(handle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("probe-paste").getAttribute("data-has")).toBe("1");
    fireEvent.click(screen.getByTestId("probe-paste"));
    expect(handle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.getByTestId("term-sheet").getAttribute("data-open")).toBe("0");
    expect(screen.queryByTestId("probe-paste")).toBeNull();
  });

  it("desktop: the context carries no onPasted and the rail stays put", () => {
    media(false);
    registerRailTab({ id: "conversation", label: "Conversation", node: <PasteProbe /> });
    render(shell());
    expect(screen.getByTestId("probe-paste").getAttribute("data-has")).toBe("0");
    fireEvent.click(screen.getByTestId("probe-paste"));
    expect(screen.getByTestId("probe-paste")).toBeTruthy();
    expect(screen.getByTestId("term-rail-toggle").getAttribute("aria-expanded")).toBe("true");
  });
});

describe("DK-TERM-A: the shell bar is gone exactly when the title bar hosts the toggle (one predicate)", () => {
  function ToggleProbe() {
    const { railToggle } = useTermRail();
    return railToggle ? (
      <button
        type="button"
        data-testid="probe-toggle"
        aria-expanded={railToggle.open}
        aria-controls={railToggle.controlsId}
        onClick={railToggle.toggle}
      />
    ) : (
      <i data-testid="probe-none" />
    );
  }
  const withProbe = (extra: Partial<React.ComponentProps<typeof TermShell>> = {}) => (
    <TermShell termId="t1" harness="claude" {...extra}>
      <ToggleProbe />
    </TermShell>
  );

  it("desktop with toolbarInHeader: no shell bar, no shell toggle; the context carries ONE railToggle that drives the rail", () => {
    render(withProbe({ toolbarInHeader: true, header: <div data-testid="hdr" /> }));
    const root = screen.getByTestId("term-shell");
    expect(root.getAttribute("data-toolbar")).toBe("header");
    expect(root.querySelector(".kb-termshell__bar")).toBeNull();
    expect(root.querySelector(".kb-termshell__toggle")).toBeNull();
    expect(screen.queryByTestId("term-rail-toggle")).toBeNull();
    const t = screen.getByTestId("probe-toggle");
    const rail = root.querySelector("aside") as HTMLElement;
    expect(t.getAttribute("aria-controls")).toBe(rail.id);
    expect(t.getAttribute("aria-expanded")).toBe("true");
    expect(rail.hidden).toBe(false);
    fireEvent.click(t);
    expect(screen.getByTestId("probe-toggle").getAttribute("aria-expanded")).toBe("false");
    expect(rail.hidden).toBe(true);
    expect(root.getAttribute("data-rail")).toBe("closed");
    expect(window.localStorage.getItem(RAIL_OPEN_KEY)).toBe("0");
  });

  it("railToggle.open is true in mini (a visible mode); toggle hides the strip and brings the same mode back", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    render(withProbe({ toolbarInHeader: true }));
    const root = screen.getByTestId("term-shell");
    const t = screen.getByTestId("probe-toggle");
    expect(root.getAttribute("data-rail")).toBe("mini");
    expect(t.getAttribute("aria-expanded")).toBe("true");
    expect(t.getAttribute("aria-controls")).toBe(screen.getByTestId("term-rail-mini").id);
    fireEvent.click(t);
    expect(root.getAttribute("data-rail")).toBe("closed");
    expect(t.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByTestId("term-rail-mini")).toBeNull();
    expect(t.getAttribute("aria-controls")).toBe((root.querySelector("aside") as HTMLElement).id);
    fireEvent.click(t);
    expect(root.getAttribute("data-rail")).toBe("mini");
    expect(t.getAttribute("aria-expanded")).toBe("true");
    expect(screen.queryByRole("tabpanel")).toBeNull();
    // Expanding from the strip keeps the rail visible: the title bar's button never flips.
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(root.getAttribute("data-rail")).toBe("open");
    expect(t.getAttribute("aria-expanded")).toBe("true");
  });

  it("the mini strip's hide hands focus to the title bar's toggle", () => {
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    render(withProbe({ toolbarInHeader: true }));
    fireEvent.click(screen.getByTestId("term-rail-hide"));
    expect(screen.getByTestId("term-shell").getAttribute("data-rail")).toBe("closed");
    expect(document.activeElement).toBe(screen.getByTestId("probe-toggle"));
  });

  it("phone panel with toolbarInHeader: today's bar stays, no toggle anywhere, no railToggle in the context", () => {
    media(true);
    render(withProbe({ toolbarInHeader: true, header: <div data-testid="hdr" /> }));
    const root = screen.getByTestId("term-shell");
    expect(root.getAttribute("data-kb-term-layout")).toBe("phone");
    expect(root.getAttribute("data-toolbar")).toBeNull();
    expect(root.querySelector(".kb-termshell__bar")).not.toBeNull();
    expect(screen.getByTestId("hdr")).toBeTruthy();
    expect(screen.queryByTestId("term-rail-toggle")).toBeNull();
    expect(screen.queryByTestId("probe-toggle")).toBeNull();
    expect(screen.getByTestId("probe-none")).toBeTruthy();
  });

  it("desktop without toolbarInHeader (narrow desktop): exactly today's bar and toggle, no railToggle in the context", () => {
    render(withProbe({ header: <div data-testid="hdr" /> }));
    const root = screen.getByTestId("term-shell");
    expect(root.getAttribute("data-toolbar")).toBeNull();
    const bar = root.querySelector(".kb-termshell__bar")!;
    expect(bar.querySelector(".kb-termshell__head")!.contains(screen.getByTestId("hdr"))).toBe(true);
    const toggle = screen.getByTestId("term-rail-toggle");
    expect(bar.contains(toggle)).toBe(true);
    expect(toggle.textContent).toBe("Hide panels");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.getAttribute("aria-controls")).toBe((root.querySelector("aside") as HTMLElement).id);
    expect(screen.getByTestId("probe-none")).toBeTruthy();
  });
});
