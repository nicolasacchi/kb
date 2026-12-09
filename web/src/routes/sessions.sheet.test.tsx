// @vitest-environment jsdom
//
// PH2-SES-A - the phone `?focus=` sheet is `@kb/ui/Sheet`: it opens from the URL alone, carries no reader-tools
// (`kb-pinsp-*`) class, names itself, closes through ONE path (Back closes it once) and keeps the old test hooks.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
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
const ROWS = [ROW];

vi.mock("../hooks/useSessions", () => ({
  useSessions: () => ({
    rows: ROWS,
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

// A CloseWatcher stand-in that counts live instances and lets the test raise a close request.
type Watcher = { onclose: (() => void) | null; destroyed: boolean; requestClose(): void };
const watchers: Watcher[] = [];
class FakeCloseWatcher {
  oncancel: ((e: Event) => void) | null = null;
  onclose: (() => void) | null = null;
  destroyed = false;
  constructor() {
    watchers.push(this as unknown as Watcher);
  }
  requestClose() {
    // A platform close request closes the watcher itself (it cannot be destroyed after).
    this.destroyed = true;
    this.onclose?.();
  }
  close() {
    this.destroyed = true;
  }
  destroy() {
    this.destroyed = true;
  }
}

beforeEach(() => {
  watchers.length = 0;
  vi.stubGlobal("CloseWatcher", FakeCloseWatcher);
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: true,
    media: q,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
  }));
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 404 })));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  document.body.style.overflow = "";
});

function Loc() {
  const l = useLocation();
  return <span data-testid="loc">{l.pathname + l.search}</span>;
}
function mountAt(url: string) {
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

describe("/sessions?focus= on a phone", () => {
  it("opens @kb/ui/Sheet straight from the URL, with no reader-tools class anywhere", async () => {
    const { container } = mountAt(`/sessions?focus=${SID}`);
    const sheet = await waitFor(() => {
      const el = document.querySelector("[data-kb-sheet]");
      expect(el).not.toBeNull();
      return el as HTMLElement;
    });
    expect(sheet.id).toBe("kb-sessions-sheet");
    expect(sheet.getAttribute("role")).toBe("dialog");
    expect(sheet.querySelector(".kb-ses__inspector.kb-ses__inspector--sheet")).not.toBeNull();
    expect(sheet.classList.contains("kb-sheet--slim")).toBe(true);
    expect(sheet.querySelector(".kb-sheet__title")!.textContent).toBe("Session details");
    expect(container.ownerDocument.body.innerHTML).not.toMatch(/kb-pinsp/);
    expect(document.body.style.overflow).toBe("hidden");
  });

  it("keeps ONE session heading in the sheet body and the five icon-only action cells", async () => {
    mountAt(`/sessions?focus=${SID}`);
    const sheet = (await waitFor(() => {
      const el = document.querySelector("[data-kb-sheet]");
      expect(el).not.toBeNull();
      return el;
    })) as HTMLElement;
    expect(sheet.querySelectorAll(".kb-ses__ins-head h2").length).toBe(1);
    for (const id of ["session-replay-link", "session-open-page", "session-copy-id", "session-sheet-terminal", "session-open-transcript"]) {
      const cell = screen.getByTestId(id);
      expect((cell.textContent ?? "").trim()).toBe("");
      expect(cell.getAttribute("aria-label")).toBeTruthy();
    }
  });

  it("the close button is named and dismisses by dropping ?focus=", async () => {
    mountAt(`/sessions?focus=${SID}`);
    const close = await screen.findByTestId("session-sheet-close");
    expect(close.getAttribute("aria-label")).toBe("close session details");
    fireEvent.click(close);
    await waitFor(() => expect(loc()).toBe("/sessions"));
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    expect(document.body.style.overflow).toBe("");
  });

  it("a scrim tap dismisses", async () => {
    mountAt(`/sessions?focus=${SID}`);
    await screen.findByTestId("session-sheet-close");
    fireEvent.click(document.querySelector("[data-kb-scrim]") as HTMLElement);
    await waitFor(() => expect(loc()).toBe("/sessions"));
  });

  it("Back (the platform close request) closes it once: ONE watcher, no history entry", async () => {
    mountAt(`/sessions?focus=${SID}`);
    await screen.findByTestId("session-sheet-close");
    const live = () => watchers.filter((w) => !w.destroyed);
    expect(live()).toHaveLength(1);
    act(() => live()[0].requestClose());
    await waitFor(() => expect(loc()).toBe("/sessions"));
    expect(live()).toHaveLength(0);
  });

  it("a typed Esc inside the sheet does not dismiss it; a bare Esc does", async () => {
    mountAt(`/sessions?focus=${SID}`);
    await screen.findByTestId("session-sheet-close");
    const input = document.createElement("input");
    document.querySelector(".kb-sheet__body")!.appendChild(input);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(loc()).toBe(`/sessions?focus=${SID}`);
    fireEvent.keyDown(screen.getByTestId("session-sheet-close"), { key: "Escape" });
    await waitFor(() => expect(loc()).toBe("/sessions"));
  });
});

describe("/sessions on a phone: the head", () => {
  it("is one row with the pill, the Search and Filter icons and the Terminals badge", async () => {
    mountAt("/sessions");
    const head = (await screen.findByTestId("sessions-project-pill")).closest(".kb-ses__head") as HTMLElement;
    expect(head.classList.contains("kb-ses__head--phone")).toBe(true);
    expect(head.querySelector('[data-testid="sessions-search-toggle"]')).not.toBeNull();
    expect(head.querySelector("[data-kb-viewbar-more]")).not.toBeNull();
    expect(screen.queryByTestId("sessions-search")).toBeNull();
  });

  it("Search opens the field (16 px class) and the filters live behind the Filter sheet", async () => {
    mountAt("/sessions");
    fireEvent.click(await screen.findByTestId("sessions-search-toggle"));
    expect(screen.getByTestId("sessions-search")).not.toBeNull();
    expect(screen.getByTestId("sessions-search").classList.contains("kb-ses__search")).toBe(true);
    fireEvent.click(document.querySelector("[data-kb-viewbar-more]") as HTMLElement);
    await waitFor(() => expect(screen.getByTestId("sessions-hide-trivial")).toBeTruthy());
    expect(screen.getByTestId("sessions-view-list")).toBeTruthy();
    expect(screen.getByTestId("sessions-view-threads")).toBeTruthy();
  });
});
