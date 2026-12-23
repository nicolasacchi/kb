// @vitest-environment jsdom
//
// /terminals/<left>?beside=<right>: two terminals on one page. The panel is a stand-in that says when it is
// mounted; the shell, the terminals column, the switchers and the page are the real ones.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useNavigate, type NavigateFunction } from "react-router-dom";

vi.mock("../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: true }) as never,
}));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));

const life = vi.hoisted(() => ({ log: [] as string[] }));
vi.mock("../terminal/TerminalPanel.lazy", async () => {
  const { useEffect } = await import("react");
  const { useTermRail } = await import("../terminal/rail/context");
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
      useEffect(() => {
        life.log.push(`+${p.termId}`);
        return () => void life.log.push(`-${p.termId}`);
      }, [p.termId]);
      return (
        <div data-testid="kb-terminal" data-panel={p.termId} data-alone={String(alone)} data-rail-term={rail.termId} data-rail-sid={rail.sid ?? ""}>
          <div className="kb-term__bar">{p.headerActions}</div>
          <textarea className="xterm-helper-textarea" aria-label={`input ${p.termId}`} />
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
import { TERM_FONT_DEFAULT, writeTermFont } from "../terminal/termFont";
import { __resetPaneRoom } from "../terminal/usePaneRoom";
import { registerRailTab, resetRailTabs } from "../terminal/rail/registry";
import { useTermRail } from "../terminal/rail/context";
import { seenTerminals, splitPage } from "../terminal/split/splitPage";
import { PROBLEM_TEXT } from "../terminal/split/splitModel";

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
  return <i data-testid="where">{l.pathname + l.search}</i>;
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
  await waitFor(() => expect(panels().sort()).toEqual([...shows].sort()));
  life.log.length = 0;
}
function windowOf(width: number): void {
  Object.defineProperty(window, "innerWidth", { configurable: true, value: width });
}

beforeEach(() => {
  resetAttentionForTest();
  document.title = "kb";
  localStorage.clear();
  localStorage.setItem("kb-term-switch-open", "1");
  __resetPaneRoom();
  windowOf(1920);
  life.log = [];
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
  writeTermFont(TERM_FONT_DEFAULT);
  clearPool();
  resetRailTabs();
  vi.unstubAllGlobals();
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
    // And nothing makes it the active one meanwhile.
    act(() => splitPage()!.activate("b"));
    expect(activeId()).toBe("a");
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
