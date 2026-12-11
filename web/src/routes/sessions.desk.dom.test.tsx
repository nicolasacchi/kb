// @vitest-environment jsdom
//
// DK-SESS-A - the desktop /sessions chrome: ONE head row (tabs, project pill, Terminals icon), ONE view bar and ONE
// meta line (count, presence, funnel). Every `sessions-*` hook the e2e specs drive still resolves.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import SessionsRoute from "./sessions";
import type { SessionRow } from "../api/sessions";

vi.mock("../api/sse", () => ({ sse: { subscribeEvent: () => () => {}, onResync: () => () => {} } }));
vi.mock("../hooks/useArtifactHost", async (orig) => {
  const real = await orig<typeof import("../hooks/useArtifactHost")>();
  return { ...real, useIdentity: () => ({ terminal_admitted: true }) as never };
});

const SID = "abcdef0123456789";
const ROW = {
  id: "s",
  kb: "kb",
  artifact_id: "a",
  session_id: SID,
  started_at: 1_700_000_000,
  ended_at: 1_700_003_600,
  duration_ms: 3_600_000,
  message_count: 12,
  memory_count: 2,
  commit_count: 0,
  error_count: 0,
  source_relative: "x.html",
  display_name: "Build the widget",
  folder: "widget",
  harness: "claude",
  cwd: "/srv/w",
  child_count: 0,
  files_read_count: 0,
  files_edited_count: 0,
  tool_calls: 0,
  token_total: 0,
  subagent_count: 0,
  resume: `claude -r ${SID}`,
} as unknown as SessionRow;

vi.mock("../hooks/useSessions", () => ({
  useSessions: () => ({
    rows: [ROW],
    loading: false,
    loadingMore: false,
    error: null,
    refresh: () => {},
    loadMore: () => {},
    hasMore: false,
  }),
  useSessionPresence: () => ({ presenceSet: new Set<string>(), enabled: false }),
  useSessionDetail: () => ({
    detail: null,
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
  useSessionFolders: () => [
    { folder: "/srv/w", label: "w", count: 1, earliest: 1, latest: 2, edited_total: 0, token_total: 0 },
  ],
  useSessionProjects: () => ({ projects: [], loading: false }),
  useSessionRecollect: () => ({ hits: [], loading: false }),
  useSessionThreads: () => ({ threads: [], loading: false }),
  useSessionWork: () => ({
    work: { schema: "kb-session-work/1", since: 0, scan_capped: false, truncated: false, groups: [], skipped: [] },
    loading: false,
  }),
}));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [] }) }));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function stubFetch() {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string | URL) => {
      const u = String(url);
      const json = (body: unknown) =>
        new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
      if (u.includes("/api/sessions/funnel")) return json({ stages: [{ stage: "captured", sessions: 7 }] });
      if (u.includes("/api/terms")) return json({ terms: [] });
      return json([]);
    }),
  );
}

function mount() {
  stubFetch();
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/sessions"]}>
        <Routes>
          <Route path="/sessions" element={<SessionsRoute />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("/sessions on a desktop: the chrome", () => {
  it("one head row holds the title, the tabs, the pill and the Terminals icon button", async () => {
    mount();
    const pill = await screen.findByTestId("sessions-project-pill");
    const head = pill.closest(".kb-ses__head") as HTMLElement;
    expect(head).not.toBeNull();
    expect(head.classList.contains("kb-ses__head--phone")).toBe(false);
    expect(head.querySelector("h1")!.textContent).toBe("sessions");
    expect(head.querySelector("nav.kb-sectiontabs")).not.toBeNull();
    const terms = head.querySelector('[data-testid="sessions-terminals-link"]') as HTMLElement;
    expect(terms).not.toBeNull();
    // An icon button: the name is the label, the glyph is an svg, no printed word.
    expect(terms.getAttribute("aria-label")).toBe("Terminals");
    expect(terms.querySelector("svg")).not.toBeNull();
    expect(terms.textContent).toBe("");
    // The tabs are not drawn above the header any more: exactly one sub-nav on the page.
    expect(document.querySelectorAll("nav.kb-sectiontabs")).toHaveLength(1);
  });

  it("has exactly one view bar and the icon-led controls keep their testids and names", async () => {
    mount();
    await screen.findByTestId("sessions-view");
    expect(document.querySelectorAll("[data-kb-viewbar]")).toHaveLength(1);
    for (const id of ["sessions-view-list", "sessions-view-threads", "sessions-view-projects", "sessions-view-work", "sessions-tree-flat"]) {
      const el = screen.getByTestId(id);
      expect(el.querySelector("svg"), id).not.toBeNull();
    }
    // `flat` keeps its word; hide-trivial is an icon toggle whose name stays.
    expect(screen.getByTestId("sessions-tree-flat").textContent).toContain("flat");
    const trivial = screen.getByTestId("sessions-hide-trivial");
    expect(trivial.getAttribute("aria-label")).toBe("hide trivial");
    expect(trivial.getAttribute("aria-pressed")).toBe("false");
    expect(screen.getByTestId("sessions-folder-filter").getAttribute("aria-label")).toBe("folder");
    expect(screen.getByTestId("sessions-search")).not.toBeNull();
  });

  it("folds the count, the presence counts and the funnel into ONE meta line", async () => {
    mount();
    const meta = await screen.findByTestId("sessions-meta-line");
    expect(document.querySelectorAll(".kb-ses__metaline")).toHaveLength(1);
    expect(within(meta, "sessions-count").textContent).toBe("1 session");
    expect(within(meta, "sessions-presence-strip")).not.toBeNull();
    await waitFor(() => expect(within(meta, "sessions-funnel").textContent).toContain("7"));
    // The view bar no longer prints the count.
    expect(document.querySelector(".kb-viewbar__count")).toBeNull();
  });

  it("keeps the other hooks: the view root, the row", async () => {
    mount();
    expect(await screen.findByTestId("sessions-view")).not.toBeNull();
    expect(screen.getAllByTestId("session-row")).toHaveLength(1);
  });
});

function within(root: HTMLElement, testId: string): HTMLElement {
  const el = root.querySelector(`[data-testid="${testId}"]`) as HTMLElement | null;
  expect(el, testId).not.toBeNull();
  return el as HTMLElement;
}
