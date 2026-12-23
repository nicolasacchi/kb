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
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));

import TerminalsPageRoute from "./terminalsPage";
import { toast } from "../lib/toast";
import { resetAttentionForTest, setAttentionCount } from "../hooks/useDocumentTitle";
import { peekHandoff, clearHandoff } from "../terminal/sendfile/handoff";
import { loadPrefs, prunePrefs, setLabel } from "../terminal/hub/termPrefs";
import { __resetMarks, setMarks } from "../terminal/notify/attention";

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

function mount(url = "/terminals") {
  const qc = new QueryClient();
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
});
afterEach(() => {
  cleanup();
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
    expect(screen.getByText("Terminals are not enabled")).toBeTruthy();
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

  it("orders needs-you (oldest block first), working, idle, then ended inside the collapsed group", () => {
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
    const live = screen.getByTestId("hub-live");
    expect(within(live).queryByText("ended")).toBeNull();
    const ended = screen.getByTestId("hub-ended") as HTMLDetailsElement;
    expect(ended.open).toBe(false);
    expect(within(ended).getAllByTestId("hub-row").map((r) => r.getAttribute("data-term"))).toEqual(["dead"]);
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
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
    expect(ids()).toEqual(["a", "b"]);
  });

  it("filter chips are links that carry the filter in the URL", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a", { cwd: "/w/alpha" })] };
    mount();
    const chips = screen.getAllByTestId("hub-chip");
    const hrefs = chips.map((c) => c.getAttribute("href"));
    expect(hrefs).toContain("/terminals?project=alpha");
    expect(hrefs).toContain("/terminals?harness=claude");
  });

  describe("DK-HUB desktop rows and header", () => {
    it("a row leads with a StateMark, has no tier pill, and its accessible name starts with the state", () => {
      m.terms = {
        isLoading: false,
        isError: false,
        terms: [term("a", { blocked: true }), term("b"), term("c", { pane_dead: true })],
      };
      mount();
      for (const r of screen.getAllByTestId("hub-row")) {
        expect(r.querySelector(".kb-hub__tier")).toBeNull();
        expect(r.querySelector(".kb-hub__lead .kb-statemark")).not.toBeNull();
        expect(r.getAttribute("aria-label")).toMatch(new RegExp(`^${r.getAttribute("data-tier") === "needs" ? "needs you" : r.getAttribute("data-tier")}, `));
      }
      const needs = screen.getAllByTestId("hub-row")[0];
      expect(needs.querySelector(".kb-hub__state")?.textContent).toBe("needs you");
      // A word only for needs and ended: an idle row has none.
      const idle = screen.getAllByTestId("hub-row").find((r) => r.getAttribute("data-tier") === "idle")!;
      expect(idle.querySelector(".kb-hub__state")).toBeNull();
    });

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

    it("nine projects: six chips inline and a +3 menu whose items navigate", () => {
      m.terms = { isLoading: false, isError: false, terms: nine() };
      mount();
      const projects = screen
        .getAllByTestId("hub-chip")
        .filter((c) => (c.getAttribute("href") ?? "").includes("project="));
      expect(projects).toHaveLength(6);
      const more = screen.getByTestId("hub-chip-more");
      expect(more.textContent).toBe("+3");
      fireEvent.click(more);
      const items = screen.getAllByRole("menuitem");
      expect(items.map((i) => i.textContent)).toEqual(["proj-g", "proj-h", "proj-i"]);
      fireEvent.click(items[1]);
      expect(screen.getByTestId("where").textContent).toBe("/terminals?project=proj-h");
    });

    it("the active project is never hidden behind the +N menu", () => {
      m.terms = { isLoading: false, isError: false, terms: nine() };
      mount("/terminals?project=proj-i");
      const hrefs = screen.getAllByTestId("hub-chip").map((c) => c.getAttribute("href"));
      expect(hrefs.some((h) => h?.includes("project=proj-i"))).toBe(true);
      const on = screen.getAllByTestId("hub-chip").find((c) => c.getAttribute("aria-current") === "true");
      expect(on?.textContent).toBe("proj-i");
    });

    it("six projects or fewer: no +N menu", () => {
      m.terms = { isLoading: false, isError: false, terms: nine().slice(0, 6) };
      mount();
      expect(screen.queryByTestId("hub-chip-more")).toBeNull();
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

    it("Clear ended is a Trash icon button named Clear ended, same id", () => {
      m.terms = withEnded();
      mount();
      const clear = screen.getByTestId("hub-clear-ended");
      expect(clear.getAttribute("aria-label")).toBe("Clear ended");
      expect(clear.getAttribute("title")).toBe("Clear ended");
      expect(clear.textContent).toBe("");
      expect(clear.querySelector("svg")).not.toBeNull();
    });
  });

  it("live-status loading or empty never blocks the list; a bound live row adds its title and last line", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("a", { session_id: "s1" }), term("b")],
    };
    m.live = { rows: [], loading: true };
    mount();
    expect(ids()).toEqual(["a", "b"]);
    cleanup();
    m.live = { rows: [liveRow("s1", { title: "Fix the thing", last_line: "running tests" })], loading: false };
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

  it("the Ended group is collapsed by default and holds dead and stale rows only", () => {
    m.terms = endedFixture();
    mount();
    const ended = screen.getByTestId("hub-ended") as HTMLDetailsElement;
    expect(ended.open).toBe(false);
    expect(within(ended).getAllByTestId("hub-row").map((r) => r.getAttribute("data-term"))).toEqual([
      "gone1",
      "dead1",
      "dead2",
    ]);
    expect(within(screen.getByTestId("hub-live")).getAllByTestId("hub-row")).toHaveLength(1);
    expect(ended.querySelector("summary")?.textContent).toContain("Ended (3)");
  });

  it("Clear ended is not nested inside the summary and does not toggle the group", async () => {
    m.terms = endedFixture();
    confirmMock.mockResolvedValue(false);
    mount();
    const ended = screen.getByTestId("hub-ended") as HTMLDetailsElement;
    const summary = ended.querySelector("summary") as HTMLElement;
    const clear = screen.getByTestId("hub-clear-ended");
    expect(summary.querySelector("button")).toBeNull();
    expect(clear.closest("summary")).toBeNull();
    expect(ended.contains(clear)).toBe(false);
    expect(summary.textContent).toContain("Ended (3)");
    expect(summary.textContent).not.toContain("Clear ended");
    fireEvent.click(clear);
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(ended.open).toBe(false);
    // The summary toggles the group (jsdom does not run the default action) and never asks.
    ended.open = true;
    fireEvent.click(summary);
    expect(confirmMock).toHaveBeenCalledTimes(1);
  });

  it("Ended rows and the group's open state persist after a refetch", () => {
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
    const ended = () => screen.getByTestId("hub-ended") as HTMLDetailsElement;
    ended().open = true;
    expect(within(ended()).getAllByTestId("hub-row")).toHaveLength(3);
    // Same ids, new array identity (what a refetch hands the page).
    m.terms = endedFixture();
    rerender(tree());
    expect(ended().open).toBe(true);
    expect(within(ended()).getAllByTestId("hub-row").map((r) => r.getAttribute("data-term"))).toEqual([
      "gone1",
      "dead1",
      "dead2",
    ]);
  });

  it("Clear ended asks ONCE, then kills exactly the ended ids and never the live one", async () => {
    m.terms = endedFixture();
    confirmMock.mockResolvedValue(true);
    const ok = vi.spyOn(toast, "ok");
    mount();
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(kills()).toHaveLength(3));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Remove 3 ended terminals" });
    // BPH-A4: the stale row is removed reap-only; a pane-dead row keeps the plain kill.
    expect(kills().sort()).toEqual([
      "/api/terms/dead1/kill",
      "/api/terms/dead2/kill",
      "/api/terms/gone1/kill?only=stale",
    ]);
    await waitFor(() => expect(ok).toHaveBeenCalledWith("Removed 3 of 3"));
    // the click on the button did not toggle the group
    expect((screen.getByTestId("hub-ended") as HTMLDetailsElement).open).toBe(false);
  });

  it("Clear ended continues past a failure and names it", async () => {
    m.terms = endedFixture();
    confirmMock.mockResolvedValue(true);
    killFail.add("/api/terms/dead1/kill");
    const err = vi.spyOn(toast, "err");
    mount();
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(kills()).toHaveLength(3));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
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

  it("a storage event from another tab re-reads the prefs", () => {
    m.terms = {
      isLoading: false,
      isError: false,
      terms: [term("old", { started_unix: 100 }), term("new", { started_unix: 200 })],
    };
    mount();
    setLabel("old", "from tab two");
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
    await waitFor(() => expect(qc.isFetching()).toBe(0));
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
