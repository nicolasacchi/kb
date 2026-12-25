// @vitest-environment jsdom
//
// The desktop worklog as a list to work in: one Tab stop with arrows inside, rows that tell themselves apart, a
// details column that closes and gives the keyboard back, and honest answers when there is nothing to show.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import SessionsRoute from "./sessions";
import type { SessionDetail, SessionRow } from "../api/sessions";

vi.mock("../api/sse", () => ({ sse: { subscribeEvent: () => () => {}, onResync: () => () => {} } }));
vi.mock("../hooks/useArtifactHost", async (orig) => {
  const real = await orig<typeof import("../hooks/useArtifactHost")>();
  return { ...real, useIdentity: () => ({ terminal_admitted: false }) as never };
});

function row(id: string, over: Partial<SessionRow> = {}): SessionRow {
  return {
    id,
    kb: "kb",
    artifact_id: `art-${id}`,
    session_id: id,
    started_at: 1_700_000_000,
    ended_at: 1_700_003_600,
    duration_ms: 3_600_000,
    message_count: 12,
    memory_count: 0,
    commit_count: 0,
    error_count: 0,
    source_relative: "x.html",
    display_name: `Session ${id}`,
    folder: "widget",
    harness: "claude",
    child_count: 0,
    files_read_count: 0,
    files_edited_count: 0,
    tool_calls: 0,
    token_total: 0,
    subagent_count: 0,
    resume: `claude -r ${id}`,
    ...over,
  } as unknown as SessionRow;
}

const m = vi.hoisted(() => ({
  rows: [] as SessionRow[],
  error: null as string | null,
  detail: null as SessionDetail | null,
  refresh: vi.fn(),
}));

vi.mock("../hooks/useSessions", () => ({
  useSessions: () => ({
    rows: m.rows,
    loading: false,
    loadingMore: false,
    fetching: false,
    error: m.error,
    refresh: m.refresh,
    loadMore: () => {},
    hasMore: false,
  }),
  useSessionPresence: () => ({ presenceSet: new Set<string>(), enabled: false }),
  useSessionDetail: (sid: string | null) => ({
    detail: m.detail?.session_id === sid ? m.detail : null,
    memories: [],
    recalls: [],
    touches: null,
    readings: [],
    files: [],
    decisions: [],
    commits: [],
    research: [],
    comments: { artifacts: [], total: 0, raised: [] },
    loading: false,
  }),
  useSessionFolders: () => [],
  useSessionProjects: () => ({ projects: [], loading: false }),
  useSessionRecollect: () => ({ hits: [], loading: false }),
  useSessionThreads: () => ({ threads: [], loading: false }),
  useSessionWork: () => ({
    work: { schema: "kb-session-work/1", since: 0, scan_capped: false, truncated: false, groups: [], skipped: [] },
    loading: false,
  }),
}));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [] }) }));

beforeEach(() => {
  localStorage.clear();
  m.rows = [row("a"), row("b"), row("c")];
  m.error = null;
  m.detail = null;
  m.refresh.mockClear();
  vi.stubGlobal("fetch", vi.fn(async () => new Response("[]", { status: 200, headers: { "Content-Type": "application/json" } })));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function Loc() {
  const l = useLocation();
  return <output data-testid="loc">{l.pathname + l.search}</output>;
}

function mount(url = "/sessions") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[url]}>
        <Loc />
        <Routes>
          <Route path="/sessions" element={<SessionsRoute />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const loc = () => screen.getByTestId("loc").textContent;
const buttons = () => screen.getAllByTestId("session-row").map((li) => li.querySelector<HTMLElement>(".kb-ses__row-btn")!);
const stops = () => buttons().map((b) => b.tabIndex);

describe("/sessions as a list (desktop)", () => {
  it("is one Tab stop; the arrows, Home and End move inside it and the stop follows", () => {
    mount();
    expect(stops()).toEqual([0, -1, -1]);
    buttons()[0].focus();
    fireEvent.keyDown(buttons()[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(buttons()[1]);
    expect(stops()).toEqual([-1, 0, -1]);
    fireEvent.keyDown(buttons()[1], { key: "End" });
    expect(document.activeElement).toBe(buttons()[2]);
    fireEvent.keyDown(buttons()[2], { key: "Home" });
    expect(document.activeElement).toBe(buttons()[0]);
    // A chord is the browser's.
    fireEvent.keyDown(buttons()[0], { key: "ArrowDown", altKey: true });
    expect(document.activeElement).toBe(buttons()[0]);
  });

  it("the selected row is the Tab stop when the list was not used yet", () => {
    mount("/sessions?focus=b");
    expect(stops()).toEqual([-1, 0, -1]);
  });

  it("sessions that start with the same words say first what is their own", () => {
    const name = "You are a builder for a larger piece of work; the orchestrator is another session";
    m.rows = [row("a", { display_name: name, folder: "alpha" }), row("b", { display_name: name, folder: "beta" }), row("c")];
    mount();
    expect(screen.getAllByTestId("session-row-hint").map((h) => h.textContent)).toEqual(["alpha", "beta"]);
  });

  it("Escape and the close button close the details and give the keyboard its row back", async () => {
    mount("/sessions?focus=b");
    expect(screen.getByTestId("sessions-view").getAttribute("data-rail")).toBe("open");
    fireEvent.keyDown(screen.getByTestId("session-open-page"), { key: "Escape" });
    await waitFor(() => expect(loc()).toBe("/sessions"));
    expect(document.activeElement).toBe(buttons()[1]);
    expect(screen.getByTestId("sessions-view").getAttribute("data-rail")).toBe("empty");

    fireEvent.click(buttons()[2]);
    fireEvent.click(await screen.findByTestId("session-rail-close"));
    await waitFor(() => expect(loc()).toBe("/sessions"));
    expect(document.activeElement).toBe(buttons()[2]);
  });

  it("Escape in the search field is the field's", () => {
    mount("/sessions?focus=b");
    fireEvent.keyDown(screen.getByTestId("sessions-search"), { key: "Escape" });
    expect(loc()).toBe("/sessions?focus=b");
  });

  it("a link to a session the list has not loaded still opens its details", () => {
    m.detail = row("old", { display_name: "An older session" }) as unknown as SessionDetail;
    mount("/sessions?focus=old");
    expect(screen.getByRole("heading", { level: 2, name: "An older session" })).toBeTruthy();
    expect(screen.queryByText("No session selected")).toBeNull();
  });

  it("a session with no capture says so and offers its page", () => {
    mount("/sessions?focus=unknown");
    expect(screen.getByText("No details for this session")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Open its page" }).getAttribute("href")).toBe("/sessions/unknown");
  });

  it("names in one line what the session has none of", () => {
    mount("/sessions?focus=a");
    expect(screen.getByTestId("session-nothing-recorded").textContent).toContain("memories produced");
    expect(screen.queryByText("Memories produced")).toBeNull();
  });
});

describe("/sessions with nothing to show", () => {
  beforeEach(() => {
    m.rows = [];
  });

  it("a search or filter that leaves nothing says so and can be cleared", async () => {
    mount("/sessions?q=nothing&harness=omp");
    expect(screen.getByText("no sessions match")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Clear search and filters" }));
    await waitFor(() => expect(loc()).toBe("/sessions"));
    expect(screen.getByText("no sessions yet")).toBeTruthy();
  });

  it("a failed read offers another try and does not claim there are no sessions", () => {
    m.error = "Error: 500";
    mount();
    expect(screen.queryByText("no sessions yet")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(m.refresh).toHaveBeenCalledTimes(1);
  });

  it("a failed re-read keeps the rows and says they are old", () => {
    m.rows = [row("a")];
    m.error = "Error: 500";
    mount();
    expect(screen.getAllByTestId("session-row")).toHaveLength(1);
    expect(screen.getByRole("alert").textContent).toContain("could not be refreshed");
  });
});
