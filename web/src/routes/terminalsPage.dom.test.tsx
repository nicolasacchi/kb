// @vitest-environment jsdom
//
// HUBDOOR — /terminals, the hub list page, through the real page with mocked
// data hooks.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import type { TermRow } from "../api/terms";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";

const m = vi.hoisted(() => ({
  identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null,
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false },
}));
const confirmMock = vi.hoisted(() =>
  vi.fn<(o: { title: string; body: unknown; confirmLabel?: string }) => Promise<boolean>>(async () => false),
);
vi.mock("../components/ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => confirmMock,
}));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));
vi.mock("../terminal/useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => m.live }));
vi.mock("../terminal/hub/termPrefs", async (orig) => {
  const a = await orig<typeof import("../terminal/hub/termPrefs")>();
  return { ...a, prunePrefs: vi.fn(a.prunePrefs) };
});
// The real join and filter, counted: the page must filter the shared join's own array.
vi.mock("../terminal/hub/termHub", async (orig) => {
  const a = await orig<typeof import("../terminal/hub/termHub")>();
  return { ...a, joinHub: vi.fn(a.joinHub), filterHub: vi.fn(a.filterHub) };
});
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
// The hover preview, the panel warm-up and the ticket pre-mint are other units: the page only calls them.
const fx = vi.hoisted(() => ({
  peekOpts: [] as { id: string | null; side?: string; disabled?: boolean }[],
  peekEnter: vi.fn<(id: string | null) => void>(),
  prefetch: vi.fn<() => void>(),
  premint: vi.fn<(id: string) => void>(),
}));
vi.mock("../terminal/peek", () => ({
  usePeekTrigger: (id: string | null, opts?: { side?: string; disabled?: boolean }) => {
    fx.peekOpts.push({ id, ...opts });
    return { onPointerEnter: () => fx.peekEnter(id), onPointerLeave: () => {}, onFocus: () => {}, onBlur: () => {} };
  },
}));
vi.mock("../terminal/prefetchPanel", () => ({ prefetchTerminalPanel: fx.prefetch }));
vi.mock("../terminal/ticketStash", () => ({ premintTicket: fx.premint }));

import TerminalsPageRoute from "./terminalsPage";
import { toast } from "../lib/toast";
import { resetAttentionForTest, setAttentionCount } from "../hooks/useDocumentTitle";
import { peekHandoff, clearHandoff } from "../terminal/sendfile/handoff";
import { loadPrefs, prunePrefs, rememberNames, setLabel } from "../terminal/hub/termPrefs";
import { keepScope, resetScopeForTest } from "../terminal/hub/scopeHere";
import { OPEN_LAST } from "../terminal/hub/openLast";
import { noteLast, noteSeen, resetVisitsForTest } from "../terminal/switcher/visits";
import { GROUPS_KEY } from "../terminal/groups/groupsApi";
import { filterHub, joinHub, type HubRow } from "../terminal/hub/termHub";
import { forgetSearch } from "../terminal/hub/HubSearch";
import { TERM_LAUNCHES_KEY } from "../terminal/launches/launchesApi";
import { startTerminal } from "../terminal/launches/startTerminal";
import type { TermStarts } from "../terminal/starts/startsApi";
import { mkProject, mkStarts, seedStarts } from "../terminal/starts/startsTestKit";
import { useSwitchRows } from "../terminal/hub/useSwitchRows";
import { __resetMarks, setMarks } from "../terminal/notify/attention";
import { writeMark } from "../terminal/looked";
import { __resetMany } from "../terminal/many/manyStore";
import { setRestartRev } from "../api/terms";
import { resetRestartBox } from "../terminal/restart/RestartBox";
import { mkAt, mkClosed, mkRound, mkSaid } from "../terminal/restart/restartTestKit";
import { RESTART_KEY } from "../terminal/restart/useRestart";
import { lastQuestion, noteQuestion } from "../terminal/compare/lastQuestion";

const term = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "claude",
  cwd: "/w/alpha",
  started_unix: 100,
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
  session_id: null,
  ...o,
});
const liveRow = (sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow =>
  ({
    session_id: sid,
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: 500,
    since_secs: 1,
    resume: "",
    blocked: false,
    ...o,
  }) as unknown as LiveStatusRow;

function Where() {
  const l = useLocation();
  return (
    <>
      <div data-testid="where">{l.pathname + l.search}</div>
      <div data-testid="where-state">{JSON.stringify(l.state)}</div>
    </>
  );
}

/** The list of what this window can be about, open. */
const scopes = (): HTMLElement[] => {
  if (screen.queryByRole("menu") === null) fireEvent.click(screen.getByTestId("scope-choice"));
  return screen.getAllByRole("menuitem").filter((i) => i.hasAttribute("data-scope"));
};
const scopeItem = (name: string): HTMLElement => {
  const el = scopes().find((i) => i.querySelector(".kb-menu__label")?.textContent === name);
  if (!el) throw new Error(`no choice ${name}`);
  return el;
};

/** What the daemon said of the named groups; null: it has none. */
let groupsAre: { rev: number; groups: object[] } | null | undefined;

function mount(url: string | { pathname: string; search: string; state: unknown } = "/terminals", starts?: TermStarts) {
  const qc = new QueryClient();
  seedStarts(qc, starts);
  if (groupsAre !== undefined) qc.setQueryData(GROUPS_KEY, groupsAre);
  // The launcher waits for the saved launches before it shows projects under them.
  if (starts !== undefined) qc.setQueryData(TERM_LAUNCHES_KEY, { rev: 0, items: [] });
  const spy = vi.spyOn(qc, "invalidateQueries");
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[url]}>
        <Routes>
          <Route path="/terminals" element={<><TerminalsPageRoute /><Where /></>} />
          <Route path="/terminals/:id" element={<Where />} />
          <Route path="/send-file" element={<Where />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { spy };
}

function mountWithUnmount() {
  const qc = new QueryClient();
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals"]}>
        <Routes>
          <Route path="/terminals" element={<TerminalsPageRoute />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const ids = () => screen.queryAllByTestId("hub-row").map((r) => r.getAttribute("data-term"));
const rowOf = (id: string) => document.querySelector(`[data-testid="hub-row"][data-term="${id}"]`) as HTMLElement;
const groupOf = (project: string) =>
  document.querySelector(`[data-testid="hub-group"][data-project="${project}"]`) as HTMLElement;
const projects = () => screen.queryAllByTestId("hub-group").map((g) => g.getAttribute("data-project"));
const rowIds = (scope: HTMLElement) =>
  within(scope).queryAllByTestId("hub-row").map((r) => r.getAttribute("data-term"));
/** The page clock (useNowTick is mocked to 1e12 ms), in unix seconds. */
const NOW = 1_000_000_000;
/** The row link's accessible name, as computed from its content (it carries no aria-label). */
const spoken = (id: string): string => {
  let name = "";
  within(rowOf(id).parentElement as HTMLElement).getByRole("link", {
    name: (n) => {
      name = n;
      return true;
    },
  });
  return name;
};
/** The pieces all occur in `text`, in this order. */
const inOrder = (text: string, pieces: string[]): boolean => {
  let at = 0;
  for (const p of pieces) {
    const i = text.indexOf(p, at);
    if (i < 0) return false;
    at = i + p.length;
  }
  return true;
};

type Call = { method: string; url: string; body: unknown };
let calls: Call[];
let details: Record<string, { status: number; body: unknown }>;
let killFail: Set<string>;
let killNotStale: Set<string>;
const posts = () => calls.filter((c) => c.method === "POST");

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});

beforeEach(() => {
  // The page reads the shared join, which remembers names in this browser: no test inherits another's.
  localStorage.clear();
  resetVisitsForTest();
  groupsAre = undefined;
  resetScopeForTest();
  resetAttentionForTest();
  document.title = "kb";
  clearHandoff();
  calls = [];
  details = {};
  killFail = new Set();
  killNotStale = new Set();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      calls.push({ method, url, body: init?.body ? JSON.parse(String(init.body)) : null });
      const json = (status: number, body: unknown) =>
        new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
      if (method === "POST" && killFail.has(url)) return json(502, { title: "Bad Gateway", detail: "runner down" });
      if (method === "POST" && killNotStale.has(url))
        return json(409, { type: "urn:kb:errors:terminal-not-stale", title: "Conflict", detail: "answers" });
      if (method === "POST") return json(200, { id: "t9" });
      const d = /^\/api\/sessions\/([^/?]+)$/.exec(url);
      if (d) {
        const hit = details[decodeURIComponent(d[1])];
        return hit ? json(hit.status, hit.body) : json(404, {});
      }
      if (url.startsWith("/api/sessions")) return json(200, { sessions: [] });
      return json(200, { terms: [] });
    }),
  );
  m.identity = { terminal_admitted: true };
  m.terms = { terms: [], isLoading: false, isError: false };
  m.live = { rows: [], loading: false };
  fx.peekOpts.length = 0;
  fx.peekEnter.mockClear();
  fx.prefetch.mockClear();
  fx.premint.mockClear();
});
afterEach(() => {
  cleanup();
  forgetSearch();
  vi.unstubAllGlobals();
});

describe("/terminals", () => {
  it("identity loading -> loading card; not admitted -> refused card", () => {
    m.identity = null;
    mount();
    expect(screen.getByText("Loading terminals")).toBeTruthy();
    cleanup();
    m.identity = { terminal_admitted: false };
    mount();
    expect(screen.getByRole("heading", { level: 1, name: "Terminals are not enabled" })).toBeTruthy();
    expect(screen.queryByTestId("hub-page")).toBeNull();
  });

  it("terms loading -> loading card", () => {
    m.terms = { terms: [], isLoading: true, isError: false };
    mount();
    expect(screen.getByText("Loading terminals")).toBeTruthy();
  });

  it("error with no rows -> degraded card whose Retry invalidates [terms]", () => {
    m.terms = { terms: [], isLoading: false, isError: true };
    const { spy } = mount();
    const box = screen.getByTestId("hub-list-error");
    fireEvent.click(within(box).getByText("Retry"));
    expect(spy).toHaveBeenCalledWith({ queryKey: ["terms"] });
  });

  it("zero terms -> empty card with no launch button", () => {
    mount();
    const box = screen.getByTestId("hub-empty");
    expect(box.querySelector("button")).toBeNull();
  });

  it("one project: needs-you (oldest block first), working, idle, then its completed rows folded underneath", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [
        term("idle1", { started_unix: 50 }),
        term("dead", { pane_dead: true, started_unix: 400 }),
        term("work", { state: "working", started_unix: 60 }),
        term("blkNew", { blocked: true, started_unix: 70 }),
        term("blkOld", { blocked: true, started_unix: 10 }),
      ],
    };
    mount();
    expect(ids()).toEqual(["blkOld", "blkNew", "work", "idle1", "dead"]);
    expect(projects()).toEqual(["alpha"]);
    const live = screen.getByTestId("hub-group-live");
    expect(rowIds(live)).toEqual(["blkOld", "blkNew", "work", "idle1"]);
    expect(within(live).queryByText("ended")).toBeNull();
    const ended = screen.getByTestId("hub-group-ended") as HTMLDetailsElement;
    expect(ended.open).toBe(false);
    expect(rowIds(ended)).toEqual(["dead"]);
    // The single cross-project lists are gone.
    expect(screen.queryByTestId("hub-live")).toBeNull();
    expect(screen.queryByTestId("hub-ended")).toBeNull();
    // DK-HUB: ONE Needs pill carries the count in its name; no separate "N need you" text.
    expect(screen.queryByTestId("hub-needs-count")).toBeNull();
    expect(screen.getByTestId("hub-needs-filter").getAttribute("aria-label")).toBe("Needs you, 2");
    expect(screen.getAllByTestId("hub-row")[0].getAttribute("data-tier")).toBe("needs");
  });

  it("row links to /terminals/<id>", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("t1")] };
    mount();
    const row = screen.getByTestId("hub-row");
    expect(row.getAttribute("href")).toBe("/terminals/t1");
    fireEvent.click(row);
    expect(screen.getByTestId("where").textContent).toBe("/terminals/t1");
  });

  it("?needs=1 and ?project= filter the list; filtered to nothing -> empty card with Clear filters", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [
        term("a", { blocked: true, cwd: "/w/alpha" }),
        term("b", { cwd: "/w/beta" }),
      ],
    };
    mount("/terminals?needs=1");
    expect(ids()).toEqual(["a"]);
    cleanup();
    mount("/terminals?project=beta");
    expect(ids()).toEqual(["b"]);
    cleanup();
    mount("/terminals?project=beta&needs=1");
    expect(ids()).toEqual([]);
    fireEvent.click(within(screen.getByTestId("hub-no-match")).getByText("Clear filters"));
    // The project is what this window is about: only the filters inside it are cleared.
    expect(screen.getByTestId("where").textContent).toBe("/terminals?project=beta");
    expect(ids()).toEqual(["b"]);
  });

  it("filter chips and the choices of the window are links that carry it in the URL", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a", { cwd: "/w/alpha" })] };
    mount("/terminals?needs=1");
    expect(screen.getAllByTestId("hub-chip").map((c) => c.getAttribute("href"))).toEqual(["/terminals?harness=claude&needs=1"]);
    expect(scopes().map((c) => c.getAttribute("href"))).toEqual(["/terminals?needs=1", "/terminals?project=alpha&needs=1"]);
  });

  it("a chip activated from the keyboard keeps the focus: turning a filter on or off never remounts it", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("a", { cwd: "/w/alpha" }), term("b", { cwd: "/w/beta", harness: "omp" })],
    };
    mount();
    const chipOf = (text: string) => screen.getAllByTestId("hub-chip").find((c) => c.textContent === text) as HTMLElement;
    for (const text of ["claude", "omp"]) {
      const chip = chipOf(text);
      chip.focus();
      fireEvent.click(chip);
      expect(chipOf(text).getAttribute("aria-current"), text).toBe("true");
      // The same element, still focused: its URL changed, its identity did not.
      expect(chipOf(text), text).toBe(chip);
      expect(document.activeElement, text).toBe(chip);
      fireEvent.click(chip);
      expect(chip.getAttribute("aria-current"), text).toBeNull();
      expect(document.activeElement, text).toBe(chip);
    }
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
  });

  it("a project named like a harness is still its own chip on a phone", () => {
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: q.includes("max-width"), media: q, addEventListener() {}, removeEventListener() {} }));
    m.terms = { isLoading: false, isError: false, terms: [term("a", { cwd: "/w/claude" })] };
    mount();
    const same = screen.getAllByTestId("hub-chip").filter((c) => c.textContent === "claude");
    expect(same.map((c) => c.getAttribute("href"))).toEqual(["/terminals?project=claude", "/terminals?harness=claude"]);
  });

  it("the name of a project reads in its own direction, on the button and on a phone's chip", () => {
    const name = "\u05e4\u05e8\u05d5\u05d9\u05e7\u05d8";
    m.terms = { isLoading: false, isError: false, terms: [term("a", { cwd: `/w/${name}` })] };
    mount(`/terminals?project=${encodeURIComponent(name)}`);
    expect(screen.getByTestId("scope-choice").querySelector('span[dir="auto"]')?.textContent).toBe(name);
    cleanup();
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: q.includes("max-width"), media: q, addEventListener() {}, removeEventListener() {} }));
    mount();
    const chip = screen.getAllByTestId("hub-chip").find((c) => c.textContent === name) as HTMLElement;
    expect(chip.querySelector('span[dir="auto"]')?.textContent).toBe(name);
  });

  it("opening a row hands the focus to the same terminal in the page that opens", async () => {
    m.terms = { isLoading: false, isError: false, terms: [term("t1"), term("t2", { cwd: "/w/beta" })] };
    // The opened page's left column, reduced to what the hand-off looks for.
    function Column() {
      return (
        <>
          <a href="/terminals/t2" data-switch-row="" data-term="t2">
            other
          </a>
          <a href="/terminals/t1" data-switch-row="" data-term="t1">
            opened
          </a>
        </>
      );
    }
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <Routes>
            <Route path="/terminals" element={<TerminalsPageRoute />} />
            <Route path="/terminals/:id" element={<Column />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const row = rowOf("t1");
    row.focus();
    fireEvent.click(row);
    expect(screen.queryByTestId("hub-page")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByText("opened")));
  });

  describe("TERMUI: grouped by project", () => {
    const mixed = () => ({
      isLoading: false,
      isError: false,
      terms: [
        term("i1", { cwd: "/w/idle-new", session_id: "s-i1", started_unix: 900 }),
        term("i2", { cwd: "/w/idle-old", session_id: "s-i2", started_unix: 100 }),
        term("d1", { cwd: "/w/only-done", pane_dead: true, exit_code: 0, started_unix: 950 }),
        term("w1", { cwd: "/w/busy", state: "working", started_unix: 50 }),
        term("w2", { cwd: "/w/busy", session_id: "s-w2", started_unix: 60 }),
        term("wd", { cwd: "/w/busy", pane_dead: true, exit_code: 2, started_unix: 70 }),
        term("n1", { cwd: "/w/asks", blocked: true, started_unix: 10 }),
      ],
    });

    it("one section per project, the most urgent project first and a project with only completed terminals last", () => {
      m.terms = mixed();
      mount();
      expect(projects()).toEqual(["asks", "busy", "idle-new", "idle-old", "only-done"]);
      for (const g of screen.getAllByTestId("hub-group")) {
        expect(g.tagName).toBe("SECTION");
        expect(g.getAttribute("aria-label")).toBe(g.getAttribute("data-project"));
        expect(within(g).getByRole("heading").textContent).toBe(g.getAttribute("data-project"));
      }
    });

    it("a project's completed terminals sit inside it, folded; a project with nothing running shows them at once", () => {
      m.terms = mixed();
      mount();
      const busy = groupOf("busy");
      expect(rowIds(within(busy).getByTestId("hub-group-live"))).toEqual(["w1", "w2"]);
      const folded = within(busy).getByTestId("hub-group-ended") as HTMLDetailsElement;
      expect(folded.tagName).toBe("DETAILS");
      expect(folded.open).toBe(false);
      expect(folded.querySelector("summary")?.textContent).toBe("Ended (1)");
      expect(rowIds(folded)).toEqual(["wd"]);
      // No completed terminals, no details.
      expect(within(groupOf("asks")).queryByTestId("hub-group-ended")).toBeNull();
      const done = groupOf("only-done");
      expect(within(done).queryByTestId("hub-group-live")).toBeNull();
      expect((within(done).getByTestId("hub-group-ended") as HTMLDetailsElement).open).toBe(true);
      expect(rowIds(done)).toEqual(["d1"]);
    });

    it("the group header names the project's state in a mark and a word, then counts its terminals per state", () => {
      m.terms = mixed();
      mount();
      const head = (p: string) => within(groupOf(p));
      expect(head("busy").getByTestId("hub-group-run").textContent).toBe("working");
      expect(head("busy").getByTestId("hub-group-run").querySelector(".kb-statemark")?.getAttribute("data-state")).toBe("working");
      expect(head("busy").getByTestId("hub-group-summary").textContent).toBe("1 working \u00b7 1 idle \u00b7 1 ended");
      expect(head("asks").getByTestId("hub-group-run").textContent).toBe("needs you");
      expect(head("asks").getByTestId("hub-group-summary").textContent).toBe("1 needs you");
      expect(head("only-done").getByTestId("hub-group-run").textContent).toBe("ended");
      expect(head("only-done").getByTestId("hub-group-summary").textContent).toBe("1 ended");
    });

    it("one moving mark per terminal: a group header's mark is still, each row's mark is not", () => {
      m.terms = mixed();
      mount();
      for (const g of screen.getAllByTestId("hub-group")) {
        const project = g.getAttribute("data-project") ?? "";
        const header = within(g).getByTestId("hub-group-run").querySelector(".kb-statemark") as HTMLElement;
        expect(header.getAttribute("data-still"), project).toBe("true");
        const rows = within(g).getAllByTestId("hub-row");
        // The header repeats the state of a row that already shows it, mark and all.
        expect(rows.some((r) => r.getAttribute("data-run") === header.getAttribute("data-state")), project).toBe(true);
        for (const r of rows) {
          expect(r.querySelector(".kb-runbadge .kb-statemark")?.hasAttribute("data-still"), project).toBe(false);
        }
      }
    });

    it("the tally counts every terminal of the window by state, whatever the filter", () => {
      m.terms = mixed();
      const counts = () =>
        Array.from(screen.getByTestId("hub-tally").querySelectorAll(".kb-chart__entry")).map(
          (e) => `${e.getAttribute("data-run")}=${e.querySelector(".kb-chart__count")?.textContent}`,
        );
      mount();
      expect(within(screen.getByTestId("hub-tally")).getByRole("img", { name: "Terminals by state" })).toBeTruthy();
      expect(counts()).toEqual(["needs=1", "working=1", "idle=3", "ended=2"]);
      // Display only: the tally is not a second filter.
      expect(screen.getByTestId("hub-tally").querySelector("button")).toBeNull();
      cleanup();
      mount("/terminals?project=busy");
      expect(projects()).toEqual(["busy"]);
      expect(counts()).toEqual(["working=1", "idle=1", "ended=1"]);
    });

    it("filters narrow the groups: a project chip leaves one group, the harness filter drops the others' rows", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [
          term("a1", { cwd: "/w/alpha" }),
          term("a2", { cwd: "/w/alpha", harness: "omp" }),
          term("ad", { cwd: "/w/alpha", harness: "omp", pane_dead: true }),
          term("b1", { cwd: "/w/beta" }),
        ],
      };
      mount("/terminals?harness=omp");
      expect(projects()).toEqual(["alpha"]);
      expect(ids()).toEqual(["a2", "ad"]);
      expect(within(groupOf("alpha")).getByTestId("hub-group-summary").textContent).toBe("1 starting \u00b7 1 ended");
      cleanup();
      mount("/terminals?project=beta");
      expect(projects()).toEqual(["beta"]);
      expect(ids()).toEqual(["b1"]);
    });
  });

  describe("TERMUI: the page reads the one shared join (useSwitchRows)", () => {
    // Another surface in the same tree, as the switcher, the rail and the preview card are.
    const other: { rows: HubRow[] } = { rows: [] };
    function OtherSurface() {
      other.rows = useSwitchRows();
      return null;
    }
    let qc: QueryClient;
    const tree = (withOther: boolean) => (
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <Routes>
            <Route path="/terminals" element={<>{withOther ? <OtherSurface /> : null}<TerminalsPageRoute /></>} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>
    );
    beforeEach(() => {
      qc = new QueryClient();
      other.rows = [];
    });
    const nameOf = (id: string) => rowOf(id).querySelector(".kb-hub__name")?.textContent;

    it("its rows are the hook's rows: the same array is filtered, nothing is joined twice, every name agrees", () => {
      // A name only this browser's memory knows: the terminal ended and lost its session.
      rememberNames([{ id: "gone", title: "Ship the importer", source: "derived", sid: "s-old" }]);
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [
          term("gone", { pane_dead: true, session_id: null, started_unix: 50 }),
          term("a", { session_id: "s1", started_unix: 200 }),
          term("b", { started_unix: 100 }),
        ],
      };
      m.live = { rows: [liveRow("s1", { title: "Fix it" })], loading: false };
      vi.mocked(joinHub).mockClear();
      vi.mocked(filterHub).mockClear();
      const { rerender } = render(tree(true));

      expect(other.rows.map((r) => r.term.id)).toEqual(["a", "b", "gone"]);
      expect(other.rows.find((r) => r.term.id === "gone")).toMatchObject({ title: "Ship the importer", titleSource: "memory" });
      // The page filtered the very array the other surface holds, and shows its rows in its order.
      expect(vi.mocked(filterHub).mock.lastCall?.[0]).toBe(other.rows);
      expect(ids()).toEqual(["a", "b", "gone"]);
      for (const r of other.rows) expect(nameOf(r.term.id), r.term.id).toBe(r.title);
      expect(nameOf("gone")).toBe("Ship the importer");

      // Every join was the shared one: a join's result is the array the page filtered, and a
      // re-render with nothing new joins and filters nothing.
      const joins = vi.mocked(joinHub).mock.calls.length;
      const filters = vi.mocked(filterHub).mock.calls.length;
      rerender(tree(true));
      expect(vi.mocked(joinHub)).toHaveBeenCalledTimes(joins);
      expect(vi.mocked(filterHub)).toHaveBeenCalledTimes(filters);
    });

    it("mounted alone, the page joins exactly as often as another surface alone would", () => {
      const fixture = () => {
        localStorage.clear();
        m.terms = { isLoading: false, isError: false, terms: [term("a", { session_id: "s1" }), term("b")] };
        m.live = { rows: [liveRow("s1", { title: "Fix it" })], loading: false };
        vi.mocked(joinHub).mockClear();
      };
      fixture();
      render(
        <QueryClientProvider client={qc}>
          <OtherSurface />
        </QueryClientProvider>,
      );
      const alone = vi.mocked(joinHub).mock.calls.length;
      expect(alone).toBeGreaterThan(0);
      cleanup();
      fixture();
      render(tree(false));
      expect(vi.mocked(joinHub)).toHaveBeenCalledTimes(alone);
    });

    it("a terminal that ends while only this page is mounted keeps its name after the next list read", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a", { session_id: "s1" })] };
      m.live = { rows: [liveRow("s1", { title: "Fix it" })], loading: false };
      const { rerender } = render(tree(false));
      expect(nameOf("a")).toBe("Fix it");
      // The page itself is the memory writer here: no switcher, rail or header is mounted.
      expect(loadPrefs().names.a).toMatchObject({ name: "Fix it", source: "derived" });

      // The next read: the pane is dead, the session unbound, its live row gone.
      m.terms = { isLoading: false, isError: false, terms: [term("a", { pane_dead: true, session_id: null })] };
      m.live = { rows: [], loading: false };
      rerender(tree(false));
      expect(rowOf("a").getAttribute("data-run")).toBe("ended");
      expect(rowOf("a").closest('[data-testid="hub-group-ended"]')).not.toBeNull();
      expect(nameOf("a")).toBe("Fix it");
      expect(inOrder(spoken("a"), ["Fix it", "ended"])).toBe(true);
    });
  });

  describe("TERMUI: a row says what its terminal is doing", () => {
    it("the run state as mark, word and time in state, then the headline; the name line carries the harness", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [term("a", { session_id: "s1", harness: "codex", started_unix: NOW - 7200 })],
      };
      m.live = {
        rows: [liveRow("s1", { state: "working", since_unix: NOW - 300, last_tool: "Bash", title: "Fix the thing" })],
        loading: false,
      };
      mount();
      const row = rowOf("a");
      expect(row.getAttribute("data-run")).toBe("working");
      const badge = within(row).getByTestId("run-badge");
      expect(badge.getAttribute("data-run")).toBe("working");
      expect(badge.querySelector(".kb-statemark")?.getAttribute("data-state")).toBe("working");
      expect(badge.querySelector(".kb-runbadge__word")?.textContent).toBe("working");
      expect(badge.querySelector(".kb-runbadge__age")?.textContent).toBe("5m");
      expect(within(row).getByTestId("hub-headline").textContent).toBe("Last tool started: Bash");
      expect(row.querySelector(".kb-hub__nameline .kb-hub__name")?.textContent).toBe("Fix the thing");
      expect(within(row).getByTestId("hub-harness").textContent).toBe("codex");
      // The trailing age column and the old state word are gone.
      expect(row.querySelector(".kb-hub__age")).toBeNull();
      expect(row.querySelector(".kb-hub__tier")).toBeNull();
    });

    it("names resolve their own direction, so a right-to-left name is never cut at its beginning", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a", { session_id: "s1" })] };
      m.live = { rows: [liveRow("s1", { title: "\u05ea\u05d9\u05e7\u05d5\u05df flaky tests" })], loading: false };
      mount();
      const name = rowOf("a").querySelector(".kb-hub__name") as HTMLElement;
      expect(name.textContent).toBe("\u05ea\u05d9\u05e7\u05d5\u05df flaky tests");
      expect(name.getAttribute("dir")).toBe("auto");
      expect(within(groupOf("alpha")).getByRole("heading").getAttribute("dir")).toBe("auto");
    });

    it("the group header keeps the folder icon and the project name in one box", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [term("a", { cwd: "/w/a-very-long-project-directory-name-that-does-not-fit-a-phone" })],
      };
      mount();
      const heading = screen.getByRole("heading", { name: "a-very-long-project-directory-name-that-does-not-fit-a-phone" });
      const box = heading.parentElement as HTMLElement;
      expect(box.className).toBe("kb-hub__group-title");
      expect(Array.from(box.children).map((c) => c.tagName.toLowerCase())).toEqual(["svg", "h2"]);
    });

    it("every row is named by its content: the name, the harness, the state, what it is doing", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [term("a", { blocked: true }), term("b"), term("c", { pane_dead: true })],
      };
      mount();
      for (const r of screen.getAllByTestId("hub-row")) expect(r.hasAttribute("aria-label")).toBe(false);
      const title = (id: string) => rowOf(id).querySelector(".kb-hub__name")?.textContent ?? "";
      expect(inOrder(spoken("a"), [title("a"), "claude", "needs you", "Waiting for you"])).toBe(true);
      expect(inOrder(spoken("b"), [title("b"), "claude", "starting", "Waiting for the session to report in"])).toBe(true);
      expect(inOrder(spoken("c"), [title("c"), "claude", "ended", "Ended"])).toBe(true);
      expect(screen.getAllByTestId("hub-row").map((r) => r.getAttribute("data-run"))).toEqual(["needs", "starting", "ended"]);
    });

    it("the row's name says everything the row shows: asks, time in state, model, branch, cost, context, start", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [term("a", { session_id: "s1", harness: "codex", started_unix: NOW - 7200, renderer: "fullscreen" })],
      };
      m.live = {
        rows: [
          liveRow("s1", {
            title: "Fix the thing",
            blocked: true,
            blocked_since_unix: NOW - 120,
            request: { summary: "Run cargo test" } as LiveStatusRow["request"],
            status: { model: "opus-4", branch: "feat/hub", cost_usd: 12.8, context_pct: 91 },
          }),
        ],
        loading: false,
      };
      act(() => setMarks({ a: { asks: true, finishedUnseen: false } }));
      mount();
      try {
        const name = spoken("a");
        expect(
          inOrder(name, [
            "Fix the thing",
            "codex",
            "needs you",
            "2m",
            "asks",
            "Run cargo test",
            "opus-4",
            "feat/hub",
            "$12.80",
            "Context 91%",
            "started 2h ago",
            "own screen",
          ]),
          name,
        ).toBe(true);
        // The bar beside "Context 91%" repeats it, and the state mark repeats the state word: neither is read twice.
        expect(name.split("Context 91%")).toHaveLength(2);
        expect(name.split("needs you")).toHaveLength(2);
        expect(within(rowOf("a")).getByTestId("hub-facts").querySelector('[role="img"]')).toBeNull();
      } finally {
        act(() => __resetMarks());
      }
    });

    it("the headline and the branch read in their own direction", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a", { session_id: "s1" })] };
      m.live = {
        rows: [liveRow("s1", { state: "waiting", last_line: "\u05e1\u05d9\u05d9\u05de\u05ea\u05d9", status: { branch: "\u05e2\u05e0\u05e3/x" } })],
        loading: false,
      };
      mount();
      const headline = within(rowOf("a")).getByTestId("hub-headline");
      expect(headline.textContent).toBe("\u05e1\u05d9\u05d9\u05de\u05ea\u05d9");
      expect(headline.getAttribute("dir")).toBe("auto");
      const branch = rowOf("a").querySelector('[data-fact="branch"] [dir="auto"]');
      expect(branch?.textContent).toBe("\u05e2\u05e0\u05e3/x");
    });

    it("the facts line lists only what the harness reported: model, branch, cost, context with a meter, start, renderer", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [
          term("full", { session_id: "s1", started_unix: NOW - 7200, renderer: "fullscreen" }),
          term("bare", { session_id: "s2", started_unix: NOW - 30 }),
        ],
      };
      m.live = {
        rows: [
          liveRow("s1", { status: { model: "opus-4", branch: "feat/hub", cost_usd: 1.5, context_pct: 93.6 } }),
          liveRow("s2"),
        ],
        loading: false,
      };
      mount();
      const facts = (id: string) =>
        Array.from(within(rowOf(id)).getByTestId("hub-facts").querySelectorAll("[data-fact]")).map(
          (f) => `${f.getAttribute("data-fact")}:${f.textContent}`,
        );
      expect(facts("full")).toEqual([
        "model:opus-4",
        "branch:feat/hub",
        "cost:$1.50",
        "context:Context 94%",
        "started:started 2h ago",
        "renderer:own screen",
      ]);
      // The bar repeats the words beside it, so it is drawn but not read.
      const meter = rowOf("full").querySelector('[data-fact="context"] svg') as SVGElement;
      expect(meter.getAttribute("data-tone")).toBe("err");
      expect(within(rowOf("full")).queryByRole("img", { name: "Context 94%" })).toBeNull();
      expect(facts("bare")).toEqual(["started:started just now"]);
    });

    it("an ended row shows the ended badge, how it exited and when it started, nothing else", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [
          term("ok", { pane_dead: true, exit_code: 0, session_id: "s1", started_unix: NOW - 86400 * 2, renderer: "fullscreen" }),
          term("bad", { pane_dead: true, exit_code: 2 }),
          term("gone", { stale: true, state: "working" }),
        ],
      };
      m.live = { rows: [liveRow("s1", { status: { model: "opus-4", context_pct: 50 } })], loading: false };
      mount();
      for (const id of ["ok", "bad", "gone"]) {
        const row = rowOf(id);
        expect(row.getAttribute("data-run"), id).toBe("ended");
        expect(within(row).getByTestId("run-badge").querySelector(".kb-runbadge__word")?.textContent, id).toBe("ended");
        expect(row.closest('[data-testid="hub-group-ended"]'), id).not.toBeNull();
      }
      expect(within(rowOf("ok")).getByTestId("hub-headline").textContent).toBe("Exited cleanly");
      expect(within(rowOf("bad")).getByTestId("hub-headline").textContent).toBe("Exited with code 2");
      // A terminal whose holder is gone left no exit status: it is ended, not "working", and says why.
      expect(within(rowOf("gone")).getByTestId("hub-headline").textContent).toBe("Not answering");
      expect(within(rowOf("ok")).getByTestId("hub-facts").textContent).toBe("started 2d ago");
    });

    it("a pinned row keeps its run state and shows the pin by its name", () => {
      localStorage.clear();
      m.terms = { isLoading: false, isError: false, terms: [term("a", { state: "working" })] };
      mount();
      fireEvent.click(screen.getByTestId("hub-pin"));
      const row = rowOf("a");
      expect(row.getAttribute("data-tier")).toBe("pinned");
      expect(row.getAttribute("data-run")).toBe("working");
      expect(row.querySelector(".kb-hub__nameline .kb-hub__pinmark")).not.toBeNull();
      localStorage.clear();
    });
  });

  describe("TERMUI: hover preview and warm-up", () => {
    it("each row is a peek trigger that opens below it; hovering reaches the trigger", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a"), term("b", { pane_dead: true })] };
      mount();
      expect(fx.peekOpts.filter((o) => o.id === "a").every((o) => o.side === "below" && o.disabled === false)).toBe(true);
      expect(new Set(fx.peekOpts.map((o) => o.id))).toEqual(new Set(["a", "b"]));
      fireEvent.pointerEnter(rowOf("a"));
      expect(fx.peekEnter).toHaveBeenCalledWith("a");
    });

    it("a mouse or pen press or Enter on a row mints its ticket ahead of the switch; a new-tab press does not", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a")] };
      mount();
      fireEvent.pointerDown(rowOf("a"), { button: 0, pointerType: "mouse" });
      expect(fx.premint.mock.calls).toEqual([["a"]]);
      fireEvent.keyDown(rowOf("a"), { key: "Enter" });
      expect(fx.premint.mock.calls).toEqual([["a"], ["a"]]);
      fireEvent.pointerDown(rowOf("a"), { button: 0, pointerType: "pen" });
      expect(fx.premint).toHaveBeenCalledTimes(3);
      fireEvent.keyDown(rowOf("a"), { key: "Tab" });
      fireEvent.pointerDown(rowOf("a"), { button: 0, pointerType: "mouse", ctrlKey: true });
      fireEvent.pointerDown(rowOf("a"), { button: 1, pointerType: "mouse" });
      expect(fx.premint).toHaveBeenCalledTimes(3);
    });

    it("a touch press on a row mints nothing: it is as often the start of a scroll as a tap", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a"), term("b", { cwd: "/w/beta" })] };
      mount();
      fireEvent.pointerDown(rowOf("a"), { button: 0, pointerType: "touch" });
      fireEvent.pointerDown(rowOf("b"), { button: 0, pointerType: "touch" });
      expect(fx.premint).not.toHaveBeenCalled();
      // The same row still mints for a mouse.
      fireEvent.pointerDown(rowOf("a"), { button: 0, pointerType: "mouse" });
      expect(fx.premint.mock.calls).toEqual([["a"]]);
    });

    it("warms the terminal panel once the page is idle, and not at all when it unmounts first", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a")] };
      const idle: { cb: () => void; cancelled: boolean }[] = [];
      vi.stubGlobal("requestIdleCallback", (cb: () => void) => idle.push({ cb, cancelled: false }) - 1);
      vi.stubGlobal("cancelIdleCallback", (h: number) => {
        idle[h].cancelled = true;
      });
      mount();
      expect(fx.prefetch).not.toHaveBeenCalled();
      expect(idle).toHaveLength(1);
      act(() => idle[0].cb());
      expect(fx.prefetch).toHaveBeenCalledTimes(1);
      cleanup();
      mount();
      cleanup();
      expect(idle[1].cancelled).toBe(true);
    });

    it("without requestIdleCallback it falls back to a short timer, cancelled on unmount", () => {
      vi.useFakeTimers();
      try {
        m.terms = { isLoading: false, isError: false, terms: [term("a")] };
        mount();
        vi.advanceTimersByTime(199);
        expect(fx.prefetch).not.toHaveBeenCalled();
        vi.advanceTimersByTime(1);
        expect(fx.prefetch).toHaveBeenCalledTimes(1);
        cleanup();
        mount();
        cleanup();
        vi.advanceTimersByTime(500);
        expect(fx.prefetch).toHaveBeenCalledTimes(1);
      } finally {
        vi.useRealTimers();
      }
    });
  });

  describe("DK-HUB desktop rows and header", () => {
    it("Pin, End and More render at rest, with their ids", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a")] };
      mount();
      const item = screen.getByTestId("hub-item");
      expect(within(item).getByTestId("hub-pin")).toBeTruthy();
      expect(within(item).getByTestId("kb-term-end").textContent).toBe("End");
      expect(within(item).getByTestId("hub-actions-menu")).toBeTruthy();
    });

    it("one pressed Needs pill toggles the filter; there is no hub-needs-count node", () => {
      m.terms = { isLoading: false, isError: false, terms: [term("a", { blocked: true }), term("b")] };
      mount();
      expect(screen.queryByTestId("hub-needs-count")).toBeNull();
      const pill = screen.getByTestId("hub-needs-filter");
      expect(pill.getAttribute("aria-pressed")).toBe("false");
      expect(pill.getAttribute("aria-label")).toBe("Needs you, 1");
      fireEvent.click(pill);
      expect(screen.getByTestId("where").textContent).toBe("/terminals?needs=1");
      expect(screen.getByTestId("hub-needs-filter").getAttribute("aria-pressed")).toBe("true");
      expect(ids()).toEqual(["a"]);
    });

    const nine = (): TermRow[] => "abcdefghi".split("").map((c) => term(c, { cwd: `/w/proj-${c}` }));

    it("nine projects are behind the one button", () => {
      m.terms = { isLoading: false, isError: false, terms: nine() };
      mount();
      expect(screen.getAllByTestId("hub-chip").map((c) => c.textContent)).toEqual(["claude"]);
      expect(screen.getByTestId("scope-choice").getAttribute("aria-label")).toBe("This window shows: Everything");
      expect(scopes()).toHaveLength(10);
      fireEvent.click(scopeItem("proj-h"));
      expect(screen.getByTestId("where").textContent).toBe("/terminals?project=proj-h");
    });

    const withEnded = () => ({
      isLoading: false,
      isError: false,
      terms: [term("live1"), term("dead1", { pane_dead: true })],
    });

    it("Clear ended stays disabled while its confirm is open", async () => {
      m.terms = withEnded();
      let answer: (v: boolean) => void = () => {};
      confirmMock.mockImplementationOnce(() => new Promise<boolean>((r) => (answer = r)));
      mount();
      const clear = screen.getByTestId("hub-clear-ended") as HTMLButtonElement;
      expect(clear.disabled).toBe(false);
      fireEvent.click(clear);
      await waitFor(() => expect((screen.getByTestId("hub-clear-ended") as HTMLButtonElement).disabled).toBe(true));
      await act(async () => answer(false));
      await waitFor(() => expect((screen.getByTestId("hub-clear-ended") as HTMLButtonElement).disabled).toBe(false));
    });

    it("End and Remove keep their words", () => {
      m.terms = withEnded();
      mount();
      const labels = screen.getAllByTestId("kb-term-end").map((b) => b.textContent);
      expect(labels).toEqual(["End", "Remove"]);
    });

    it("Clear ended is one page-level button, a Trash and its words, same id", () => {
      m.terms = withEnded();
      mount();
      expect(screen.getAllByTestId("hub-clear-ended")).toHaveLength(1);
      const clear = screen.getByRole("button", { name: "Clear ended" });
      expect(clear.getAttribute("data-testid")).toBe("hub-clear-ended");
      expect(clear.querySelector("svg")).not.toBeNull();
      expect(clear.closest('[data-testid="hub-group"]')).toBeNull();
    });
  });

  it("live-status loading or empty never blocks the list; a bound idle live row adds its title and last line", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("a", { session_id: "s1" }), term("b")],
    };
    m.live = { rows: [], loading: true };
    mount();
    expect(ids()).toEqual(["a", "b"]);
    cleanup();
    m.live = {
      rows: [liveRow("s1", { state: "waiting", title: "Fix the thing", last_line: "running tests" })],
      loading: false,
    };
    mount();
    const row = screen.getAllByTestId("hub-row").find((r) => r.getAttribute("data-term") === "a")!;
    expect(row.textContent).toContain("Fix the thing");
    expect(row.textContent).toContain("running tests");
  });

  it("a live-blocked row counts as needs-you even when the term row is not blocked", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a", { session_id: "s1" }), term("b")] };
    m.live = { rows: [liveRow("s1", { blocked: true, blocked_since_unix: 5 })], loading: false };
    mount();
    expect(ids()).toEqual(["a", "b"]);
    expect(screen.getByTestId("hub-needs-filter").getAttribute("aria-label")).toBe("Needs you, 1");
  });
});

const sessionRow = (o: Record<string, unknown> = {}) => ({
  id: "i",
  session_id: "sid1",
  harness: "codex",
  cwd: "/p/x",
  started_at: 1_700_000_000,
  display_name: "Fix it",
  project_key: "proj",
  ...o,
});

describe("New session (HUBHOST)", () => {
  it("closing the dialog returns focus to the New session button", async () => {
    mount();
    const btn = screen.getByTestId("hub-new");
    fireEvent.click(btn);
    fireEvent.click(screen.getByTestId("launch-close"));
    await waitFor(() => expect(document.activeElement).toBe(btn));
  });

  it("each row has an End/Remove button that does not navigate", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("a"), term("dead", { pane_dead: true })],
    };
    mount();
    const btns = screen.getAllByTestId("kb-term-end");
    expect(btns.map((b) => b.textContent).sort()).toEqual(["End", "Remove"]);
    fireEvent.click(btns[0]);
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
  });

  it("is in the header and opens the launcher in the empty state", () => {
    mount();
    expect(screen.getByTestId("hub-empty")).toBeTruthy();
    expect(screen.queryByTestId("launch-modal")).toBeNull();
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
    expect(posts()).toHaveLength(0);
  });

  it("also works while loading, on a list error and with rows", () => {
    m.terms = { terms: [], isLoading: true, isError: false };
    mount();
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
    cleanup();
    m.terms = { terms: [], isLoading: false, isError: true };
    mount();
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
    cleanup();
    m.terms = { isLoading: false, isError: false, terms: [term("a")] };
    mount();
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
  });

  it("offers no other launch while one is under way, and keeps the focus", () => {
    mount();
    vi.stubGlobal("fetch", () => new Promise<Response>(() => {}));
    const ctl = new AbortController();
    const btn = screen.getByTestId("hub-new");
    btn.focus();
    act(() => {
      void startTerminal({ harness: "claude", cwd: "/w" }, "", { from: null, touch: false }, ctl.signal);
    });
    expect(btn.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(btn);
    fireEvent.click(btn);
    expect(screen.queryByTestId("launch-modal")).toBeNull();
    act(() => ctl.abort());
    expect(btn.hasAttribute("aria-disabled")).toBe(false);
    fireEvent.click(btn);
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
  });

  it("a not-admitted caller has no button", () => {
    m.identity = { terminal_admitted: false };
    mount();
    expect(screen.queryByTestId("hub-new")).toBeNull();
  });

  it("one POST on the Launch click, then lands on /terminals/<id> with the launch hint and invalidates [terms]", async () => {
    const { spy } = mount();
    fireEvent.click(screen.getByTestId("hub-new"));
    fireEvent.change(screen.getByTestId("launch-cwd"), { target: { value: "/tmp/x" } });
    fireEvent.click(screen.getByTestId("launch-review"));
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /tmp/x");
    expect(posts()).toHaveLength(0);
    fireEvent.click(screen.getByTestId("launch-confirm"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals/t9"));
    expect(posts()).toHaveLength(1);
    expect(posts()[0].body).toMatchObject({ cwd: "/tmp/x" });
    expect(JSON.parse(screen.getByTestId("where-state").textContent!)).toEqual({
      fromHub: true,
      depth: 1,
      launched: { id: "t9", harness: (posts()[0].body as { harness: string }).harness },
    });
    expect(spy).toHaveBeenCalledWith({ queryKey: ["terms"] });
  });
});

describe("deep link ?launch=1&resume= (HUBHOST, H4)", () => {
  it("opens the dialog prefilled from the fetched row, strips the params with replace, and never POSTs on load", async () => {
    details.sid1 = { status: 200, body: sessionRow() };
    mount("/terminals?project=alpha&launch=1&resume=sid1");
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals?project=alpha"));
    // The dialog survives the strip.
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
    await waitFor(() =>
      expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(screen.getByTestId("launch-review"));
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /p/x");
    expect(screen.getByTestId("launch-confirm-harness").textContent).toBe("Harness: Codex");
    expect(posts()).toHaveLength(0);
    fireEvent.click(screen.getByTestId("launch-confirm"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "codex", cwd: "/p/x", resume_sid: "sid1" });
  });

  it("the link of Go on here anyway starts the second copy it asks for", async () => {
    details.sid1 = { status: 200, body: sessionRow() };
    mount("/terminals?launch=1&resume=sid1&anyway=1");
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    await waitFor(() => expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId("launch-review"));
    fireEvent.click(screen.getByTestId("launch-confirm"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "codex", cwd: "/p/x", resume_sid: "sid1", second_copy: true });
  });

  it("?launch=1&past=1 opens at the past sessions, once", async () => {
    mount("/terminals?launch=1&past=1");
    expect(screen.getByTestId("launch-resume-panel")).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    fireEvent.click(screen.getByTestId("launch-close"));
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(screen.getByTestId("launch-new-form")).toBeTruthy();
  });

  it("?launch=1&from=<terminal> puts that terminal's project first, is stripped, and is for that opening alone", async () => {
    m.terms = { terms: [term("t1", { cwd: "/w/kitchen" })], isLoading: false, isError: false };
    const starts = mkStarts([mkProject("garden"), mkProject("kitchen")]);
    const first = () => screen.getAllByTestId("launch-start-row")[0].getAttribute("data-project");
    mount("/terminals?launch=1&from=t1", starts);
    expect(first()).toBe("p-kitchen");
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    expect(first()).toBe("p-kitchen");
    expect(posts()).toHaveLength(0);
    fireEvent.click(screen.getByTestId("launch-close"));
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(first()).toBe("p-garden");
  });

  it("the page's project filter puts that project first", () => {
    m.terms = { terms: [term("t1", { cwd: "/w/kitchen", project: "kitchen" })], isLoading: false, isError: false };
    mount("/terminals?project=kitchen", mkStarts([mkProject("garden"), mkProject("kitchen")]));
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(screen.getAllByTestId("launch-start-row").map((r) => r.getAttribute("data-project"))).toEqual(["p-kitchen", "p-garden"]);
  });

  it("remounting at the stripped URL does not reopen it", async () => {
    details.sid1 = { status: 200, body: sessionRow() };
    mount("/terminals?launch=1&resume=sid1");
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    cleanup();
    mount("/terminals");
    expect(screen.queryByTestId("launch-modal")).toBeNull();
  });

  it("Back after the strip does not land on the launch URL or reopen the dialog (replace, not push)", async () => {
    details.sid1 = { status: 200, body: sessionRow() };
    let nav: ReturnType<typeof useNavigate> | null = null;
    function Grab() {
      nav = useNavigate();
      return null;
    }
    const qc = new QueryClient();
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals?x=1", "/terminals?launch=1&resume=sid1"]} initialIndex={1}>
          <Routes>
            <Route path="/terminals" element={<><TerminalsPageRoute /><Where /><Grab /></>} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    fireEvent.click(screen.getByTestId("launch-close"));
    act(() => nav!(-1));
    expect(screen.getByTestId("where").textContent).toBe("/terminals?x=1");
    expect(screen.queryByTestId("launch-modal")).toBeNull();
  });

  it("in-page navigation to ?launch=1&resume= opens it once and strips it", async () => {
    details.sid1 = { status: 200, body: sessionRow() };
    let nav: ReturnType<typeof useNavigate> | null = null;
    function Grab() {
      nav = useNavigate();
      return null;
    }
    const qc = new QueryClient();
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <Routes>
            <Route path="/terminals" element={<><TerminalsPageRoute /><Where /><Grab /></>} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(screen.queryByTestId("launch-modal")).toBeNull();
    act(() => nav!("/terminals?launch=1&resume=sid1"));
    await waitFor(() => expect(screen.getByTestId("launch-modal")).toBeTruthy());
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
    expect(posts()).toHaveLength(0);
  });

  it("resume without launch is dropped by the grammar: nothing opens", () => {
    mount("/terminals?resume=sid1");
    expect(screen.queryByTestId("launch-modal")).toBeNull();
    expect(calls.filter((c) => c.url.startsWith("/api/sessions/sid1"))).toHaveLength(0);
  });

  // launch/resume are consumed and `cwd` is not a hub param; `harness` is a hub
  // FILTER param, so it is kept in the URL (and never reaches the dialog).
  it("launch=1 alone opens a blank dialog; harness and cwd in the URL are ignored", async () => {
    mount("/terminals?launch=1&harness=grok&cwd=/evil");
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
    expect(screen.getByTestId("launch-new-form")).toBeTruthy();
    expect((screen.getByTestId("launch-cwd") as HTMLInputElement).value).toBe("");
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals?harness=grok"));
    expect(posts()).toHaveLength(0);
  });

  it("a harness/cwd smuggled next to resume never reaches the confirm", async () => {
    details.sid1 = { status: 200, body: sessionRow() };
    mount("/terminals?launch=1&resume=sid1&harness=grok&cwd=/evil");
    await waitFor(() =>
      expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(screen.getByTestId("launch-review"));
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /p/x");
    expect(screen.getByTestId("launch-confirm-harness").textContent).toBe("Harness: Codex");
  });

  it("an unknown sid shows the error and offers no launch", async () => {
    mount("/terminals?launch=1&resume=nope");
    await waitFor(() => expect(screen.getByTestId("launch-prefill-error")).toBeTruthy());
    expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(true);
    expect(posts()).toHaveLength(0);
  });

  it("not admitted: no dialog and the URL is left alone", () => {
    m.identity = { terminal_admitted: false };
    mount("/terminals?launch=1&resume=sid1");
    expect(screen.queryByTestId("launch-modal")).toBeNull();
    expect(posts()).toHaveLength(0);
  });
});

describe("/terminals attention marks (HUBSWITCH)", () => {
  afterEach(() => act(() => __resetMarks()));

  it("each row shows its own asks / finished mark, distinct in text", () => {
    m.terms = {
      terms: [term("a", { cwd: "/w/one" }), term("b", { cwd: "/w/two" }), term("c", { cwd: "/w/three" })],
      isLoading: false,
      isError: false,
    };
    act(() =>
      setMarks({
        a: { asks: true, finishedUnseen: false },
        b: { asks: false, finishedUnseen: true },
      }),
    );
    mount();
    const row = (id: string) => document.querySelector(`[data-testid="hub-row"][data-term="${id}"]`) as HTMLElement;
    expect(within(row("a")).getByTestId("mark-asks").textContent).toContain("asks");
    expect(within(row("a")).queryByTestId("mark-finished")).toBeNull();
    expect(within(row("b")).getByTestId("mark-finished").textContent).toContain("finished");
    expect(within(row("b")).queryByTestId("mark-asks")).toBeNull();
    expect(within(row("c")).queryByTestId("attention-marks")).toBeNull();
  });
});

describe("/terminals row actions (HUBACT)", () => {
  beforeEach(() => {
    localStorage.clear();
    confirmMock.mockReset();
    confirmMock.mockResolvedValue(false);
  });
  const kills = () => posts().filter((c) => /\/kill(\?|$)/.test(c.url)).map((c) => c.url);
  const endedFixture = () => ({
    isLoading: false,
    isError: false,
    terms: [
      term("live1", { started_unix: 300 }),
      term("dead1", { pane_dead: true, started_unix: 200 }),
      term("dead2", { pane_dead: true, started_unix: 100 }),
      term("gone1", { stale: true, started_unix: 50 }),
    ],
  });

  it("a project's Completed group is collapsed while it has a running terminal and holds dead and stale rows only", () => {
    m.terms = endedFixture();
    mount();
    const ended = screen.getByTestId("hub-group-ended") as HTMLDetailsElement;
    expect(ended.open).toBe(false);
    // Dead and stale rows are one ended tier: newest start first, whichever way they ended.
    expect(within(ended).getAllByTestId("hub-row").map((r) => r.getAttribute("data-term"))).toEqual([
      "dead1",
      "dead2",
      "gone1",
    ]);
    expect(within(screen.getByTestId("hub-group-live")).getAllByTestId("hub-row")).toHaveLength(1);
    expect(ended.querySelector("summary")?.textContent).toBe("Ended (3)");
  });

  it("Clear ended is outside every group and its summary, and does not toggle a group", async () => {
    m.terms = endedFixture();
    confirmMock.mockResolvedValue(false);
    mount();
    const ended = screen.getByTestId("hub-group-ended") as HTMLDetailsElement;
    const summary = ended.querySelector("summary") as HTMLElement;
    const clear = screen.getByTestId("hub-clear-ended");
    expect(summary.querySelector("button")).toBeNull();
    expect(clear.closest("summary")).toBeNull();
    expect(ended.contains(clear)).toBe(false);
    expect(clear.closest('[data-testid="hub-group"]')).toBeNull();
    expect(summary.textContent).not.toContain("Clear ended");
    fireEvent.click(clear);
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(ended.open).toBe(false);
    // The summary toggles the group (jsdom does not run the default action) and never asks.
    ended.open = true;
    fireEvent.click(summary);
    expect(confirmMock).toHaveBeenCalledTimes(1);
  });

  it("Completed rows and the group's open state persist after a refetch", () => {
    m.terms = endedFixture();
    const qc = new QueryClient();
    const tree = () => (
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <Routes>
            <Route path="/terminals" element={<TerminalsPageRoute />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>
    );
    const { rerender } = render(tree());
    const ended = () => screen.getByTestId("hub-group-ended") as HTMLDetailsElement;
    ended().open = true;
    expect(within(ended()).getAllByTestId("hub-row")).toHaveLength(3);
    // Same ids, new array identity (what a refetch hands the page).
    m.terms = endedFixture();
    rerender(tree());
    expect(ended().open).toBe(true);
    expect(within(ended()).getAllByTestId("hub-row").map((r) => r.getAttribute("data-term"))).toEqual([
      "dead1",
      "dead2",
      "gone1",
    ]);
  });

  it("a project that loses its last running terminal opens its Completed group; the operator's toggle stands otherwise", () => {
    m.terms = endedFixture();
    const qc = new QueryClient();
    const tree = () => (
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <Routes>
            <Route path="/terminals" element={<TerminalsPageRoute />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>
    );
    const { rerender } = render(tree());
    const ended = () => screen.getByTestId("hub-group-ended") as HTMLDetailsElement;
    expect(ended().open).toBe(false);
    m.terms = { ...endedFixture(), terms: endedFixture().terms.filter((t) => t.id !== "live1") };
    rerender(tree());
    expect(screen.queryByTestId("hub-group-live")).toBeNull();
    expect(ended().open).toBe(true);
    // Closed by hand, it stays closed across a refetch of the same rows.
    ended().open = false;
    m.terms = { ...endedFixture(), terms: endedFixture().terms.filter((t) => t.id !== "live1") };
    rerender(tree());
    expect(ended().open).toBe(false);
  });

  it("Clear ended asks ONCE, then removes the dead panes and reaps the stale row only: never the live one", async () => {
    m.terms = endedFixture();
    confirmMock.mockResolvedValue(true);
    const ok = vi.spyOn(toast, "ok");
    mount();
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(ok).toHaveBeenCalledWith("Removed 3 of 3"));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0]).toMatchObject({
      title: "Remove 3 ended terminals",
      body: "This clears the ended entries and their exit statuses from the list. Running terminals are not touched.",
    });
    // BPH-A4: the stale row is removed reap-only; a pane-dead row keeps the plain kill.
    expect(kills().sort()).toEqual([
      "/api/terms/dead1/kill",
      "/api/terms/dead2/kill",
      "/api/terms/gone1/kill?only=stale",
    ]);
    // the click on the button did not toggle the group
    expect((screen.getByTestId("hub-group-ended") as HTMLDetailsElement).open).toBe(false);
  });

  it("Clear ended reaches the completed terminals of every project in view (a stale one reap-only)", async () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [
        term("a-live", { cwd: "/w/alpha" }),
        term("a-dead", { cwd: "/w/alpha", pane_dead: true }),
        term("b-dead", { cwd: "/w/beta", pane_dead: true }),
        term("c-gone", { cwd: "/w/gamma", stale: true }),
      ],
    };
    confirmMock.mockResolvedValue(true);
    mount();
    expect(screen.getAllByTestId("hub-group-ended")).toHaveLength(3);
    const ok = vi.spyOn(toast, "ok");
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(ok).toHaveBeenCalledWith("Removed 3 of 3"));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Remove 3 ended terminals" });
    expect(kills().sort()).toEqual([
      "/api/terms/a-dead/kill",
      "/api/terms/b-dead/kill",
      "/api/terms/c-gone/kill?only=stale",
    ]);
  });

  it("Clear ended is offered when the only completed terminals are not answering (reap-only)", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("live1"), term("gone1", { stale: true }), term("gone2", { stale: true })],
    };
    mount();
    // They are filed under Completed and removed reap-only: a holder that answers is never ended.
    expect(screen.getByTestId("hub-group-ended").querySelector("summary")?.textContent).toBe("Ended (2)");
    expect(screen.getByTestId("hub-clear-ended")).toBeTruthy();
  });

  it("Clear ended continues past a failure and names it", async () => {
    m.terms = endedFixture();
    confirmMock.mockResolvedValue(true);
    killFail.add("/api/terms/dead1/kill");
    const err = vi.spyOn(toast, "err");
    mount();
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    // Two ended rows and the stale gone1 (reap-only, BPH-A4): one failure of three.
    expect(kills()).toHaveLength(3);
    expect(String(err.mock.calls[0][0])).toBe("Removed 2 of 3; could not remove dead1");
  });

  it("Clear ended names a stale row that answered as alive and leaves it running (BPH-A4)", async () => {
    m.terms = endedFixture();
    confirmMock.mockResolvedValue(true);
    killNotStale.add("/api/terms/gone1/kill?only=stale");
    const err = vi.spyOn(toast, "err");
    mount();
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(kills()).toHaveLength(3));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toBe("Removed 2 of 3; gone1 answered and is still running (left alone)");
  });

  it("Clear ended declined sends nothing; it is absent when nothing has ended", async () => {
    m.terms = endedFixture();
    mount();
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toEqual([]);
    cleanup();
    m.terms = { isLoading: false, isError: false, terms: [term("live1")] };
    mount();
    expect(screen.queryByTestId("hub-clear-ended")).toBeNull();
  });

  it("Clear ended counts only the rows of the current filter", async () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [
        term("dead1", { pane_dead: true, cwd: "/w/alpha" }),
        term("dead2", { pane_dead: true, cwd: "/w/beta" }),
      ],
    };
    confirmMock.mockResolvedValue(true);
    mount("/terminals?project=beta");
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(kills()).toEqual(["/api/terms/dead2/kill"]);
  });

  it("pin and rename persist and reorder the list without a reload", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("old", { started_unix: 100 }), term("new", { started_unix: 200 })],
    };
    mount();
    expect(ids()).toEqual(["new", "old"]);
    fireEvent.click(within(screen.getAllByTestId("hub-item")[1]).getByTestId("hub-pin"));
    expect(ids()).toEqual(["old", "new"]);
    expect(screen.getAllByTestId("hub-row")[0].getAttribute("data-tier")).toBe("pinned");
    expect(loadPrefs().pins.has("old")).toBe(true);
    const item = screen.getAllByTestId("hub-item")[0];
    fireEvent.click(within(item).getByTestId("hub-actions-menu"));
    fireEvent.click(within(item).getByTestId("hub-act-rename"));
    const input = within(item).getByTestId("hub-rename-input");
    fireEvent.change(input, { target: { value: "build box" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(within(screen.getAllByTestId("hub-item")[0]).getByText("build box")).toBeTruthy();
    expect(loadPrefs().labels.old).toBe("build box");
    expect(screen.getByTestId("hub-prefs-note").textContent).toMatch(/this browser/);
  });

  it("the note says that labels and pins are shared when the runner keeps them", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a", { label: "release", pinned: false, title: null })] };
    mount();
    expect(rowOf("a").querySelector(".kb-hub__name")?.textContent).toBe("release");
    expect(screen.getByTestId("hub-prefs-note").textContent).toBe("Labels and pins are the same on every device.");
  });

  it("a prefs change made elsewhere in this tab renames the row at once (the prefs event)", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("old", { started_unix: 100 }), term("new", { started_unix: 200 })],
    };
    mount();
    expect(screen.queryByText("named in the header")).toBeNull();
    act(() => setLabel("old", "named in the header"));
    expect(rowOf("old").querySelector(".kb-hub__name")?.textContent).toBe("named in the header");
    expect(spoken("old")).toContain("named in the header");
  });

  it("a storage event from another tab re-reads the prefs", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("old", { started_unix: 100 }), term("new", { started_unix: 200 })],
    };
    mount();
    // Another tab's write reaches this one only as a `storage` event.
    localStorage.setItem("kb-term-labels", JSON.stringify([["old", "from tab two"]]));
    expect(screen.queryByText("from tab two")).toBeNull();
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: "kb-term-labels" }));
    });
    expect(screen.getByText("from tab two")).toBeTruthy();
  });

  it("prunes labels of gone terminals after a successful load, never on an error or an empty list", () => {
    setLabel("gone", "stale label");
    setLabel("a", "kept");
    m.terms = { isLoading: false, isError: true, terms: [term("a")] };
    mount();
    expect(loadPrefs().labels.gone).toBe("stale label");
    cleanup();
    m.terms = { isLoading: false, isError: false, terms: [] };
    mount();
    expect(loadPrefs().labels.gone).toBe("stale label");
    cleanup();
    m.terms = { isLoading: false, isError: false, terms: [term("a")] };
    mount();
    expect(loadPrefs().labels.gone).toBeUndefined();
    expect(loadPrefs().labels.a).toBe("kept");
  });
});

describe("prune effect keys on the id set (HUBFIX)", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.mocked(prunePrefs).mockClear();
  });
  const setup = () => {
    const qc = new QueryClient();
    const tree = () => (
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <Routes>
            <Route path="/terminals" element={<TerminalsPageRoute />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>
    );
    return { qc, tree };
  };

  it("a fetching 0 -> 1 -> 0 flip over the same ids prunes once; a changed id prunes again", async () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a"), term("b")] };
    const { qc, tree } = setup();
    const { rerender } = render(tree());
    expect(prunePrefs).toHaveBeenCalledTimes(1);
    let release: () => void = () => {};
    let pending: Promise<unknown> = Promise.resolve();
    await act(async () => {
      pending = qc.fetchQuery({
        queryKey: ["terms"],
        queryFn: () => new Promise<unknown>((r) => { release = () => r([]); }),
      });
    });
    expect(prunePrefs).toHaveBeenCalledTimes(1);
    await act(async () => {
      release();
      await pending;
    });
    await waitFor(() => expect(qc.isFetching({ queryKey: ["terms"] })).toBe(0));
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30));
    });
    rerender(tree());
    expect(prunePrefs).toHaveBeenCalledTimes(1);
    m.terms = { isLoading: false, isError: false, terms: [term("a"), term("c")] };
    rerender(tree());
    expect(prunePrefs).toHaveBeenCalledTimes(2);
    expect(vi.mocked(prunePrefs).mock.calls[1][0]).toEqual(["a", "c"]);
  });

  it("never prunes while fetching, on error, or with empty ids", async () => {
    const { qc, tree } = setup();
    m.terms = { isLoading: false, isError: true, terms: [term("a")] };
    render(tree());
    expect(prunePrefs).not.toHaveBeenCalled();
    cleanup();
    m.terms = { isLoading: false, isError: false, terms: [] };
    render(tree());
    expect(prunePrefs).not.toHaveBeenCalled();
    cleanup();
    m.terms = { isLoading: false, isError: false, terms: [term("a")] };
    let release: () => void = () => {};
    let pending: Promise<unknown> = Promise.resolve();
    await act(async () => {
      pending = qc.fetchQuery({
        queryKey: ["terms"],
        queryFn: () => new Promise<unknown>((r) => { release = () => r([]); }),
      });
    });
    render(tree());
    expect(prunePrefs).not.toHaveBeenCalled();
    await act(async () => {
      release();
      await pending;
    });
    await waitFor(() => expect(prunePrefs).toHaveBeenCalledTimes(1));
  });
});

describe("/terminals phone seams (HUBPHONE)", () => {
  it("each row wraps its End button in the named actions slot", () => {
    m.terms = { terms: [term("a"), term("b", { cwd: "/w/two" })], isLoading: false, isError: false };
    mount();
    const items = screen.getAllByTestId("hub-item");
    expect(items).toHaveLength(2);
    for (const item of items) {
      const slot = item.querySelector('[data-slot="hub-row-actions"]') as HTMLElement;
      expect(slot).toBeTruthy();
      expect(slot.classList.contains("kb-hub__actions")).toBe(true);
      expect(slot.querySelector(".kb-hub__end")).toBeTruthy();
      expect(item.querySelector('[data-testid="hub-row"]')?.contains(slot)).toBe(false);
    }
  });

  it("New session is present in the loading, error and empty states, and in the list", () => {
    m.terms = { terms: [], isLoading: true, isError: false };
    mount();
    expect(screen.getByTestId("hub-new")).toBeTruthy();
    cleanup();
    m.terms = { terms: [], isLoading: false, isError: true };
    mount();
    expect(screen.getByTestId("hub-new")).toBeTruthy();
    cleanup();
    m.terms = { terms: [], isLoading: false, isError: false };
    mount();
    expect(screen.getByTestId("hub-new")).toBeTruthy();
    cleanup();
    m.terms = { terms: [term("a")], isLoading: false, isError: false };
    mount();
    expect(screen.getAllByTestId("hub-new")).toHaveLength(1);
  });
});

describe("SEARCH: the field over the list", () => {
  it("is on the page once the list is read, without a terminal too, and not over a list that is not there", () => {
    mount();
    expect(screen.getByTestId("hub-empty")).toBeTruthy();
    expect(screen.getByTestId("hub-search-input").getAttribute("aria-label")).toBe("Search terminals and past conversations");
    for (const terms of [
      { terms: [], isLoading: true, isError: false },
      { terms: [], isLoading: false, isError: true },
    ]) {
      cleanup();
      m.terms = terms;
      mount();
      expect(screen.queryByTestId("hub-search")).toBeNull();
    }
  });

  it("searches every terminal whatever the filter hides, and Resume of a past conversation opens the launcher here", async () => {
    m.terms = { terms: [term("a", { harness: "omp", label: "shown" }), term("b", { label: "hidden" })], isLoading: false, isError: false };
    mount("/terminals?harness=omp");
    expect(ids()).toEqual(["a"]);
    // A field that is always there takes no focus, and needs no button to open it.
    expect(document.activeElement).toBe(document.body);
    expect(screen.queryByTestId("hub-search-toggle")).toBeNull();
    const found = { terms: [{ id: "b", hits: [{ text: "needle", from_end: 0 }], more: false }], searched: 2, skipped: 0 };
    const other = vi.mocked(fetch).getMockImplementation()!;
    const line = { turn: null, role: "user", text: "needle" };
    const past = {
      schema: "kb-term-search-past/1",
      sessions: [
        { session_id: "s1", kb: "mem", title: "Old work", project: null, harness: "omp", ended_unix: 1, open_term: null, lines: [line] },
      ],
      more: false,
      partial: false,
    };
    vi.mocked(fetch).mockImplementation(async (input, init) => {
      const url = String(input);
      if (url === "/api/terms/search") return new Response(JSON.stringify(found));
      return url === "/api/terms/search/past" ? new Response(JSON.stringify(past)) : other(input, init);
    });
    fireEvent.change(screen.getByTestId("hub-search-input"), { target: { value: "needle" } });
    fireEvent.submit(screen.getByRole("search"));
    const group = await screen.findByTestId("hub-search-term");
    expect(within(group).getByRole("heading").textContent).toContain("hidden");
    expect(screen.getByTestId("where").textContent).toBe("/terminals?harness=omp");
    fireEvent.click(await screen.findByRole("link", { name: "Go on with Old work" }));
    await waitFor(() => expect(calls.some((c) => c.url === "/api/sessions/s1")).toBe(true));
    expect(document.querySelector("dialog")?.open).toBe(true);
    // The launcher is over the page as it was: same filter, same answers.
    expect(screen.getByTestId("where").textContent).toBe("/terminals?harness=omp");
    expect(screen.getByTestId("hub-past-session")).toBeTruthy();
  });
});

describe("TITLEHUB: tab title", () => {
  it("is `Terminals · kb`, with the prefix when the count was set before mount", () => {
    mount();
    expect(document.title).toBe("Terminals \u00b7 kb");
    cleanup();
    act(() => setAttentionCount(2));
    mount();
    expect(document.title).toBe("(2) Terminals \u00b7 kb");
  });

  it("a count that arrives while mounted prefixes the page title; unmount leaves the current count on the base", () => {
    const { unmount } = mountWithUnmount();
    act(() => setAttentionCount(2));
    expect(document.title).toBe("(2) Terminals \u00b7 kb");
    act(() => setAttentionCount(1));
    unmount();
    expect(document.title).toBe("(1) kb");
  });
});

describe("the door to the To review page", () => {
  it("is in the header with how many wait there, and without a number when none does", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("a", { session_id: "sa" }), term("b", { session_id: "sb" }), term("c", { session_id: "sc" })],
    };
    m.live = { rows: ["sa", "sb", "sc"].map((sid) => liveRow(sid, { state: "waiting", since_unix: 500 })), loading: false };
    mount();
    const door = screen.getByTestId("hub-review");
    expect(door.closest(".kb-hub__head")).not.toBeNull();
    expect(door.getAttribute("href")).toBe("/terminals/_review");
    expect(door.textContent).toBe("To review");
    act(() => {
      writeMark("sa", { at: 400_000, turn: null });
      writeMark("sb", { at: 400_000, turn: null });
      writeMark("sc", { at: 600_000, turn: null });
    });
    expect(screen.getByRole("link", { name: "To review 2" })).toBe(door);
  });

  it("is there with no terminal at all", () => {
    mount();
    expect(screen.getByTestId("hub-review").textContent).toBe("To review");
  });
});

describe("the door to the page that compares answers", () => {
  const terms = (...ids: string[]): void => {
    m.terms = { isLoading: false, isError: false, terms: ids.map((id) => term(id)) };
  };

  it("is there for the last question sent to several, and goes with its terminals", () => {
    terms("a", "b", "c");
    const first = mountWithUnmount();
    expect(screen.queryByTestId("hub-compare")).toBeNull();
    act(() => noteQuestion({ text: "which one?", at: 1, asked: ["a", "b"], columns: ["a", "b"] }));
    const door = screen.getByRole("link", { name: "Compare" });
    expect(door.getAttribute("href")).toBe("/terminals/_compare?t=a,b");
    first.unmount();
    terms("a", "c");
    mount();
    expect(screen.queryByTestId("hub-compare")).toBeNull();
    expect(lastQuestion()).toBeNull();
  });
});

describe("TITLEHUB: Upload entry in the header", () => {
  it("sits in the header after the limit note and before New session", () => {
    mount();
    const head = document.querySelector(".kb-hub__head") as HTMLElement;
    const entry = within(head).getByTestId("upload-entry");
    expect(entry.className).toContain("kb-sendfile-entry--compact");
    expect(within(entry).queryByText(/Any file, kept in kb/)).toBeNull();
    const kids = Array.from(head.children);
    const at = (el: Element) => kids.findIndex((k) => k === el || k.contains(el));
    expect(at(entry)).toBeLessThan(at(screen.getByTestId("hub-new")));
    expect(at(entry)).toBe(at(screen.getByTestId("hub-new")) - 1);
    const limit = head.querySelector('[data-testid="hub-limit"]');
    if (limit) expect(at(limit)).toBeLessThan(at(entry));
  });

  it("is absent when the tier is not admitted", () => {
    m.identity = { terminal_admitted: false };
    mount();
    expect(screen.queryByTestId("upload-entry")).toBeNull();
  });

  it("choosing a file hands it off and opens /send-file", async () => {
    mount();
    const f = new File(["hello"], "notes.txt", { type: "text/plain" });
    fireEvent.change(screen.getByTestId("upload-entry-input"), { target: { files: [f] } });
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/send-file"));
    expect(peekHandoff().map((x) => x.name)).toEqual(["notes.txt"]);
  });
});

describe("HUBEND: End all live follows the filter", () => {
  it("with ?harness=omp the confirm counts only omp live rows and only they are killed", async () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [
        term("o1", { harness: "omp" }),
        term("o2", { harness: "omp" }),
        term("c1", { harness: "claude" }),
        term("od", { harness: "omp", pane_dead: true }),
      ],
    };
    confirmMock.mockResolvedValue(true);
    mount("/terminals?harness=omp");
    fireEvent.click(screen.getByTestId("hub-end-all"));
    await waitFor(() => expect(posts().filter((c) => c.url.endsWith("/kill"))).toHaveLength(2));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({
      title: "End 2 terminals",
      expectedToken: "END",
    });
    expect(posts().map((c) => c.url).sort()).toEqual(["/api/terms/o1/kill", "/api/terms/o2/kill"]);
  });
});

describe("ELSEWHERE: what runs in no terminal, the boards and Dispatch", () => {
  const out = (sid: string, o: Partial<LiveStatusRow> = {}) => liveRow(sid, { place: "outside", name: sid, ...o });
  const group = () => screen.queryByTestId("hub-elsewhere") as HTMLDetailsElement | null;
  const sessions = () => screen.queryAllByTestId("elsewhere-row").map((r) => r.getAttribute("data-session"));
  const two = () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("a", { cwd: "/w/alpha", session_id: "s-a" }), term("b", { cwd: "/w/beta", harness: "omp" })],
    };
  };
  /** The answers of the boards and of Dispatch, over the suite's own stub. */
  const serve = (slates: unknown[], acts: unknown[] | null) => {
    const rest = globalThis.fetch;
    vi.stubGlobal("fetch", async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const ok = (b: unknown) => new Response(JSON.stringify(b), { status: 200, headers: { "Content-Type": "application/json" } });
      if (url.includes("/api/slates")) return ok(slates);
      if (url.includes("/api/dispatch")) {
        if (acts === null) return new Response(null, { status: 404 });
        return ok({ items: url.includes("pending-operator") ? acts : [], next_cursor: null });
      }
      return rest(input, init);
    });
  };
  const slate = (slug: string, o: Record<string, unknown> = {}) => ({ slug, closed: false, topics: [], counts: {}, ...o });

  it("stands after the projects, is in no tally, and a session of a terminal is not repeated", () => {
    two();
    m.live.rows = [out("s-a"), out("s-x"), out("s-h", { place: "inside" })];
    mount();
    expect(sessions()).toEqual(["s-x", "s-h"]);
    const groups = screen.getByTestId("hub-groups");
    expect(groups.compareDocumentPosition(group()!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(groups.contains(group())).toBe(false);
    // Two terminals, three sessions: the tally counts terminals.
    expect(screen.getByTestId("hub-tally").textContent).not.toContain("3");
    expect(within(group()!).getByText("s-x")).toBeTruthy();
    expect(screen.getByTestId("hub-helpers").textContent).toContain("1 helper inside your terminals");
  });

  it("the filters apply, and its questions count with the terminals' own", () => {
    two();
    m.live.rows = [
      out("s-1", { project: "alpha" }),
      out("s-2", { project: "beta", harness: "omp", blocked: true }),
      out("s-3", { project: "beta", blocked: true, place: "inside" }),
    ];
    mount();
    expect(screen.getByTestId("hub-needs-filter").getAttribute("aria-label")).toBe("Needs you, 2");
    expect(group()!.open).toBe(true);
    cleanup();
    mount("/terminals?project=alpha");
    expect(sessions()).toEqual(["s-1"]);
    cleanup();
    mount("/terminals?harness=omp");
    expect(sessions()).toEqual(["s-2"]);
    cleanup();
    mount("/terminals?needs=1");
    // No terminal asks, so the list says that none matches, and what does ask is still under it.
    expect(screen.getByTestId("hub-no-match")).toBeTruthy();
    expect(sessions()).toEqual(["s-2", "s-3"]);
  });

  it("with no terminal it is under the empty card, those of the window's project only", () => {
    m.live.rows = [out("s-1", { project: "alpha" })];
    mount("/terminals?needs=1");
    expect(screen.getByTestId("hub-empty")).toBeTruthy();
    expect(sessions()).toEqual(["s-1"]);
    cleanup();
    mount("/terminals?project=alpha");
    expect(screen.getByTestId("hub-scope-empty")).toBeTruthy();
    expect(sessions()).toEqual(["s-1"]);
    cleanup();
    mount("/terminals?project=beta");
    expect(screen.getByTestId("hub-scope-empty")).toBeTruthy();
    expect(sessions()).toEqual([]);
  });

  it("is not shown before the terminals are known", () => {
    m.terms = { terms: [], isLoading: true, isError: false };
    m.live.rows = [out("s-1")];
    mount();
    expect(sessions()).toEqual([]);
  });

  it("what was opened stays open when a filter hides every terminal", () => {
    two();
    m.live.rows = [out("s-1", { project: "alpha" })];
    mount();
    fireEvent.click(group()!.querySelector("summary")!);
    expect(group()!.open).toBe(true);
    fireEvent.click(screen.getByTestId("hub-needs-filter"));
    expect(screen.getByTestId("hub-no-match")).toBeTruthy();
    expect(group()).toBeNull();
    fireEvent.click(screen.getByTestId("hub-needs-filter"));
    expect(group()!.open).toBe(true);
  });

  it("End all and Send to several do not reach it", async () => {
    two();
    m.live.rows = [out("s-x"), out("s-h", { place: "inside" })];
    confirmMock.mockClear();
    confirmMock.mockResolvedValueOnce(true);
    mount();
    fireEvent.click(screen.getByTestId("many-open"));
    for (const item of screen.getAllByTestId("elsewhere-item")) expect(item.querySelector("input")).toBeNull();
    fireEvent.click(screen.getByTestId("hub-end-all"));
    await waitFor(() => expect(posts().filter((c) => c.url.endsWith("/kill"))).toHaveLength(2));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "End 2 terminals" });
    expect(posts().every((c) => !c.url.includes("s-x") && !c.url.includes("s-h"))).toBe(true);
    __resetMany();
  });

  it("the questions of the boards are one quiet link, and none is said while there is none", async () => {
    serve([slate("alpha", { ask_for_you: 2 }), slate("beta", { ask_for_you: 1 }), slate("old", { closed: true, ask_for_you: 9 })], null);
    mount();
    expect(screen.queryByTestId("hub-asks")).toBeNull();
    const link = await screen.findByTestId("hub-questions");
    expect(link.textContent).toBe("3 questions for you");
    expect(link.getAttribute("href")).toBe("/slates");
    expect(screen.queryByTestId("hub-to-decide")).toBeNull();
    cleanup();
    serve([slate("alpha", { ask_for_you: 0 })], []);
    mount();
    await screen.findByTestId("hub-more");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("hub-asks")).toBeNull();
  });

  it("Dispatch says a number only while a decision waits, in the same line", async () => {
    const act = {
      seq: 1, id: "d-1", at: NOW - 10, kind: "send", actor: { label: "claimed", kind: "session", id: "s", harness: "claude", strength: "claimed" },
      parent: null, depth: 0, root: "d-1", consent: "operator", state: "pending-operator", unconfirmed: false, text: "", expires_at: NOW + 200,
    };
    serve([slate("alpha", { ask_for_you: 1 })], [act]);
    mount();
    const link = await screen.findByTestId("hub-to-decide");
    expect(link.textContent).toBe("1 to decide");
    expect(link.getAttribute("href")).toBe("/dispatch?pending=1");
    expect(link.parentElement).toBe((await screen.findByTestId("hub-questions")).parentElement);
  });

  it("a project's Board link is there only when it is certain which board that is", async () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [
        term("a", { cwd: "/w/alpha", project: "alpha" }),
        term("b", { cwd: "/w/beta" }),
        term("c", { cwd: "/w/gamma", project: "gamma" }),
      ],
    };
    serve([slate("alpha", { ask_for_you: 2 }), slate("beta")], null);
    mount();
    const board = await screen.findByTestId("hub-board");
    expect(groupOf("alpha").contains(board)).toBe(true);
    expect(board.getAttribute("href")).toBe("/slates/alpha");
    expect(board.getAttribute("aria-label")).toBe("Board, alpha, 2 questions for you");
    expect(within(groupOf("beta")).queryByTestId("hub-board")).toBeNull();
    expect(within(groupOf("gamma")).queryByTestId("hub-board")).toBeNull();
  });

  it("the small menu has the boards, and Dispatch only when it is on", async () => {
    serve([], []);
    mount();
    fireEvent.click(screen.getByTestId("hub-more"));
    expect(await screen.findByTestId("hub-dispatch")).toBeTruthy();
    fireEvent.click(screen.getByTestId("hub-dispatch"));
    cleanup();
    serve([], null);
    mount();
    fireEvent.click(screen.getByTestId("hub-more"));
    expect(screen.getByTestId("hub-boards").textContent).toBe("Boards");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("hub-dispatch")).toBeNull();
  });

  it("KEYJUMP: the key of the list of terminals opens it here too", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a"), term("b")] };
    mount();
    fireEvent.keyDown(document.body, { key: "j", code: "KeyJ", altKey: true });
    expect(screen.getAllByTestId("kb-term-switcher-row")).toHaveLength(2);
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    expect(screen.getByTestId("where").textContent).toMatch(/^\/terminals\/[ab]$/);
  });

  it("the header has no door to the Day page", () => {
    mount();
    expect(screen.queryByRole("link", { name: "Day" })).toBeNull();
  });
});

describe("a window of one project or group", () => {
  const G = "g_0123456789ab";
  const inG = { group: G, group_name: "Fonts" };
  const two = (o: Partial<TermRow>[] = []) => {
    m.terms = { isLoading: false, isError: false, terms: [term("a", { cwd: "/w/alpha", ...o[0] }), term("b", { cwd: "/w/beta", blocked: true, ...o[1] }), term("c", { cwd: "/w/alpha", ...o[2] })] };
  };
  const group = (o: object = {}) => ({ rev: 1, groups: [{ id: G, name: "Fonts", created_unix: 1, used_unix: 1, kept: true, heading: true, ...o }] });
  const at = (search: string, state: unknown) => ({ pathname: "/terminals", search, state });
  const where = () => screen.getByTestId("where").textContent;
  const empty = () => screen.getByTestId("hub-scope-empty");

  it("the list, the tally and the number on Needs you are of that one; the filters keep it", () => {
    two();
    mount("/terminals?project=alpha");
    expect(ids().sort()).toEqual(["a", "c"]);
    expect(screen.getByTestId("hub-needs-filter").getAttribute("aria-label")).toBe("Needs you, 0");
    fireEvent.click(screen.getByTestId("hub-needs-filter"));
    expect(where()).toBe("/terminals?project=alpha&needs=1");
    expect(screen.getAllByTestId("hub-chip").find((c) => c.textContent === "claude")!.getAttribute("href")).toBe("/terminals?project=alpha&harness=claude&needs=1");
  });

  it("one button says what the window is about and changes it; no project is a chip here", () => {
    two();
    mount("/terminals?project=alpha&harness=claude");
    const button = screen.getByTestId("scope-choice");
    expect(button.textContent).toBe("alpha");
    expect(screen.getAllByTestId("hub-chip").map((c) => c.textContent)).toEqual(["claude"]);
    expect(scopeItem("alpha").getAttribute("aria-current")).toBe("true");
    fireEvent.click(scopeItem("beta"));
    // The filters inside it stay, and the page stays a list.
    expect(where()).toBe("/terminals?project=beta&harness=claude");
    expect(screen.getByTestId("scope-choice")).toBe(button);
    expect(button.textContent).toBe("beta");
  });

  it("says who waits elsewhere, and shows them in the list of terminals", () => {
    two();
    mount();
    expect(screen.queryByTestId("elsewhere-line")).toBeNull();
    cleanup();
    mount("/terminals?project=alpha");
    fireEvent.click(screen.getByTestId("elsewhere-line"));
    expect(screen.getAllByTestId("kb-term-switcher-row").map((r) => r.dataset.term)).toEqual(["b"]);
    expect(where()).toBe("/terminals?project=alpha");
    cleanup();
    // Also where the window has no terminal of its own, and not in the window of the one that waits.
    mount("/terminals?project=gamma");
    expect(screen.getByTestId("elsewhere-line").getAttribute("aria-label")).toBe("Elsewhere: 1 needs you");
    cleanup();
    mount("/terminals?project=beta");
    expect(screen.queryByTestId("elsewhere-line")).toBeNull();
  });

  it("on a phone a group in the address is one pressed chip and one block, with no button and no line", () => {
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: q.includes("max-width"), media: q, addEventListener() {}, removeEventListener() {} }));
    groupsAre = group();
    two([inG, {}, inG]);
    mount(`/terminals?group=${G}`);
    expect(ids().sort()).toEqual(["a", "c"]);
    expect(screen.queryByTestId("scope-choice")).toBeNull();
    expect(screen.queryByTestId("elsewhere-line")).toBeNull();
    const on = screen.getAllByTestId("hub-chip").filter((c) => c.getAttribute("aria-current") === "true");
    expect(on.map((c) => [c.textContent, c.getAttribute("href")])).toEqual([["Fonts", "/terminals"]]);
  });

  it("another choice draws every row anew: their links carry the new one", () => {
    // As the app does it, before anything that makes a link.
    two();
    function Keep() {
      const l = useLocation();
      keepScope(l.pathname, l.search);
      return null;
    }
    const qc = new QueryClient();
    seedStarts(qc);
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <Keep />
          <TerminalsPageRoute />
          <Where />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const hrefs = () => screen.getAllByTestId("hub-row").map((r) => r.getAttribute("href"));
    expect(hrefs()).toContain("/terminals/a");
    fireEvent.click(scopeItem("alpha"));
    expect(hrefs().sort()).toEqual(["/terminals/a?project=alpha", "/terminals/c?project=alpha"]);
  });

  describe("without a terminal", () => {
    it("a project: it says so, starts one, or shows everything", () => {
      two();
      mount("/terminals?project=gamma");
      expect(within(empty()).getByRole("heading").textContent).toBe("No terminals in gamma.");
      fireEvent.click(within(empty()).getByRole("button", { name: "New session" }));
      expect(screen.getByTestId("launch-modal")).toBeTruthy();
      fireEvent.click(screen.getByTestId("launch-close"));
      fireEvent.click(within(empty()).getByRole("button", { name: "Show everything" }));
      expect(where()).toBe("/terminals");
      expect(ids()).toHaveLength(3);
    });

    it("also when there is none at all", () => {
      mount("/terminals?project=gamma");
      expect(within(empty()).getByRole("heading").textContent).toBe("No terminals in gamma.");
    });

    it("a group that is there: by its name", () => {
      groupsAre = group();
      two();
      mount(`/terminals?group=${G}`);
      expect(within(empty()).getByRole("heading").textContent).toBe("No terminals in Fonts.");
    });

    it("a closed group: it can be opened again", async () => {
      groupsAre = group({ closed_unix: 5 });
      two();
      mount(`/terminals?group=${G}`);
      expect(within(empty()).getByRole("heading").textContent).toBe("The group Fonts is closed.");
      expect(within(empty()).queryByRole("button", { name: "New session" })).toBeNull();
      fireEvent.click(within(empty()).getByRole("button", { name: "Open it again" }));
      await waitFor(() => expect(calls.find((c) => c.method === "PATCH")).toMatchObject({ url: `/api/groups/${G}`, body: { open: true } }));
    });

    it.each([
      ["an unknown group", { rev: 1, groups: [] }],
      ["a daemon without groups", null],
    ])("%s is not here, and the choice stays until he changes it", (_what, answer) => {
      groupsAre = answer;
      two();
      mount(`/terminals?group=${G}`);
      expect(within(empty()).getByRole("heading").textContent).toBe("This group is not here.");
      expect(where()).toBe(`/terminals?group=${G}`);
      fireEvent.click(within(empty()).getByRole("button", { name: "Show everything" }));
      expect(where()).toBe("/terminals");
    });

    it("says nothing before the groups are read", () => {
      two();
      mount(`/terminals?group=${G}`);
      expect(screen.queryByTestId("hub-scope-empty")).toBeNull();
      expect(screen.getByText("Loading terminals")).toBeTruthy();
    });
  });

  describe("its last terminal", () => {
    it("opens for the bookmark of a tab that shows this choice for the first time, in the place of the list", async () => {
      two();
      noteLast("project:alpha", "a");
      mount("/terminals?project=alpha");
      await waitFor(() => expect(where()).toBe("/terminals/a?project=alpha"));
    });

    it("not a second time: a reload, Close and All terminals show the list", () => {
      two();
      noteLast("project:alpha", "a");
      noteSeen("project:alpha");
      mount("/terminals?project=alpha");
      expect(where()).toBe("/terminals?project=alpha");
      expect(ids()).toHaveLength(2);
    });

    it("opens when the way here asks for it, once", async () => {
      two();
      noteLast("project:alpha", "c");
      noteSeen("project:alpha");
      mount(at("?project=alpha", OPEN_LAST));
      await waitFor(() => expect(where()).toBe("/terminals/c?project=alpha"));
    });

    it("the wish is off the entry also when there is nothing to open", async () => {
      two();
      mount(at("?project=alpha", OPEN_LAST));
      await waitFor(() => expect(screen.getByTestId("where-state").textContent).toBe("null"));
      expect(where()).toBe("/terminals?project=alpha");
      expect(ids()).toHaveLength(2);
    });

    it.each([
      ["has ended", () => two([{ pane_dead: true }])],
      ["is in another project now", () => two([{ cwd: "/w/beta" }])],
      ["is gone", () => void (m.terms = { isLoading: false, isError: false, terms: [term("c")] })],
    ])("one that %s is not opened: the list", async (_what, set) => {
      set();
      noteLast("project:alpha", "a");
      mount("/terminals?project=alpha");
      await act(async () => {});
      expect(where()).toBe("/terminals?project=alpha");
      expect(screen.getByTestId("hub-groups")).toBeTruthy();
    });

    it("the launcher of a first visit stays open", async () => {
      two();
      noteLast("project:alpha", "a");
      mount("/terminals?project=alpha&launch=1");
      await waitFor(() => expect(where()).toBe("/terminals?project=alpha"));
      await act(async () => {});
      expect(where()).toBe("/terminals?project=alpha");
      expect(screen.getByTestId("launch-modal")).toBeTruthy();
    });

    it("a filter in the address, a choice made on the page and a window of everything show the list", async () => {
      two();
      noteLast("project:alpha", "a");
      mount("/terminals?project=alpha&harness=claude");
      await act(async () => {});
      expect(where()).toBe("/terminals?project=alpha&harness=claude");
      cleanup();
      resetVisitsForTest();
      noteLast("project:alpha", "a");
      mount();
      fireEvent.click(scopeItem("alpha"));
      await act(async () => {});
      expect(where()).toBe("/terminals?project=alpha");
      expect(ids()).toHaveLength(2);
    });

    it("on a phone never", async () => {
      vi.stubGlobal("matchMedia", (q: string) => ({ matches: q.includes("max-width"), media: q, addEventListener() {}, removeEventListener() {} }));
      two();
      noteLast("project:alpha", "a");
      mount("/terminals?project=alpha");
      await act(async () => {});
      expect(where()).toBe("/terminals?project=alpha");
      // There a project is one filter among the others.
      fireEvent.click(screen.getByTestId("hub-needs-filter"));
      fireEvent.click(within(screen.getByTestId("hub-no-match")).getByText("Clear filters"));
      expect(where()).toBe("/terminals");
    });
  });
});

describe("after a restart of the machine", () => {
  beforeEach(resetRestartBox);
  afterEach(() => setRestartRev(undefined));
  const rows = (): (string | null)[] => screen.queryAllByTestId("hub-item").map((r) => r.getAttribute("data-term"));

  it("what is named by the round stands in the box, also when it is back, and nowhere else", async () => {
    m.terms = { terms: [term("x"), mkClosed("a"), term("b")], isLoading: false, isError: false };
    const round = mkRound([mkAt("a"), mkAt("b", { step: "open" })]);
    setRestartRev(1);
    const qc = new QueryClient();
    qc.setQueryData(RESTART_KEY, mkSaid(round));
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals?harness=omp"]}>
          <TerminalsPageRoute />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    // A filter of the page hides nothing of it: it is about the whole machine.
    expect(within(await screen.findByTestId("restart-box")).getAllByTestId("rrow")).toHaveLength(2);
    cleanup();
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <TerminalsPageRoute />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await screen.findByTestId("restart-box");
    expect(rows()).toEqual(["x"]);
  });

  it("put away, each stays closed in its project; with an older daemon there is the box there was", async () => {
    m.terms = { terms: [term("x"), mkClosed("a")], isLoading: false, isError: false };
    setRestartRev(null);
    mount();
    await act(async () => {});
    expect(screen.queryByTestId("restart-box")).toBeNull();
    expect(screen.queryByTestId("hub-restarted")).toBeNull();
    expect(rows().sort()).toEqual(["a", "x"]);
    // It can still be resumed, so it is not swept up with what ended.
    expect(screen.queryByTestId("hub-clear-ended")).toBeNull();
    cleanup();
    setRestartRev(undefined);
    mount();
    expect(screen.getByTestId("hub-restarted")).toBeTruthy();
  });
});
