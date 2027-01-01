// @vitest-environment jsdom
//
// BSHELL — /terminals/:id: admission, unknown id, list error, the found mount and
// the close navigation.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";

let admitted: boolean | null = true;
vi.mock("../hooks/useArtifactHost", async (orig) => {
  const real = await orig<typeof import("../hooks/useArtifactHost")>();
  return {
    ...real,
    useIdentity: () => (admitted === null ? null : ({ terminal_admitted: admitted } as never)),
  };
});
vi.mock("../components/ConfirmProvider", () => ({
  useConfirm: () => async () => true,
  useConfirmOptional: () => async () => true,
}));
const shownEnded = vi.hoisted(() => ({ on: false }));
vi.mock("../terminal/TerminalPanel.lazy", async () => {
  const { TermStateOverlay } = await import("../terminal/TermStateOverlay");
  return {
  __esModule: true,
  default: (p: {
    termId: string;
    sid: string;
    harness: string;
    onClose?: (byFinger?: boolean, back?: boolean) => void;
    headerActions?: React.ReactNode;
    switcher?: React.ReactNode;
    binding?: React.ReactNode;
    onRequestEnd?: () => void;
    endRemove?: boolean;
    endPending?: boolean;
    initialInput?: string;
    fitOnOpen?: boolean;
  }) => (
    <div data-testid="mock-panel" data-initial={p.initialInput ?? "<none>"} data-fit-on-open={String(p.fitOnOpen === true)} data-term={p.termId} data-sid={p.sid} data-harness={p.harness} data-end-remove={String(p.endRemove === true)} data-end-pending={String(p.endPending === true)}>
      <div data-testid="mock-panel-switcher">{p.switcher}</div>
      <div data-testid="mock-panel-binding">{p.binding}</div>
      <button type="button" data-testid="mock-panel-request-end" disabled={p.onRequestEnd === undefined} onClick={() => p.onRequestEnd?.()}>
        end
      </button>
      <div data-testid="mock-panel-actions">{p.headerActions}</div>
      <button type="button" data-testid="mock-panel-close" onClick={() => p.onClose?.()}>
        Close
      </button>
      <button type="button" data-testid="mock-panel-back" onClick={() => p.onClose?.(false, true)}>
        Back
      </button>
      {shownEnded.on ? (
        <TermStateOverlay phase="ended" caption="" exitCode={3} blockedReason={null} firstConnect={false} onBack={() => p.onClose?.()} compact={false} />
      ) : null}
    </div>
  ),
  };
});

// BINDFIX: the header actions render here so the presumed chip can be asserted; the two
// neighbours are not under test and need their own providers.
vi.mock("../terminal/switcher/TermSwitcher", () => ({
  __esModule: true,
  default: (p: { iconOnly?: boolean; sheet?: boolean }) => (
    <i data-testid="mock-switcher" data-icon-only={String(p.iconOnly === true)} data-sheet={String(p.sheet === true)} />
  ),
}));
vi.mock("../terminal/commands/palette/CommandsButton", () => ({ CommandsButton: () => null }));

import TermPageRoute from "./termPage";
import { resetAttentionForTest, setAttentionCount } from "../hooks/useDocumentTitle";
import { FROM_HUB_STATE, switchNavOptions } from "../terminal/hub/termHub";
import { resetFirstPromptStash, stashFirstPrompt } from "../terminal/hub/firstPromptStash";
import { rememberOscTitle, setLabel } from "../terminal/hub/termPrefs";
import { acquireEngine, clearPool, openTerminals, releaseEngine } from "../terminal/enginePool";
import { keepScope, resetScopeForTest } from "../terminal/hub/scopeHere";
import { lastOf, resetVisitsForTest } from "../terminal/switcher/visits";
import { fakeEngine } from "../terminal/enginePool.testkit";

const ROW = {
  id: "t1",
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
};

let listStatus = 200;
let listRows: object[] = [ROW];

function Where() {
  const l = useLocation();
  return <div data-testid="where" data-state={JSON.stringify(l.state)}>{l.pathname}</div>;
}

function StateProbe() {
  const l = useLocation();
  return <div data-testid="state-probe">{JSON.stringify(l.state)}</div>;
}

function mountAt(path: string) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path="/terminals/:id" element={<TermPageRoute />} />
          <Route path="*" element={<Where />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  resetAttentionForTest();
  document.title = "kb";
  localStorage.clear();
  resetVisitsForTest();
  resetScopeForTest();
  admitted = true;
  resetFirstPromptStash();
  listStatus = 200;
  listRows = [ROW];
  vi.stubGlobal("matchMedia", (q: string) =>
    ({ matches: false, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown) =>
      // BINDFIX: the shell's rail tabs now read the board/queue of the terminal's folder; only
      // the terminal list is answered, everything else is a plain 404.
      !/\/api\/terms(\?|$)/.test(String(input))
        ? new Response("{}", { status: 404, headers: { "Content-Type": "application/json" } })
        : listStatus === 200
        ? new Response(JSON.stringify({ terms: listRows }), { status: 200, headers: { "Content-Type": "application/json" } })
        : new Response(JSON.stringify({ title: "Bad Gateway", detail: "down" }), {
            status: listStatus,
            headers: { "Content-Type": "application/json" },
          }),
    ),
  );
});
afterEach(() => {
  cleanup();
  clearPool();
  vi.unstubAllGlobals();
});

describe("Review changes in the address", () => {
  it("lies over the page while the terminal stays, and closing leaves the terminal", async () => {
    mountAt("/terminals/t1?changes=t1");
    const view = await screen.findByTestId("review-changes", {}, { timeout: 20_000 });
    const panel = await screen.findByTestId("mock-panel");
    fireEvent.click(within(view).getByTestId("review-close"));
    await waitFor(() => expect(screen.queryByTestId("review-changes")).toBeNull());
    expect(screen.getByTestId("mock-panel")).toBe(panel);
    // The view is a chunk of its own, and the first one to ask for it also compiles it.
  }, 30_000);

  it("another terminal's name in it opens nothing", async () => {
    mountAt("/terminals/t1?changes=t2");
    await screen.findByTestId("mock-panel");
    expect(screen.queryByTestId("review-changes")).toBeNull();
  });
});

describe("terminals this tab keeps open", () => {
  const keep = (id: string): void => releaseEngine(id, acquireEngine(id, "desktop", () => fakeEngine(id)).token);
  const held = (): string[] => openTerminals().map((t) => t.id);

  it("one whose row left the list is let go of, once the list really was read", async () => {
    keep("t1");
    keep("gone");
    listStatus = 502;
    mountAt("/terminals/t1");
    await screen.findByTestId("term-list-error");
    expect(held()).toEqual(["t1", "gone"]);
    listStatus = 200;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByTestId("mock-panel");
    await waitFor(() => expect(held()).toEqual(["t1"]));
  });

  it("the one on screen goes when the reader leaves it, if its row went meanwhile", async () => {
    const { token } = acquireEngine("ended", "desktop", () => fakeEngine("ended"));
    const { unmount } = mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    expect(held()).toEqual(["ended"]);
    releaseEngine("ended", token);
    unmount();
    expect(held()).toEqual([]);
  });

  it("a caller who is not admitted any more keeps none", async () => {
    keep("t1");
    admitted = false;
    mountAt("/terminals/t1");
    await screen.findByText("Terminals are not enabled");
    expect(held()).toEqual([]);
  });
});

describe("/terminals/:id", () => {
  it("not admitted: a card, no panel", async () => {
    admitted = false;
    mountAt("/terminals/t1");
    expect(await screen.findByText("Terminals are not enabled")).toBeTruthy();
    expect(screen.queryByTestId("mock-panel")).toBeNull();
  });

  it("an invalid id: not-found with a link to /sessions", async () => {
    mountAt("/terminals/BAD..");
    const nf = await screen.findByTestId("term-not-found");
    expect(nf.querySelector("a")?.getAttribute("href")).toBe("/sessions");
  });

  it("a loaded list without the id: not-found", async () => {
    mountAt("/terminals/zzz");
    const nf = await screen.findByTestId("term-not-found");
    expect(nf.querySelector("a")?.getAttribute("href")).toBe("/sessions");
    expect(screen.queryByTestId("mock-panel")).toBeNull();
  });

  it("in a window of one project an ended terminal leads back to that project's last one", async () => {
    keepScope("/terminals/zzz", "?project=alpha");
    mountAt("/terminals/zzz?project=alpha");
    const box = await screen.findByTestId("term-not-found");
    expect(box.textContent).toContain("This terminal has ended.");
    const back = within(box).getByRole("link", { name: "Back to alpha" });
    expect(back.getAttribute("href")).toBe("/terminals?project=alpha");
    fireEvent.click(back);
    expect(JSON.parse(screen.getByTestId("where").dataset.state!)).toEqual({ openLast: true });
  });

  it("remembers the last terminal of a window's project, not a visitor and not in a window of everything", async () => {
    listRows = [ROW, { ...ROW, id: "t2", cwd: "/srv/work/beta" }];
    mountAt("/terminals/t1?project=alpha");
    await screen.findByTestId("mock-panel");
    await waitFor(() => expect(lastOf("project:alpha")).toBe("t1"));
    cleanup();
    mountAt("/terminals/t2?project=alpha");
    await screen.findByTestId("mock-panel");
    cleanup();
    mountAt("/terminals/t2");
    await screen.findByTestId("mock-panel");
    expect(lastOf("project:alpha")).toBe("t1");
    expect(lastOf("")).toBeNull();
  });

  it("a list error keeps the id, shows retry, and does not say not found", async () => {
    listStatus = 502;
    mountAt("/terminals/t1");
    const err = await screen.findByTestId("term-list-error");
    expect(err.textContent).toContain("t1");
    expect(screen.queryByTestId("term-not-found")).toBeNull();
    listStatus = 200;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByTestId("mock-panel");
    expect(screen.queryByTestId("term-list-error")).toBeNull();
  });

  it("found: the shell wraps the panel, and without an automatic name the title names harness and directory", async () => {
    const { unmount } = mountAt("/terminals/t1");
    const p = await screen.findByTestId("mock-panel");
    expect(p.getAttribute("data-harness")).toBe("omp");
    expect(screen.getByTestId("term-shell").contains(p)).toBe(true);
    expect(document.title).toBe("omp \u00b7 alpha \u2014 terminal");
    unmount();
    expect(document.title).toBe("kb");
  });

  it("TERMUI: the tab title leads with the terminal's automatic name, and follows it as the program retitles", async () => {
    rememberOscTitle("t1", "\u2733 Fix the login form");
    const { unmount } = mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    expect(document.title).toBe("Fix the login form \u00b7 omp \u2014 terminal");
    act(() => rememberOscTitle("t1", "\u2733 Write the tests"));
    expect(document.title).toBe("Write the tests \u00b7 omp \u2014 terminal");
    // The attention prefix composes with it like with any other title.
    act(() => setAttentionCount(1));
    expect(document.title).toBe("(1) Write the tests \u00b7 omp \u2014 terminal");
    act(() => setAttentionCount(0));
    unmount();
    expect(document.title).toBe("kb");
  });

  it("TERMUI: a manual label is the name in the tab title; clearing it falls back to harness and directory", async () => {
    setLabel("t1", "release box");
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    expect(document.title).toBe("release box \u00b7 omp \u2014 terminal");
    act(() => setLabel("t1", null));
    expect(document.title).toBe("omp \u00b7 alpha \u2014 terminal");
  });

  it("TERMUI: a launch hint with no row yet keeps the plain harness title", async () => {
    listRows = [];
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[{ pathname: "/terminals/t9", state: { launched: { id: "t9", harness: "omp" } } }]}>
          <Routes>
            <Route path="/terminals/:id" element={<TermPageRoute />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await screen.findByTestId("mock-panel");
    expect(document.title).toBe("omp \u2014 terminal");
  });

  it("FUTERMFIT: only a terminal launched from this window is told to fit on open, and only until the reader leaves it", async () => {
    listRows = [ROW, { ...ROW, id: "t2" }];
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    let go: (to: string) => void = () => {};
    function Nav() {
      const navigate = useNavigate();
      go = (to) => void navigate(to);
      return null;
    }
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[{ pathname: "/terminals/t1", state: { launched: { id: "t1", harness: "omp" } } }]}>
          <Nav />
          <Routes>
            <Route path="/terminals/:id" element={<TermPageRoute />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const panel = async (): Promise<HTMLElement> => screen.findByTestId("mock-panel");
    expect((await panel()).dataset.fitOnOpen).toBe("true");
    // Switched to another terminal: that one was merely opened.
    act(() => go("/terminals/t2"));
    await waitFor(async () => expect((await panel()).dataset.term).toBe("t2"));
    expect((await panel()).dataset.fitOnOpen).toBe("false");
    // Back on the launched one: it is an ordinary terminal now.
    act(() => go("/terminals/t1"));
    await waitFor(async () => expect((await panel()).dataset.term).toBe("t1"));
    expect((await panel()).dataset.fitOnOpen).toBe("false");
  });

  it("FUTERMFIT: a terminal opened without the launch state is never told to fit on open", async () => {
    mountAt("/terminals/t1");
    expect((await screen.findByTestId("mock-panel")).dataset.fitOnOpen).toBe("false");
  });

  it("TITLEHUB: the attention prefix composes with the terminal title and survives unmount", async () => {
    const { unmount } = mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    act(() => setAttentionCount(1));
    expect(document.title).toBe("(1) omp \u00b7 alpha \u2014 terminal");
    act(() => setAttentionCount(0));
    expect(document.title).toBe("omp \u00b7 alpha \u2014 terminal");
    act(() => setAttentionCount(2));
    unmount();
    expect(document.title).toBe("(2) kb");
  });

  const killCalls = (): number =>
    (globalThis.fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.filter((c) => /\/api\/terms\/t1\/kill$/.test(String(c[0]))).length;

  // DK-TERM-A: viewport predicate, evaluated the way the real hooks read matchMedia and the window height.
  function viewport(width: number, height: number, coarse: boolean): void {
    Object.defineProperty(window, "innerHeight", { configurable: true, value: height });
    const clause = (c: string): boolean => {
      const m = /\((max-width|max-height|pointer):\s*([^)]+)\)/.exec(c.trim());
      if (!m) return false;
      if (m[1] === "max-width") return width <= parseInt(m[2]!, 10);
      if (m[1] === "max-height") return height <= parseInt(m[2]!, 10);
      return coarse === (m[2]!.trim() === "coarse");
    };
    vi.stubGlobal(
      "matchMedia",
      (q: string) =>
        ({
          matches: q.split(",").some((alt) => alt.split(" and ").every(clause)),
          media: q,
          addEventListener() {},
          removeEventListener() {},
          addListener() {},
          removeListener() {},
        }) as unknown as MediaQueryList,
    );
  }

  it("the panel's End row says Remove for a pane reported dead and for a stale row (reap-only, BPH-A4); a live one says End", async () => {
    viewport(861, 720, false);
    listRows = [{ ...ROW, stale: true }];
    const stale = mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    expect(screen.getByTestId("mock-panel").getAttribute("data-end-remove")).toBe("true");
    stale.unmount();
    listRows = [{ ...ROW, pane_dead: true }];
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    expect(screen.getByTestId("mock-panel").getAttribute("data-end-remove")).toBe("true");
  });

  it("DK-TERM-A 861 px, fine pointer: no shell bar and no shell toggle (the panel's title bar owns it), End is the panel's request", async () => {
    viewport(861, 720, false);
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    const shell = screen.getByTestId("term-shell");
    expect(shell.getAttribute("data-toolbar")).toBe("header");
    expect(shell.querySelector(".kb-termshell__bar")).toBeNull();
    expect(screen.queryByTestId("term-rail-toggle")).toBeNull();
    // No End button on the page: the panel's More menu draws it from `onRequestEnd`.
    expect(screen.queryAllByTestId("kb-term-end")).toHaveLength(0);
    expect((screen.getByTestId("mock-panel-request-end") as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByTestId("mock-panel").getAttribute("data-end-remove")).toBe("false");
    // The Terminals switcher in the title bar is the icon-only popover.
    const sw = within(screen.getByTestId("mock-panel-actions")).getByTestId("mock-switcher");
    expect(sw.getAttribute("data-icon-only")).toBe("true");
    expect(sw.getAttribute("data-sheet")).toBe("false");
    // The panel's End row asks the host: ONE confirm, ONE kill (the existing useEndTerm path, no second one).
    fireEvent.click(screen.getByTestId("mock-panel-request-end"));
    await waitFor(() => expect(killCalls()).toBe(1));
    await new Promise((r) => setTimeout(r, 30));
    expect(killCalls()).toBe(1);
  });

  it("DK-TERM-A 915x412 coarse (a landscape phone): the phone panel keeps today's shell bar, with no toggle anywhere", async () => {
    viewport(915, 412, true);
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    const shell = screen.getByTestId("term-shell");
    expect(shell.getAttribute("data-kb-term-layout")).toBe("phone");
    expect(shell.getAttribute("data-toolbar")).toBeNull();
    expect(shell.querySelector(".kb-termshell__bar")).not.toBeNull();
    expect(screen.queryByTestId("term-rail-toggle")).toBeNull();
  });

  it("DK-TERM-A 860 px (the phone breakpoint is inclusive): today's shell bar, the phone layout, no toggle", async () => {
    viewport(860, 720, false);
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    const shell = screen.getByTestId("term-shell");
    expect(shell.getAttribute("data-kb-term-layout")).toBe("phone");
    expect(shell.getAttribute("data-toolbar")).toBeNull();
    expect(shell.querySelector(".kb-termshell__bar")).not.toBeNull();
    expect(screen.queryByTestId("term-rail-toggle")).toBeNull();
    expect(screen.queryAllByTestId("kb-term-end")).toHaveLength(0);
  });

  // PHUI-TERM: the phone panel has no host row any more. It gets an icon-only switcher that opens a sheet and an
  // `onRequestEnd` (the More sheet's last row); the host keeps the confirm and the kill, and no End button is
  // rendered anywhere on the phone page.
  it("phone: no End button anywhere, an icon-only sheet switcher, and onRequestEnd runs the host's confirm then the kill", async () => {
    vi.stubGlobal(
      "matchMedia",
      (q: string) =>
        ({ matches: true, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
    );
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    expect(screen.queryAllByTestId("kb-term-end")).toHaveLength(0);
    const sw = within(screen.getByTestId("mock-panel-switcher")).getByTestId("mock-switcher");
    expect(sw.getAttribute("data-icon-only")).toBe("true");
    expect(sw.getAttribute("data-sheet")).toBe("true");
    const end = screen.getByTestId("mock-panel-request-end") as HTMLButtonElement;
    expect(end.disabled).toBe(false);
    fireEvent.click(end);
    await waitFor(() =>
      expect((globalThis.fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.some((c) => /\/api\/terms\/t1\/kill$/.test(String(c[0])))).toBe(true),
    );
  });

  it("a launch hint is consumed: it mounts the panel once, then history.state is cleared", async () => {
    listRows = [];
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[{ pathname: "/terminals/t9", state: { launched: { id: "t9", harness: "omp" } } }]}>
          <Routes>
            <Route path="/terminals/:id" element={<><TermPageRoute /><StateProbe /></>} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(await screen.findByTestId("mock-panel")).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("state-probe").textContent).toBe("null"));
    expect(screen.getByTestId("mock-panel")).toBeTruthy();
  });

  it("HUBPROMPT: a stashed first prompt reaches the panel once; a second mount of the id gets none", async () => {
    stashFirstPrompt("t1", "echo hi");
    const first = mountAt("/terminals/t1");
    await waitFor(() => expect(screen.getByTestId("mock-panel").getAttribute("data-initial")).toBe("echo hi"));
    first.unmount();
    mountAt("/terminals/t1");
    expect((await screen.findByTestId("mock-panel")).getAttribute("data-initial")).toBe("<none>");
  });

  it("HUBPROMPT: another terminal's stash is not handed to this one", async () => {
    stashFirstPrompt("other", "secret");
    mountAt("/terminals/t1");
    expect((await screen.findByTestId("mock-panel")).getAttribute("data-initial")).toBe("<none>");
  });

  it("Close goes to the Terminals page, with a session or without", async () => {
    listRows = [{ ...ROW, session_id: "s-9" }];
    mountAt("/terminals/t1");
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    cleanup();
    listRows = [ROW];
    mountAt("/terminals/t1");
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });
});

describe("/terminals/:id presumed binding (BINDFIX)", () => {
  const HINT = { session_id: "s-guess", via: "cwd" };

  it("a hint-only row reads from the guessed sid, shows the linked-by-folder chip, and neither Close nor Back targets the guess", async () => {
    listRows = [{ ...ROW, session_id: null, session_hint: HINT }];
    mountAt("/terminals/t1");
    const panel = await screen.findByTestId("mock-panel");
    expect(panel.getAttribute("data-sid")).toBe("s-guess");
    // The desktop header slot and the phone title bar's name block each get the chip (PHUI-TERM).
    expect(within(screen.getByTestId("mock-panel-actions")).getByTestId("binding-presumed").textContent).toBe("Session linked by folder");
    expect(within(screen.getByTestId("mock-panel-binding")).getByTestId("binding-presumed").textContent).toBe("Session linked by folder");
    fireEvent.click(screen.getByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    cleanup();
    mountAt("/terminals/t1");
    fireEvent.click(await screen.findByTestId("mock-panel-back"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  it("a verified id wins over a hint and shows no chip", async () => {
    listRows = [{ ...ROW, session_id: "s-9", session_hint: HINT }];
    mountAt("/terminals/t1");
    expect((await screen.findByTestId("mock-panel")).getAttribute("data-sid")).toBe("s-9");
    expect(screen.queryByTestId("binding-presumed")).toBeNull();
  });
});

describe("/terminals/:id phone Back to the hub (HUBPHONE)", () => {
  const phoneMedia = () =>
    vi.stubGlobal(
      "matchMedia",
      (q: string) =>
        ({ matches: true, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
    );
  function Switcher({ to }: { to: string }) {
    const navigate = useNavigate();
    const l = useLocation();
    return (
      <button data-testid="do-switch" onClick={() => void navigate(to, switchNavOptions(l.state))}>
        switch
      </button>
    );
  }
  function mountEntries(entries: Array<string | { pathname: string; state?: unknown }>, index: number, switchTo?: string) {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={entries} initialIndex={index}>
          {switchTo ? <Switcher to={switchTo} /> : null}
          <Routes>
            <Route path="/terminals/:id" element={<TermPageRoute />} />
            <Route path="*" element={<Where />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
  }

  it("computer: Close pops back to the Terminals page the row was opened from, across a switch too", async () => {
    listRows = [{ ...ROW, session_id: "s-9" }, { ...ROW, id: "t2" }];
    mountEntries(["/before", "/terminals?needs=1", { pathname: "/terminals/t1", state: FROM_HUB_STATE }], 2, "/terminals/t2");
    fireEvent.click(await screen.findByTestId("do-switch"));
    await waitFor(() => expect(screen.getByTestId("mock-panel").getAttribute("data-term")).toBe("t2"));
    fireEvent.click(screen.getByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  it("phone: Close pops the entry the row pushed instead of pushing or replacing another", async () => {
    phoneMedia();
    mountEntries(["/terminals?needs=1", { pathname: "/terminals/t1", state: FROM_HUB_STATE }], 1);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  it("phone: a cold deep link to a session-bound terminal has nothing to pop: Close replaces it with the hub, a Back with its session page", async () => {
    phoneMedia();
    listRows = [{ ...ROW, session_id: "s-9" }];
    mountEntries(["/terminals/t1"], 0);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    cleanup();
    mountEntries(["/terminals/t1"], 0);
    fireEvent.click(await screen.findByTestId("mock-panel-back"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/sessions/s-9"));
  });

  it("phone: a cold deep link to an unbound terminal replaces itself with the hub", async () => {
    phoneMedia();
    mountEntries(["/terminals/t1"], 0);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  it("phone: hub -> A -> switch to B -> Close lands on the hub, not on A", async () => {
    phoneMedia();
    listRows = [ROW, { ...ROW, id: "t2" }];
    mountEntries(["/terminals", { pathname: "/terminals/t1", state: FROM_HUB_STATE }], 1, "/terminals/t2");
    fireEvent.click(await screen.findByTestId("do-switch"));
    await waitFor(() => expect(screen.getByTestId("mock-panel")).toBeTruthy());
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  // A phone on its side is wider than the narrow breakpoint, and its panel is still the phone's.
  it("a phone on its side, opened from the hub: Close goes back to the hub", async () => {
    const height = window.innerHeight;
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 412 });
    try {
      vi.stubGlobal(
        "matchMedia",
        (q: string) =>
          ({ matches: q.includes("(pointer: coarse)"), media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
      );
      listRows = [{ ...ROW, session_id: "s-9" }];
      mountEntries(["/terminals?needs=1", { pathname: "/terminals/t1", state: FROM_HUB_STATE }], 1);
      fireEvent.click(await screen.findByTestId("mock-panel-close"));
      await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    } finally {
      Object.defineProperty(window, "innerHeight", { configurable: true, value: height });
    }
  });

  it("phone: an entry NOT pushed from the hub is replaced by the hub, never popped to an unrelated page", async () => {
    phoneMedia();
    mountEntries(["/other", "/terminals/t1"], 1);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });
});

describe("TIDY2 ended card Restart", () => {
  beforeEach(() => {
    shownEnded.on = true;
    localStorage.clear();
  });
  afterEach(() => {
    shownEnded.on = false;
  });

  it("Restart launches ONCE with resume_sid, kills the old id and navigates to the new one", async () => {
    listRows = [{ ...ROW, session_id: "s-9" }];
    const posted: { url: string; body: unknown }[] = [];
    const listFetch = globalThis.fetch;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: unknown, init?: RequestInit) => {
        if (init?.method === "POST") {
          posted.push({ url: String(input), body: init.body ? JSON.parse(String(init.body)) : null });
          return new Response(JSON.stringify(String(input) === "/api/terms" ? { id: "t-new" } : { exit_code: 0 }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          });
        }
        return listFetch(input as never, init);
      }),
    );
    mountAt("/terminals/t1");
    const b = (await screen.findByTestId("kb-term-overlay-restart")) as HTMLButtonElement;
    expect(b.disabled).toBe(false);
    fireEvent.click(b);
    fireEvent.click(b);
    await waitFor(() => expect(screen.getByTestId("mock-panel").getAttribute("data-term")).toBe("t-new"));
    const launches = posted.filter((p) => p.url === "/api/terms");
    expect(launches).toHaveLength(1);
    expect(launches[0].body).toEqual({ harness: "omp", cwd: "/srv/work/alpha", resume_sid: "s-9" });
    await waitFor(() => expect(posted.some((p) => p.url === "/api/terms/t1/kill")).toBe(true));
  });

  it("no bound session: Restart leads to the launcher, which asks for it", async () => {
    mountAt("/terminals/t1");
    fireEvent.click(await screen.findByTestId("kb-term-overlay-restart"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });
});
