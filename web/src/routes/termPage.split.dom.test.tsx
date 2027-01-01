// @vitest-environment jsdom
//
// /terminals/<left>?beside=<right>: two terminals on one page. The panel is a stand-in that says when it is
// mounted; the shell, the terminals column, the switchers and the page are the real ones.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useNavigate, type NavigateFunction } from "react-router-dom";

vi.mock("../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: true }) as never,
}));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));

const life = vi.hoisted(() => ({
  log: [] as string[],
  /** The terminals that can take the keyboard, and those whose Conversation view is open. */
  live: new Set<string>(),
  reading: new Set<string>(),
  /** What reached a program: `<terminal>:<key>`. */
  sent: [] as string[],
  tell: new Set<() => void>(),
}));
vi.mock("../terminal/TerminalPanel.lazy", async () => {
  const { useContext, useEffect, useReducer, useRef } = await import("react");
  const { useFocusIntent } = await import("../terminal/focusIntent");
  const { ConvView } = await import("../terminal/convview/ConvView");
  const { useTermRail } = await import("../terminal/rail/context");
  const { AgentLarge } = await import("../terminal/agents/AgentLarge");
  const { AgentLargeContext } = await import("../terminal/agents/agentLarge");
  const { useIsOnlyPane } = await import("../terminal/split/paneContext");
  return {
    __esModule: true,
    default: function Panel(p: {
      termId: string;
      headerActions?: React.ReactNode;
      onClose?: () => void;
      onOpenBeside?: () => void;
      onSwapSides?: () => void;
    }) {
      const rail = useTermRail();
      const alone = useIsOnlyPane();
      const large = useContext(AgentLargeContext);
      const input = useRef<HTMLTextAreaElement>(null);
      const [, again] = useReducer((n: number) => n + 1, 0);
      useEffect(() => {
        life.tell.add(again);
        return () => void life.tell.delete(again);
      }, []);
      const focusTerm = (): void => input.current?.focus();
      useFocusIntent(p.termId, life.live.has(p.termId), focusTerm);
      useEffect(() => {
        life.log.push(`+${p.termId}`);
        return () => void life.log.push(`-${p.termId}`);
      }, [p.termId]);
      return (
        <div data-testid="kb-terminal" data-panel={p.termId} data-alone={String(alone)} data-rail-term={rail.termId} data-rail-sid={rail.sid ?? ""}>
          <div className="kb-term__bar">{p.headerActions}</div>
          <textarea
            ref={input}
            className="xterm-helper-textarea"
            aria-label={`input ${p.termId}`}
            onKeyDown={(e) => {
              e.stopPropagation();
              life.sent.push(`${p.termId}:${e.key}`);
            }}
          />
          {life.reading.has(p.termId) ? (
            <ConvView
              sid={`s-${p.termId}`}
              presumed={false}
              harness="claude"
              termId={p.termId}
              height={300}
              termFontPx={14}
              onClose={() => {}}
              onFocusTerm={focusTerm}
              onType={(text) => {
                focusTerm();
                life.sent.push(`${p.termId}:${text}`);
              }}
            />
          ) : null}
          <button type="button" aria-label={`reconnect ${p.termId}`} />
          <button type="button" aria-label={`larger ${p.termId}`} onClick={() => large?.show({ termId: p.termId, run: undefined, agent: "x1" }, null)} />
          <AgentLarge termId={p.termId} />
          <button type="button" aria-label={`close ${p.termId}`} onClick={p.onClose} />
          <button type="button" aria-label={`beside ${p.termId}`} onClick={p.onOpenBeside} />
          {p.onSwapSides ? <button type="button" aria-label={`swap ${p.termId}`} onClick={p.onSwapSides} /> : null}
        </div>
      );
    },
  };
});
vi.mock("../terminal/commands/palette/CommandsButton", () => ({ CommandsButton: () => null }));
vi.mock("../terminal/rail/registerTabs", () => ({}));

import TermPageRoute from "./termPage";
import { resetAttentionForTest } from "../hooks/useDocumentTitle";
import { onLayout } from "../terminal/layoutSignal";
import { setLabel } from "../terminal/hub/termPrefs";
import { clearPool } from "../terminal/enginePool";
import { __resetPageFullscreen, pageFullscreen } from "../terminal/pageFullscreen";
import { FOCUS_INTENT_MS, TYPING_REST_MS, askFocus, dropFocusIntent } from "../terminal/focusIntent";
import { TERM_FONT_DEFAULT, writeTermFont } from "../terminal/termFont";
import { __resetPaneRoom } from "../terminal/usePaneRoom";
import { registerRailTab, resetRailTabs } from "../terminal/rail/registry";
import { useTermRail } from "../terminal/rail/context";
import { openTerminal, seenTerminals, splitPage } from "../terminal/split/splitPage";
import { PROBLEM_TEXT } from "../terminal/split/splitModel";
import { endedOf } from "../terminal/pause/pauseTestKit";
import { setSideArrows } from "../terminal/switcher/sideArrows";
import { resetVisitsForTest } from "../terminal/switcher/visits";

const row = (id: string, over: object = {}): object => ({
  id,
  harness: "omp",
  cwd: "/srv/work/alpha",
  started_unix: 1,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: `s-${id}`,
  ...over,
});
let listRows: object[];
let go: NavigateFunction;
let qc: QueryClient;

function Where() {
  const l = useLocation();
  go = useNavigate();
  return (
    <i data-testid="where" data-state={JSON.stringify(l.state)}>
      {l.pathname + l.search}
    </i>
  );
}
function RailProbe() {
  return <b data-testid="rail-of">{useTermRail().termId}</b>;
}

const where = (): string => screen.getByTestId("where").textContent ?? "";
const panels = (): string[] => screen.queryAllByTestId("kb-terminal").map((p) => p.dataset.panel!);
const pane = (id: string): HTMLElement => document.querySelector<HTMLElement>(`[data-kb-pane="${id}"]`)!;
const activeId = (): string | undefined => document.querySelector<HTMLElement>("[data-kb-pane][data-active]")?.dataset.kbPane;
const sides = (): Record<string, string | undefined> =>
  Object.fromEntries([...document.querySelectorAll<HTMLElement>("[data-kb-pane]")].map((p) => [p.dataset.kbPane, p.dataset.side]));
const input = (id: string): HTMLElement => screen.getByLabelText(`input ${id}`);

async function openAt(path: string, shows: string[]): Promise<void> {
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals", path]} initialIndex={1}>
        <Where />
        <Routes>
          <Route path="/terminals/:id" element={<TermPageRoute />} />
          <Route path="*" element={<p>elsewhere</p>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  // The first page of the file also loads and compiles everything the page holds.
  await waitFor(() => expect(panels().sort()).toEqual([...shows].sort()), { timeout: 20_000 });
  life.log.length = 0;
}
function windowOf(width: number): void {
  Object.defineProperty(window, "innerWidth", { configurable: true, value: width });
}

// The panel's chunk and the real Conversation view in it take a while to load.
beforeAll(async () => void (await import("../terminal/TerminalPanel.lazy")), 60_000);
beforeEach(() => {
  resetAttentionForTest();
  document.title = "kb";
  localStorage.clear();
  localStorage.setItem("kb-term-switch-open", "1");
  __resetPaneRoom();
  windowOf(1920);
  life.log = [];
  life.live.clear();
  life.reading.clear();
  life.sent = [];
  dropFocusIntent();
  resetVisitsForTest();
  listRows = [row("a"), row("b"), row("c")];
  registerRailTab({ id: "conversation", label: "Conversation", order: 1, node: <RailProbe /> } as never);
  vi.stubGlobal("matchMedia", (q: string) => {
    const m = /max-width:\s*(\d+)px/.exec(q);
    return { matches: m !== null && window.innerWidth <= Number(m[1]), media: q, addEventListener() {}, removeEventListener() {} } as unknown as MediaQueryList;
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: unknown) =>
      /\/api\/terms(\?|$)/.test(String(url))
        ? new Response(JSON.stringify({ terms: listRows }), { status: 200, headers: { "Content-Type": "application/json" } })
        : new Response("{}", { status: 404, headers: { "Content-Type": "application/json" } }),
    ),
  );
});
afterEach(() => {
  cleanup();
  __resetPageFullscreen();
  writeTermFont(TERM_FONT_DEFAULT);
  clearPool();
  resetRailTabs();
  vi.unstubAllGlobals();
});

describe("the key of the list of terminals (KEYJUMP)", () => {
  const jump = (from: Element): boolean => fireEvent.keyDown(from, { key: "j", code: "KeyJ", altKey: true });
  const chosen = (): string | undefined => document.querySelector<HTMLElement>('[role="option"][aria-selected="true"]')?.dataset.term;

  it("with Enter it goes to the terminal that was open before, and with both again back, the keyboard along", async () => {
    life.live = new Set(["a", "b", "c"]);
    await openAt("/terminals/c", ["c"]);
    act(() => void go("/terminals/a"));
    act(() => input("a").focus());
    for (const to of ["c", "a"]) {
      expect(jump(document.activeElement!)).toBe(false);
      expect(chosen()).toBe(to);
      fireEvent.keyDown(document.activeElement!, { key: "Enter" });
      expect(where()).toBe(`/terminals/${to}`);
      await waitFor(() => expect(document.activeElement).toBe(input(to)));
    }
    expect(life.sent).toEqual([]);
  });

  it("with two on the page the other one is the last; Enter makes it the active pane", async () => {
    life.live = new Set(["a", "b"]);
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("b").focus());
    expect(activeId()).toBe("b");
    jump(input("b"));
    expect(chosen()).toBe("a");
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    expect(where()).toBe("/terminals/a?beside=b");
    expect(activeId()).toBe("a");
    expect(document.activeElement).toBe(input("a"));
    expect(screen.queryByTestId("kb-term-switcher-pop")).toBeNull();
  });

  it("over the card of a terminal that ended", async () => {
    listRows = [row("a", { ended: endedOf(), pane_dead: true }), row("b"), row("c")];
    await openAt("/terminals/a", []);
    await waitFor(() => expect(screen.getByTestId("kb-term-switcher")).toBeTruthy());
    expect(screen.queryByTestId("kb-term-switcher-btn")).toBeNull();
    const acts = within(pane("a")).getAllByRole<HTMLButtonElement>("button").filter((b) => !b.disabled);
    act(() => acts[0].focus());
    jump(acts[0]);
    expect(screen.getAllByTestId("kb-term-switcher-row").map((r) => r.dataset.term)).not.toContain("a");
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(document.activeElement).toBe(acts[0]);
    jump(acts[0]);
    const to = chosen()!;
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    expect(where()).toBe(`/terminals/${to}`);
  });
});

describe("Alt+Right and Alt+Left (SIDEARROWS)", () => {
  /** False: neither the browser nor the program gets the key. */
  const side = (key: "ArrowLeft" | "ArrowRight", from: Element = document.activeElement!): boolean =>
    fireEvent.keyDown(from, { key, code: key, altKey: true });

  it("to the terminal that needs him and back to where he was, the keyboard along", async () => {
    life.live = new Set(["a", "b", "c"]);
    listRows = [row("a"), row("b"), row("c", { blocked: true, state: "working" })];
    await openAt("/terminals/a", ["a"]);
    act(() => input("a").focus());
    for (const [key, to] of [["ArrowRight", "c"], ["ArrowLeft", "a"], ["ArrowLeft", "c"]] as const) {
      expect(side(key)).toBe(false);
      expect(where()).toBe(`/terminals/${to}`);
      await waitFor(() => expect(document.activeElement).toBe(input(to)));
    }
    expect(life.sent).toEqual([]);
  });

  it("from the Conversation view, the keyboard goes into the terminal that opens", async () => {
    life.live = new Set(["a", "b"]);
    life.reading.add("a");
    listRows = [row("a"), row("b", { blocked: true, state: "working" })];
    await openAt("/terminals/a", ["a"]);
    act(() => document.querySelector<HTMLElement>(".kb-convview")!.focus());
    side("ArrowRight");
    expect(where()).toBe("/terminals/b");
    await waitFor(() => expect(document.activeElement).toBe(input("b")));
  });

  it("with two on the page Alt+Left makes the other one the active pane", async () => {
    life.live = new Set(["a", "b"]);
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("b").focus());
    side("ArrowLeft");
    expect([activeId(), where(), document.activeElement]).toEqual(["a", "/terminals/a?beside=b", input("a")]);
  });

  it("over the card of a terminal that ended, and where none was found", async () => {
    listRows = [row("a", { ended: endedOf(), pane_dead: true }), row("b"), row("c", { blocked: true, state: "working" })];
    await openAt("/terminals/a", []);
    await waitFor(() => expect(screen.getByTestId("kb-term-switcher")).toBeTruthy());
    expect(side("ArrowRight", document.body)).toBe(false);
    expect(where()).toBe("/terminals/c");
    act(() => void go("/terminals/zzz"));
    await screen.findByTestId("term-not-found");
    expect(side("ArrowLeft", document.body)).toBe(false);
    expect(where()).toBe("/terminals/c");
  });

  it("in a dialog the browser's Back does not act either; off, it is the browser's again", async () => {
    await openAt("/terminals/a", ["a"]);
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    pane("a").append(dialog);
    try {
      expect(side("ArrowLeft", dialog)).toBe(false);
      vi.stubGlobal("navigator", { platform: "MacIntel", userAgent: "" });
      expect(side("ArrowLeft", dialog)).toBe(true);
      vi.stubGlobal("navigator", { platform: "Linux x86_64", userAgent: "" });
      act(() => setSideArrows(false));
      expect([side("ArrowLeft", dialog), side("ArrowLeft", document.body)]).toEqual([true, true]);
      expect(where()).toBe("/terminals/a");
    } finally {
      act(() => setSideArrows(true));
      dialog.remove();
    }
  });
});

describe("the address", () => {
  it("shows both, the left one active; the page follows it", async () => {
    setLabel("a", "Alpha");
    setLabel("b", "Beta");
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    expect(sides()).toEqual({ a: "left", b: "right" });
    expect(activeId()).toBe("a");
    expect(document.title).toBe("Alpha · omp — terminal");
    expect(screen.getByRole("group", { name: "Left terminal: Alpha" }).getAttribute("aria-current")).toBe("true");
    expect(screen.getByRole("group", { name: "Right terminal: Beta" }).getAttribute("aria-current")).toBeNull();
    expect(screen.getByTestId("term-panels-of").textContent).toBe("Panels of Alpha");
    expect(screen.queryByTestId("split-problem")).toBeNull();
    // Each pane speaks for its own terminal, whatever the page follows.
    expect(within(pane("b")).getByTestId("kb-terminal").dataset).toMatchObject({ railTerm: "b", railSid: "s-b" });
  });

  it.each([
    ["/terminals/a?beside=a", "same", "a"],
    ["/terminals/a?beside=zzz", "missing", "a"],
    ["/terminals/zzz?beside=b", "missing", "b"],
  ] as const)("%s shows one terminal and says why", async (path, problem, shown) => {
    await openAt(path, [shown]);
    expect(screen.getByTestId("split-problem").textContent).toContain(PROBLEM_TEXT[problem]);
    expect(screen.queryByRole("separator", { name: "Width of the left terminal" })).toBeNull();
    fireEvent.click(within(screen.getByTestId("split-problem")).getByRole("button", { name: "Dismiss" }));
    expect(where()).toBe(`/terminals/${shown}`);
    expect(screen.queryByTestId("split-problem")).toBeNull();
    expect(life.log).toEqual([]);
  });

  it("neither terminal exists: the page of a terminal that was not found", async () => {
    await openAt("/terminals/x?beside=y", []);
    await screen.findByTestId("term-not-found");
  });

  it("Back and Forward bring one and two back, and the one that stays is never mounted again", async () => {
    await openAt("/terminals/a", ["a"]);
    act(() => void go("/terminals/a?beside=b"));
    expect(panels()).toEqual(["a", "b"]);
    act(() => void go(-1));
    expect(panels()).toEqual(["a"]);
    act(() => void go(1));
    expect(panels()).toEqual(["a", "b"]);
    expect(life.log).toEqual(["+b", "-b", "+b"]);
  });

  it("the phone layout shows the left one alone, with no sentence and no switch", async () => {
    windowOf(800);
    await openAt("/terminals/a?beside=b", ["a"]);
    expect(screen.queryByTestId("split-switch")).toBeNull();
    expect(splitPage()).toBeNull();
  });

  it("only a terminal alone on the page may take the phone layout by itself", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    const alone = (): Array<string | undefined> => screen.getAllByTestId("kb-terminal").map((p) => p.dataset.alone);
    expect(alone()).toEqual(["false", "false"]);
    act(() => void go("/terminals/a"));
    expect(alone()).toEqual(["true"]);
  });
});

describe("the active pane", () => {
  it("is the one that has or last had the focus; the panels and the title follow", async () => {
    setLabel("b", "Beta");
    // Room for the right panel beside two wide panes.
    windowOf(2560);
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("b").focus());
    expect(activeId()).toBe("b");
    expect(screen.getByTestId("rail-of").textContent).toBe("b");
    expect(document.title).toBe("Beta · omp — terminal");
    act(() => input("b").blur());
    expect(activeId()).toBe("b");
    // A press on a part of the pane that takes no focus counts too.
    fireEvent.pointerDown(pane("a"));
    expect(activeId()).toBe("a");
    expect(life.log).toEqual([]);
  });

  it("the column marks both: the active one is the current page, the other one says it is on this page", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    const rowOf = (id: string): HTMLElement => document.querySelector<HTMLElement>(`[data-switch-row][data-term="${id}"]`)!;
    expect(rowOf("a").getAttribute("aria-current")).toBe("page");
    expect(rowOf("b").getAttribute("aria-current")).toBeNull();
    expect(within(rowOf("b")).getByTestId("switch-on-page").textContent).toBe("on this page");
    // Neither can open beside itself.
    expect(screen.getAllByTestId("switch-beside")).toHaveLength(1);
  });

  it("Shift+F6 changes the pane from the terminal; without a second one the key is the program's", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("a").focus());
    expect(fireEvent.keyDown(input("a"), { key: "F6", shiftKey: true })).toBe(false);
    expect(activeId()).toBe("b");
    act(() => void go("/terminals/a"));
    expect(fireEvent.keyDown(input("a"), { key: "F6", shiftKey: true })).toBe(true);
  });

  it("both are on screen for the notifications; one under the other's full screen is not", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    expect([...seenTerminals(splitPage(), "a")]).toEqual(["a", "b"]);
    pane("b").setAttribute("inert", "");
    expect([...seenTerminals(splitPage(), "a")]).toEqual(["a"]);
  });

  // The invariant: after any change of the active pane nothing typed reaches a program other than the active
  // pane's, and no shortcut of the page fires.
  describe("the keyboard is in the active pane", () => {
    const at = (): HTMLElement => document.activeElement as HTMLElement;
    const inPane = (): string | undefined => at().closest<HTMLElement>("[data-kb-pane]")?.dataset.kbPane;
    const typesInto = (): string | undefined => (at().matches(".xterm-helper-textarea") ? inPane() : undefined);
    const frame = (id: string): boolean => at() === pane(id);
    let leaked: string[] = [];
    const leak = (e: KeyboardEvent): void => void leaked.push(e.key);
    const type = (text: string): void => {
      for (const key of text) fireEvent.keyDown(at(), { key });
    };
    const live = (...ids: string[]): void =>
      act(() => {
        for (const id of ids) life.live.add(id);
        for (const t of life.tell) t();
      });
    const shiftF6 = (): void => void fireEvent.keyDown(at(), { key: "F6", shiftKey: true });
    const altN = (): void => void fireEvent.keyDown(at(), { key: "n", code: "KeyN", altKey: true });
    beforeEach(() => {
      leaked = [];
      window.addEventListener("keydown", leak);
    });
    afterEach(() => {
      window.removeEventListener("keydown", leak);
      vi.useRealTimers();
    });
    /** The page is up: from here on the time is the test's. `rest` is the moment after the last key. */
    const clock = (): void => void vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const rest = (): void => act(() => void vi.advanceTimersByTime(TYPING_REST_MS));

    const FROM: [string, () => void][] = [
      ["the terminal", () => input("a").focus()],
      ["its Conversation view", () => document.querySelector<HTMLElement>('[data-kb-pane="a"] .kb-convview')!.focus()],
    ];
    const HOW: [string, () => void][] = [
      ["Shift+F6", shiftF6],
      ["Alt+N", altN],
      ["a notification", () => act(() => splitPage()!.activate("b"))],
      ["a press", () => void fireEvent.pointerDown(screen.getByLabelText("reconnect b"))],
    ];
    const CASES = FROM.flatMap(([from, put]) => HOW.map(([how, move]) => [from, how, put, move] as const));

    it.each(CASES)("from %s with %s to a terminal that cannot take it: the frame of its pane has it, and gives it on", async (_from, _how, put, move) => {
      listRows = [row("a"), row("b", { blocked: true, state: "working" }), row("c")];
      life.reading.add("a");
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a");
      clock();
      act(put);
      expect(inPane()).toBe("a");
      move();
      expect(activeId()).toBe("b");
      expect(frame("b")).toBe(true);
      // `1` answers a question, `fix`, `logs` and `n]` are shortcuts of the page.
      type("1fix logs n]N[?");
      expect([life.sent, leaked, activeId(), where()]).toEqual([[], [], "b", "/terminals/a?beside=b"]);
      live("b");
      rest();
      expect(typesInto()).toBe("b");
      type("x");
      expect(life.sent).toEqual(["b:x"]);
    });

    it.each(CASES)("from %s with %s to a live terminal: it has it at once", async (_from, _how, put, move) => {
      listRows = [row("a"), row("b", { blocked: true, state: "working" }), row("c")];
      life.reading.add("a");
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a", "b");
      act(put);
      move();
      type("1");
      expect([activeId(), life.sent, leaked]).toEqual(["b", ["b:1"], []]);
    });

    it("a terminal that is live only after a long time takes it from its own frame, and from nowhere else", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a");
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        act(() => input("a").focus());
        shiftF6();
        vi.advanceTimersByTime(FOCUS_INTENT_MS + 1_000);
        live("b");
        expect(typesInto()).toBe("b");
      } finally {
        vi.useRealTimers();
      }
      cleanup();
      life.live.clear();
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      act(() => input("a").focus());
      shiftF6();
      const swap = screen.getByLabelText("swap b");
      act(() => swap.focus());
      live("b");
      expect(at()).toBe(swap);
    });

    it("keys with a modifier and named keys go on from the frame", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a");
      act(() => input("a").focus());
      shiftF6();
      fireEvent.keyDown(at(), { key: "Tab" });
      fireEvent.keyDown(at(), { key: "k", ctrlKey: true });
      expect(leaked).toEqual(["Tab", "k"]);
      shiftF6();
      expect(typesInto()).toBe("a");
    });

    it("on a touch device with a keyboard: to an ended terminal and, much later, back", async () => {
      const wide = window.matchMedia;
      vi.stubGlobal("matchMedia", (q: string) => (q === "(pointer: coarse)" ? { ...wide(q), matches: true } : wide(q)));
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a");
      act(() => input("a").focus());
      shiftF6();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      vi.advanceTimersByTime(FOCUS_INTENT_MS + 1_000);
      vi.useRealTimers();
      shiftF6();
      expect(typesInto()).toBe("a");
    });

    it("on a touch device a reader's focus is no typing: the soft keyboard does not come up", async () => {
      const wide = window.matchMedia;
      vi.stubGlobal("matchMedia", (q: string) => (q === "(pointer: coarse)" ? { ...wide(q), matches: true } : wide(q)));
      life.reading.add("a");
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a", "b");
      act(FROM[1]![1]);
      act(() => splitPage()!.activate("b"));
      expect(frame("b")).toBe(true);
    });

    it("the terminal with the keyboard goes: the frame of the one that stays has it", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a");
      act(() => input("a").focus());
      act(() => void go("/terminals/b"));
      expect(activeId()).toBe("b");
      expect(frame("b")).toBe(true);
      type("fix");
      expect([life.sent, leaked]).toEqual([[], []]);
    });

    it("a chord to a terminal that takes this one's place: its frame has the keyboard until it is live", async () => {
      await openAt("/terminals/a", ["a"]);
      live("a");
      act(() => input("a").focus());
      fireEvent.keyDown(at(), { key: "ArrowDown", code: "ArrowDown", altKey: true });
      const to = activeId()!;
      expect(to).not.toBe("a");
      expect(frame(to)).toBe(true);
      type("fix");
      expect([life.sent, leaked]).toEqual([[], []]);
      live(to);
      await waitFor(() => expect(typesInto()).toBe(to));
    });

    it("an answer begun on the frame ends there: the terminal takes over when the typing rests", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a");
      clock();
      act(() => input("a").focus());
      shiftF6();
      type("2");
      live("b");
      fireEvent.keyDown(at(), { key: "Enter" });
      act(() => void vi.advanceTimersByTime(TYPING_REST_MS - 1));
      expect(frame("b")).toBe(true);
      expect(life.sent).toEqual([]);
      rest();
      expect(typesInto()).toBe("b");
      // The rest was for that frame: back to a terminal that is live is at once.
      shiftF6();
      type("1");
      expect(life.sent).toEqual(["a:1"]);
    });

    it("a terminal that goes by itself hands the typing to nobody: the frame waits for the operator", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a", "b");
      act(() => input("a").focus());
      listRows = [row("b"), row("c")];
      await act(async () => void (await qc.invalidateQueries({ queryKey: ["terms"] })));
      await waitFor(() => expect(panels()).toEqual(["b"]));
      expect(frame("b")).toBe(true);
      expect(at().getAttribute("aria-description")).toContain("until you choose this terminal");
      type("1fix");
      expect([life.sent, leaked]).toEqual([[], []]);
      // The list of terminals, opened and closed again, chooses nothing: the keyboard is back on the frame.
      fireEvent.keyDown(at(), { key: "j", code: "KeyJ", altKey: true });
      expect(at().getAttribute("role")).toBe("combobox");
      fireEvent.keyDown(at(), { key: "Escape" });
      expect(frame("b")).toBe(true);
      // A chord is the operator's own.
      fireEvent.keyDown(at(), { key: "ArrowDown", code: "ArrowDown", altKey: true });
      live(activeId()!);
      expect(typesInto()).toBe(activeId());
    });

    it("the only terminal goes while it is typed in: the page that says so has no shortcut under the fingers", async () => {
      await openAt("/terminals/a", ["a"]);
      act(() => input("a").focus());
      listRows = [row("c")];
      await act(async () => void (await qc.invalidateQueries({ queryKey: ["terms"] })));
      const gone = await screen.findByTestId("term-not-found");
      expect(at()).toBe(gone);
      type("fix");
      fireEvent.keyDown(at(), { key: "Tab" });
      expect(leaked).toEqual(["Tab"]);
      // The key of the list of terminals is the way on.
      fireEvent.keyDown(at(), { key: "j", code: "KeyJ", altKey: true });
      fireEvent.keyDown(at(), { key: "Escape" });
      expect(at()).toBe(gone);
      fireEvent.keyDown(at(), { key: "j", code: "KeyJ", altKey: true });
      fireEvent.keyDown(at(), { key: "Enter" });
      expect(where()).toBe("/terminals/c");
    });

    it("a press on text of the other pane: the browser drops the focus after the press, its click puts it back", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a", "b");
      act(() => input("a").focus());
      const text = pane("b").querySelector(".kb-term__bar")!;
      fireEvent.pointerDown(text);
      act(() => at().blur());
      fireEvent.click(text, { detail: 1 });
      expect(typesInto()).toBe("b");
      // On the pane that is active already a press on text is none of this.
      fireEvent.pointerDown(text);
      act(() => at().blur());
      fireEvent.click(text, { detail: 1 });
      expect(at()).toBe(document.body);
    });

    it("Alt+N from a text field of the page (Find, a panel's field) goes on into the terminal", async () => {
      listRows = [row("a"), row("b", { blocked: true, state: "working" }), row("c")];
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a", "b");
      const find = document.createElement("input");
      pane("a").append(find);
      act(() => find.focus());
      altN();
      expect([activeId(), typesInto()]).toEqual(["b", "b"]);
      find.remove();
    });

    it("F6 on the frame goes to its own title bar, and the frame says what it waits for", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a");
      act(() => input("a").focus());
      shiftF6();
      expect(at().getAttribute("aria-description")).toContain("until this terminal is ready");
      fireEvent.keyDown(at(), { key: "F6" });
      expect(at().closest(".kb-term__bar")).not.toBeNull();
      expect(inPane()).toBe("b");
      expect(pane("b").hasAttribute("aria-description")).toBe(false);
    });

    it("from a control of the title bar nothing takes it, and the page keys go on", async () => {
      listRows = [row("a", { blocked: true, state: "working" }), row("b", { blocked: true, state: "working" })];
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      act(() => pane("a").querySelector<HTMLElement>(".kb-term__bar button")!.focus());
      fireEvent.keyDown(at(), { key: "n" });
      expect([activeId(), at()]).toEqual(["b", document.body]);
      fireEvent.keyDown(at(), { key: "n" });
      expect(activeId()).toBe("a");
    });

    it("a chord typed in a dialog is not one of the page's", async () => {
      listRows = [row("a"), row("b", { blocked: true, state: "working" })];
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      const dialog = document.createElement("dialog");
      dialog.setAttribute("aria-modal", "true");
      dialog.setAttribute("open", "");
      const field = document.createElement("input");
      dialog.append(field);
      pane("a").append(dialog);
      try {
        act(() => field.focus());
        altN();
        shiftF6();
        // The focus can be nowhere while the dialog is still open: a press on its own empty space.
        act(() => field.blur());
        altN();
        shiftF6();
        expect(activeId()).toBe("a");
      } finally {
        dialog.remove();
      }
      altN();
      expect(activeId()).toBe("b");
    });

    it("a launch that lands after the operator went to the other pane takes neither the keyboard nor the pane", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      live("a", "c");
      const from = screen.getByLabelText("reconnect a");
      act(() => from.focus());
      shiftF6();
      expect(frame("b")).toBe(true);
      act(() => {
        askFocus("c", { from, touch: false });
        openTerminal(go, "c", undefined, "a");
      });
      expect([where(), activeId(), frame("b")]).toEqual(["/terminals/c?beside=b", "b", true]);
    });

    it("focus in the active terminal, in a field and in the column is left alone", async () => {
      await openAt("/terminals/a?beside=b", ["a", "b"]);
      act(() => input("b").focus());
      expect([activeId(), typesInto()]).toEqual(["b", "b"]);
      const rowB = document.querySelector<HTMLElement>('[data-switch-row][data-term="b"]')!;
      act(() => rowB.focus());
      act(() => splitPage()!.activate("a"));
      // The column's own rule: its focus goes to the current terminal's row, not away.
      expect((document.activeElement as HTMLElement).dataset).toMatchObject({ switchRow: "", term: "a" });
    });

    it("Back to an entry that once opened a pane does not make that pane active again", async () => {
      await openAt("/terminals/a", ["a"]);
      const besideOf = (id: string): Element => document.querySelector(`[data-switch-row][data-term="${id}"]`)!.closest("li")!.querySelector('[data-testid="switch-beside"]')!;
      fireEvent.click(besideOf("b"));
      expect(activeId()).toBe("b");
      fireEvent.click(document.querySelector('[data-switch-row][data-term="c"]')!);
      expect(where()).toBe("/terminals/a?beside=c");
      act(() => input("a").focus());
      act(() => void go(-1));
      expect(where()).toBe("/terminals/a?beside=b");
      expect([activeId(), typesInto()]).toEqual(["a", "a"]);
    });
  });

  it("the pane an entry names is used once: nothing of it is left for a reload", async () => {
    await openAt("/terminals/a", ["a"]);
    act(() => void go("/terminals/a?beside=b", { state: { fromHub: true, depth: 2, pane: "b" } }));
    expect(activeId()).toBe("b");
    expect(screen.getByTestId("where").dataset.state).toBe('{"fromHub":true,"depth":2}');
    expect(activeId()).toBe("b");
  });

  it("a pane under the other one's full screen can be made the active one", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    pane("b").setAttribute("inert", "");
    act(() => splitPage()!.activate("b"));
    expect(activeId()).toBe("b");
  });
});

describe("opening, closing and swapping", () => {
  const click = (id: string): void => void fireEvent.click(document.querySelector(`[data-switch-row][data-term="${id}"]`)!, { detail: 1 });

  it("a third terminal from the list takes the active pane's place; the other one is not mounted again", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("b").focus());
    click("c");
    expect(where()).toBe("/terminals/a?beside=c");
    expect(sides()).toEqual({ a: "left", c: "right" });
    expect(activeId()).toBe("c");
    expect(life.log).toEqual(["-b", "+c"]);
  });

  it("a row of a terminal that is on the page makes it the active one and changes no address", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    click("b");
    expect(where()).toBe("/terminals/a?beside=b");
    expect(activeId()).toBe("b");
  });

  it("with one terminal on the page a row still opens its own address", async () => {
    await openAt("/terminals/a", ["a"]);
    click("c");
    expect(where()).toBe("/terminals/c");
  });

  it("Open beside in the list puts it on the right, active; the first one stays mounted", async () => {
    await openAt("/terminals/a", ["a"]);
    const rowC = document.querySelector('[data-switch-row][data-term="c"]')!.closest("li")!;
    fireEvent.click(within(rowC as HTMLElement).getByTestId("switch-beside"), { detail: 1 });
    expect(where()).toBe("/terminals/a?beside=c");
    expect(activeId()).toBe("c");
    expect(life.log).toEqual(["+c"]);
  });

  it("Open beside in the title bar asks which one, in the switcher's own list, without the ones on the page", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("b").focus());
    fireEvent.click(screen.getByLabelText("beside b"));
    expect(screen.getByTestId("kb-term-switcher-asking")).toBeTruthy();
    const rows = screen.getAllByTestId("kb-term-switcher-row");
    expect(rows.map((r) => r.dataset.term)).toEqual(["c"]);
    fireEvent.click(rows[0]);
    // Beside b: it is the other pane that gives way.
    expect(where()).toBe("/terminals/c?beside=b");
    expect(activeId()).toBe("c");
    expect(life.log).toEqual(["-a", "+c"]);
    expect(screen.queryByTestId("kb-term-switcher-asking")).toBeNull();
  });

  it("closing one leaves the other alone, mounted, with no way Back to the closed one", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    fireEvent.click(screen.getByLabelText("close a"));
    expect(where()).toBe("/terminals/b");
    expect(panels()).toEqual(["b"]);
    expect(activeId()).toBe("b");
    expect(life.log).toEqual(["-a"]);
    act(() => void go(-1));
    expect(where()).toBe("/terminals");
  });

  it("Swap sides trades the columns and nothing else: no mount, no moved element, the same active pane", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    const before = [...document.querySelectorAll("[data-kb-pane]")];
    act(() => input("b").focus());
    fireEvent.click(screen.getByLabelText("swap b"));
    expect(where()).toBe("/terminals/b?beside=a");
    expect(sides()).toEqual({ a: "right", b: "left" });
    expect([...document.querySelectorAll("[data-kb-pane]")]).toEqual(before);
    expect(activeId()).toBe("b");
    expect(life.log).toEqual([]);
  });

  it("the Alt chords are the active pane's, and a step skips the terminal that is on the page already", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("b").focus());
    fireEvent.keyDown(input("b"), { code: "ArrowDown", key: "ArrowDown", altKey: true });
    expect(where()).toBe("/terminals/a?beside=c");
    expect(life.log).toEqual(["-b", "+c"]);
  });

  it("a terminal whose row leaves the list leaves the other one, with a sentence", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    listRows = [row("a"), row("c")];
    await act(async () => void (await qc.invalidateQueries({ queryKey: ["terms"] })));
    await waitFor(() => expect(panels()).toEqual(["a"]));
    expect(screen.getByTestId("split-problem").textContent).toContain(PROBLEM_TEXT.missing);
    expect(life.log).toEqual(["-b"]);
  });
});

describe("the page changes under an agent that is open larger", () => {
  const press = (label: string): void => void fireEvent.click(screen.getByLabelText(label));
  const back = (): void => act(() => void go(-1));
  const view = (): HTMLElement | null => screen.queryByTestId("agent-large");
  const opened = async (path: string, shows: string[]): Promise<HTMLElement> => {
    await openAt(path, shows);
    press("larger a");
    await waitFor(() => expect(view()).not.toBeNull());
    return view()!;
  };

  it("the other pane closes: the agent stays, and Back closes the agent and brings no pane back", async () => {
    const was = await opened("/terminals/a?beside=b", ["a", "b"]);
    expect(where()).toBe("/terminals/a?beside=b&agent=a//x1");
    press("close b");
    await waitFor(() => expect(where()).toBe("/terminals/a?agent=a//x1"));
    expect(view()).toBe(was);
    expect(panels()).toEqual(["a"]);
    back();
    await waitFor(() => expect(where()).toBe("/terminals/a"));
    expect(view()).toBeNull();
    expect(life.log).toEqual(["-b"]);
    back();
    await waitFor(() => expect(where()).toBe("/terminals"));
  });

  it("the panes trade places: Escape closes the agent and they stay where they are", async () => {
    const was = await opened("/terminals/a?beside=b", ["a", "b"]);
    press("swap b");
    await waitFor(() => expect(where()).toBe("/terminals/b?beside=a&agent=a//x1"));
    expect(view()).toBe(was);
    fireEvent.keyDown(was, { key: "Escape" });
    await waitFor(() => expect(where()).toBe("/terminals/b?beside=a"));
    expect(view()).toBeNull();
    expect(life.log).toEqual([]);
    back();
    await waitFor(() => expect(where()).toBe("/terminals"));
  });

  it.each([
    ["one of two", "/terminals/a?beside=b", ["a", "b"], "/terminals/b"],
    ["the only one", "/terminals/a", ["a"], "/terminals"],
  ])("its own terminal closes (%s): the agent goes with it, and Back opens neither", async (_what, path, shows, then) => {
    await opened(path, shows);
    press("close a");
    await waitFor(() => expect(where()).toBe(then));
    expect(view()).toBeNull();
    back();
    await waitFor(() => expect(where()).toBe("/terminals"));
  });

  it("on an address that came with the agent there is one entry, and it is that one that changes", async () => {
    await openAt("/terminals/a?beside=b&agent=a//x1", ["a", "b"]);
    press("close b");
    await waitFor(() => expect(where()).toBe("/terminals/a?agent=a//x1"));
    expect(view()).not.toBeNull();
    back();
    await waitFor(() => expect(where()).toBe("/terminals"));
  });

  it("the terminal ends: its card takes the place, and with the terminal the agent comes back", async () => {
    await opened("/terminals/a?beside=b", ["a", "b"]);
    const list = async (rows: object[]): Promise<void> => {
      listRows = rows;
      await act(async () => void (await qc.invalidateQueries({ queryKey: ["terms"] })));
    };
    await list([row("a", { ended: endedOf() }), row("b")]);
    await screen.findByTestId("pause-card");
    expect(view()).toBeNull();
    expect(panels()).toEqual(["b"]);
    await list([row("a"), row("b")]);
    await waitFor(() => expect(view()).not.toBeNull());
  });
});

describe("full screen is the page's", () => {
  /** The pane that covers the window; the browser of these tests has no full screen of its own. */
  const cover = (): string | undefined => document.querySelector<HTMLElement>("[data-kb-cover]")?.dataset.kbPane;
  const press = (at: Element, key = "F11"): Promise<void> => act(async () => void fireEvent.keyDown(at, { key, shiftKey: true }));
  const inert = (id: string): boolean => pane(id).hasAttribute("inert");
  const switchTo = (id: string): void => void fireEvent.click(document.querySelector(`[data-switch-row][data-term="${id}"]`)!, { detail: 1 });

  it("Shift+F11 puts the active pane over the window, the page behind it out of reach, and gives it back", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("a").focus());
    await press(input("a"));
    expect(cover()).toBe("a");
    expect([inert("a"), inert("b")]).toEqual([false, true]);
    expect([...seenTerminals(splitPage(), "a")]).toEqual(["a"]);
    // The program heard nothing of it, and no terminal was mounted again.
    expect(life.sent).toEqual([]);
    expect(life.log).toEqual([]);
    await press(input("a"));
    expect(cover()).toBeUndefined();
    expect(inert("b")).toBe(false);
  });

  it("the other pane, another terminal and the one that stays when one closes cover the window in turn", async () => {
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    act(() => input("a").focus());
    await press(input("a"));
    await press(input("a"), "F6");
    expect([activeId(), cover()]).toEqual(["b", "b"]);
    expect([inert("a"), inert("b")]).toEqual([true, false]);
    switchTo("c");
    expect(where()).toBe("/terminals/a?beside=c");
    expect(cover()).toBe("c");
    fireEvent.click(screen.getByLabelText("close c"));
    expect(where()).toBe("/terminals/a");
    expect(cover()).toBe("a");
    expect(document.querySelectorAll("[data-kb-cover]")).toHaveLength(1);
    switchTo("b");
    expect(cover()).toBe("b");
  });

  it("closing the last terminal, and any other way out of the terminal pages, end it", async () => {
    await openAt("/terminals/a", ["a"]);
    await press(input("a"));
    expect(pageFullscreen().on).toBe(true);
    fireEvent.click(screen.getByLabelText("close a"));
    await screen.findByText("elsewhere");
    expect(pageFullscreen().on).toBe(false);
    act(() => void go("/terminals/a"));
    await waitFor(() => expect(panels()).toEqual(["a"]));
    expect(cover()).toBeUndefined();
    await press(input("a"));
    expect(cover()).toBe("a");
    act(() => void go("/slate"));
    expect(pageFullscreen().on).toBe(false);
  });

  it("Open beside asks to see both: it ends", async () => {
    await openAt("/terminals/a", ["a"]);
    await press(input("a"));
    fireEvent.click(document.querySelector('[data-switch-row][data-term="b"]')!.closest("li")!.querySelector('[data-testid="switch-beside"]')!);
    expect(where()).toBe("/terminals/a?beside=b");
    expect(pageFullscreen().on).toBe(false);
  });

  it("a terminal that ends keeps it, with a way out over its card; the key works there too", async () => {
    await openAt("/terminals/a", ["a"]);
    await press(input("a"));
    expect(screen.queryByTestId("kb-pane-exit-fullscreen")).toBeNull();
    listRows = [row("a", { ended: endedOf() }), row("b"), row("c")];
    await act(async () => void (await qc.invalidateQueries({ queryKey: ["terms"] })));
    const card = await screen.findByTestId("pause-card");
    expect(cover()).toBe("a");
    const out = screen.getByTestId("kb-pane-exit-fullscreen");
    expect(out.getAttribute("aria-label")).toBe("Exit full screen");
    fireEvent.click(out);
    expect(cover()).toBeUndefined();
    expect(screen.queryByTestId("kb-pane-exit-fullscreen")).toBeNull();
    await press(card);
    expect(cover()).toBe("a");
  });

  it("the reader has the key too", async () => {
    life.reading.add("a");
    await openAt("/terminals/a", ["a"]);
    await press(await within(pane("a")).findByTestId("convview"));
    expect(cover()).toBe("a");
  });
});

describe("a window too narrow for two", () => {
  it("shows the active one under a switch, and both again when there is room", async () => {
    setLabel("a", "Alpha");
    setLabel("b", "Beta");
    // Two times 40 columns at this text size do not fit in 900 px.
    writeTermFont(18);
    windowOf(900);
    await openAt("/terminals/a?beside=b", ["a"]);
    const sw = within(screen.getByRole("group", { name: "Terminals on this page" }));
    expect(sw.getAllByRole("button").map((b) => b.getAttribute("aria-pressed"))).toEqual(["true", "false"]);
    fireEvent.click(sw.getByRole("button", { name: /^Right: Beta/ }), { detail: 1 });
    expect(panels()).toEqual(["b"]);
    expect(where()).toBe("/terminals/a?beside=b");
    expect([...seenTerminals(splitPage(), "a")]).toEqual(["b"]);
    windowOf(1920);
    act(() => void window.dispatchEvent(new Event("resize")));
    await waitFor(() => expect(panels().sort()).toEqual(["a", "b"]));
    expect(activeId()).toBe("b");
    expect(screen.queryByTestId("split-switch")).toBeNull();
  });
});

describe("the grids are told once per gesture", () => {
  let told: string[];
  let stop: () => void;
  beforeEach(() => {
    told = [];
    stop = onLayout((cause) => told.push(cause));
  });
  afterEach(() => stop());

  it("opening and closing the second one tells it; replacing a pane, choosing one and equal halves that swap do not", async () => {
    await openAt("/terminals/a", ["a"]);
    act(() => void go("/terminals/a?beside=b"));
    expect(told).toEqual(["panes"]);
    act(() => input("b").focus());
    act(() => void go("/terminals/a?beside=c"));
    fireEvent.click(screen.getByLabelText("swap c"));
    expect(told).toEqual(["panes"]);
    fireEvent.click(screen.getByLabelText("close a"));
    expect(told).toEqual(["panes", "panes"]);
  });

  it("a swap of unequal panes tells it; a terminal that ends by itself does not", async () => {
    localStorage.setItem("kb-term-split", "60");
    await openAt("/terminals/a?beside=b", ["a", "b"]);
    fireEvent.click(screen.getByLabelText("swap a"));
    expect(told).toEqual(["panes"]);
    listRows = [row("a")];
    await act(async () => void (await qc.invalidateQueries({ queryKey: ["terms"] })));
    await waitFor(() => expect(panels()).toEqual(["a"]));
    expect(told).toEqual(["panes"]);
  });
});
