// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const toastErr = vi.hoisted(() => vi.fn());
const toastInfo = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast", () => ({ toast: { err: toastErr, ok: vi.fn(), info: toastInfo } }));
const clip = vi.hoisted(() => vi.fn());
vi.mock("../clipboard", () => ({ tryWriteClipboardText: clip }));
const detailMock = vi.hoisted(() => vi.fn());
const liveMock = vi.hoisted(() => ({ rows: [] as unknown[], terms: [] as unknown[] }));
vi.mock("../../hooks/useSessionHead", () => ({ useSessionHead: detailMock }));

// One confirm function for the whole run, as the real provider's context value is.
const confirmFn = vi.hoisted(() => vi.fn(async () => true));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirmOptional: () => confirmFn }));
// The real ResendActions, with its renders logged: every row renders exactly one, so these are the rows' renders.
const rowRenders = vi.hoisted(() => ({ ids: [] as string[] }));
vi.mock("./resend/ResendActions", async (orig) => {
  const real = await orig<typeof import("./resend/ResendActions")>();
  type P = Parameters<typeof real.ResendActions>[0];
  return {
    ...real,
    // Called as a function: the real component's hooks run as this component's own.
    ResendActions: (p: P) => {
      rowRenders.ids.push(p.row.id);
      return real.ResendActions(p);
    },
  };
});
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: liveMock.rows, loading: false }) }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: liveMock.terms, isLoading: false, isError: false }) }));

import { ConversationRail } from "./ConversationRail";
import { TermRailContext } from "./context";
import { requestPendingJump, resetPendingJumpForTests, hasPendingJump } from "../needs/pendingJump";
import { mirrorFind, mkRows, serverWindow, type FullText } from "./convServer.testkit";
import { clearDrafts } from "../drafts";
import { __resetLooked, watchLooking, writeMark } from "../looked";
import { CONV_ORDER_KEY, setConvOrder } from "./convOrder";

const NOW = 1_700_000_000;
const rowsBody = {
  schema: "conversation/1",
  total: 3,
  from: 1,
  next_cursor: null,
  capture_gen: `${NOW - 300}-3`,
  unchanged: false,
  rows: [
    {
      n: 1, id: "t-aaaaaaaaaaaa", ts: null, prompt: "<img src=x onerror=alert(1)> first", answer: "done one",
      asks: [{ kind: "ask", q: "Pick?", options: ["x", "y"], answer: "x", pending: false }],
      commits: ["abcdef0123456"], files_touched: 2, errors: 0, subagents: { n: 0, errors: 0 },
    },
    { n: 2, id: "t-bbbbbbbbbbbb", ts: null, prompt: "second", answer: null, asks: [], commits: [], files_touched: 0, errors: 1, subagents: { n: 2, errors: 0 } },
    {
      n: 3, id: "t-cccccccccccc", ts: null, prompt: "third", answer: null,
      asks: [{ kind: "ask", q: "Which one now?", options: [], answer: null, pending: true }],
      commits: [], files_touched: 0, errors: 0, subagents: { n: 0, errors: 0 },
    },
  ],
};

/** The session asks now what the captured third turn asks: the capture came after the question. */
const asks = (over: Record<string, unknown> = {}) => ({ session_id: "sid-1", term: "t1", harness: "claude", state: "working", blocked: true, blocked_since_unix: NOW - 400, ...over });

function mockFetch(status: number, body: unknown = { kb: "demo", conversation: rowsBody }) {
  vi.stubGlobal("fetch", vi.fn(async () => ({ ok: status < 400, status, json: async () => body })));
}
// A fetch that answers like the server: tail window without conv_from, forward
// window with it (the same windowing the stub kit mirrors).
function serverFetch(all: ReturnType<typeof mkRows>, gen = `${NOW - 300}-${all.length}`, full: FullText = {}) {
  const f = vi.fn(async (url: string) => {
    const u = new URL(url, "http://x");
    const from = u.searchParams.get("conv_from");
    const limit = Number(u.searchParams.get("conv_limit") ?? "100");
    const w = serverWindow(all, gen, { from: from === null ? undefined : Number(from), limit });
    const find = mirrorFind(all, u.searchParams.get("conv_q"), u.searchParams.get("conv_q_in"), full, u.searchParams.get("conv_q_end"));
    return {
      ok: true,
      status: 200,
      json: async () => ({ kb: "demo", conversation: { schema: "conversation/1", unchanged: false, ...w, ...(find ? { find } : {}) } }),
    };
  });
  vi.stubGlobal("fetch", f);
  return f;
}
/** The rows on screen, oldest first: the tab draws the newest on top. */
const byTime = (): HTMLElement[] => screen.getAllByTestId("conv-row").reverse();
const turnsShown = (): (string | null)[] => screen.getAllByTestId("conv-row").map((r) => r.getAttribute("data-turn"));
function openSearch() {
  fireEvent.click(screen.getByTestId("conv-search-toggle"));
}
function mount(sid: string | undefined, harness: "claude" | "omp" = "claude") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness, sid }}>
        <ConversationRail />
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.useRealTimers();
  detailMock.mockReturnValue({ detail: { source_relative: "sessions/x.html" } });
  clip.mockResolvedValue(true);
  liveMock.rows = [];
  liveMock.terms = [{ id: "t1", pane_dead: false }];
  vi.spyOn(Date, "now").mockReturnValue(NOW * 1000);
});
afterEach(() => {
  cleanup();
  clearDrafts();
  resetPendingJumpForTests();
  setConvOrder("newest");
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  toastErr.mockReset();
  toastInfo.mockReset();
});

describe("ConversationRail", () => {
  it("shows every row field, the pending chip and the freshness caption", async () => {
    mockFetch(200);
    liveMock.rows = [asks()];
    mount("sid-1");
    expect(await screen.findAllByTestId("conv-row")).toHaveLength(3);
    const rows = byTime();
    expect(rows[0].textContent).toContain("done one");
    expect(rows[0].textContent).toContain("Pick?");
    expect(rows[0].textContent).toContain("x · y");
    expect(rows[0].querySelector('[data-testid="conv-commit"]')?.textContent).toBe("abcdef0");
    expect(rows[0].textContent).toContain("2 files");
    expect(rows[1].textContent).toContain("No answer yet");
    expect(rows[1].textContent).toContain("1 error");
    expect(rows[1].textContent).toContain("2 subagents");
    expect(rows[2].querySelector('[data-pending="true"]')?.textContent).toBe("Pending");
    expect(rows[0].querySelector('[data-pending="true"]')).toBeNull();
    expect(screen.getByTestId("conv-fresh").textContent).toBe("As of last capture, 5 min ago");
    // CONV2: the live-capture hint sits behind the info toggle (text unchanged).
    expect(screen.queryByText(/Live capture may be off/)).toBeNull();
    fireEvent.click(screen.getByTestId("conv-hint-toggle"));
    expect(screen.getByText(/Live capture may be off/)).toBeTruthy();
  });

  it("HTML in a prompt stays text", async () => {
    mockFetch(200);
    const { container } = mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(container.querySelector("img")).toBeNull();
    expect(byTime()[0].textContent).toContain("<img src=x onerror=alert(1)> first");
  });

  it("filters narrow the list and an empty filter offers Show all", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-filter-questions"));
    expect(screen.getAllByTestId("conv-row").map((r) => r.getAttribute("data-turn"))).toEqual(["t-cccccccccccc", "t-aaaaaaaaaaaa"]);
    fireEvent.click(screen.getByTestId("conv-filter-answers"));
    expect(screen.getAllByTestId("conv-row")).toHaveLength(1);
    expect(screen.getByTestId("conv-filter-answers").getAttribute("aria-checked")).toBe("true");
  });

  it("a filter that empties the list shows No matching turns with Show all", async () => {
    mockFetch(200, { kb: "demo", conversation: { ...rowsBody, rows: [rowsBody.rows[1]], total: 1 } });
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-filter-questions"));
    expect(screen.getByText("No matching turns")).toBeTruthy();
    fireEvent.click(screen.getByText("Show all"));
    expect(screen.getAllByTestId("conv-row")).toHaveLength(1);
  });

  it("the jump link targets the reader at the verbatim turn id in a new tab", async () => {
    mockFetch(200);
    mount("sid-1");
    const links = await screen.findAllByTestId("conv-jump");
    expect(links[0].getAttribute("href")).toBe("/a/demo/sessions/x.html?turn=t-cccccccccccc");
    expect(links[0].getAttribute("target")).toBe("_blank");
    expect(links[0].getAttribute("rel")).toContain("noreferrer");
  });

  it("the jump link is absent while the session detail is missing", async () => {
    detailMock.mockReturnValue({ detail: null });
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(screen.queryAllByTestId("conv-jump")).toHaveLength(0);
  });

  it("copy writes prompt + answer; a failure toasts", async () => {
    mockFetch(200);
    mount("sid-1");
    const copies = await screen.findAllByTestId("conv-copy");
    fireEvent.click(copies[2]);
    await waitFor(() => expect(clip).toHaveBeenCalledWith("<img src=x onerror=alert(1)> first\n\ndone one"));
    expect(toastErr).not.toHaveBeenCalled();
    clip.mockResolvedValue(false);
    fireEvent.click(copies[1]);
    await waitFor(() => expect(toastErr).toHaveBeenCalled());
  });

  it("the loaded caption names N of M turns, replacing the old window caption", async () => {
    mockFetch(200, { kb: "demo", conversation: { ...rowsBody, total: 250 } });
    mount("sid-1");
    expect((await screen.findByTestId("conv-loaded")).textContent).toBe("3 of 250 turns loaded");
    expect(screen.queryByTestId("conv-window")).toBeNull();
  });

  it("no bound session", () => {
    mockFetch(200);
    mount(undefined);
    expect(screen.getByText("No session linked yet")).toBeTruthy();
    expect(screen.getByText(/once the harness reports in/)).toBeTruthy();
    expect(fetch).not.toHaveBeenCalled();
  });

  it("loading, then no capture yet (404)", async () => {
    mockFetch(404, {});
    mount("sid-1");
    expect(screen.getByText("Loading conversation")).toBeTruthy();
    expect(await screen.findByText("No capture yet")).toBeTruthy();
  });

  it("zero rows", async () => {
    mockFetch(200, { kb: "demo", conversation: { ...rowsBody, rows: [], total: 0 } });
    mount("sid-1");
    expect(await screen.findByText("No turns yet")).toBeTruthy();
  });

  it("error state offers Retry, which refetches", async () => {
    mockFetch(500, {});
    mount("sid-1");
    expect(await screen.findByText("Could not load the conversation")).toBeTruthy();
    mockFetch(200);
    fireEvent.click(screen.getByText("Retry"));
    expect(await screen.findAllByTestId("conv-row")).toHaveLength(3);
  });

  it("a failed refetch keeps the rows and adds a stale caption", async () => {
    mockFetch(200);
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: "sid-1" }}>
          <ConversationRail />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    expect(await screen.findAllByTestId("conv-row")).toHaveLength(3);
    mockFetch(500, {});
    await qc.invalidateQueries({ queryKey: ["sessions", "conversation"] });
    expect(await screen.findByTestId("conv-stale")).toBeTruthy();
    expect(screen.getAllByTestId("conv-row")).toHaveLength(3);
  });

  it.each([
    ["nobody asks", null],
    ["it was answered", asks({ blocked: false })],
    ["the capture is older than the question", asks({ blocked_since_unix: NOW - 100 })],
    ["a permission is asked", asks({ request: { kind: "permission", tool: "Bash", summary: "ls" } })],
    ["kb is not sure", asks({ asks_unsure: true })],
  ])("no turn is marked Pending when %s, and a jump says where the question is and leaves the filter", async (_what, row) => {
    mockFetch(200);
    liveMock.rows = row === null ? [] : [row];
    const { container } = mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(container.querySelector('[data-pending="true"]')).toBeNull();
    fireEvent.click(screen.getByTestId("conv-filter-answers"));
    const miss = vi.fn();
    act(() => requestPendingJump(Date.now(), "t1", miss));
    await waitFor(() => expect(toastInfo).toHaveBeenCalledExactlyOnceWith("The question is in the terminal"));
    expect(miss).toHaveBeenCalledTimes(1);
    expect(hasPendingJump()).toBe(false);
    expect(screen.getByTestId("conv-filter-answers").getAttribute("aria-checked")).toBe("true");
  });

  it("a filter that hides the turn that asks is turned off for the jump; another terminal's jump is left alone", async () => {
    mockFetch(200);
    Element.prototype.scrollIntoView = vi.fn();
    liveMock.rows = [asks()];
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-filter-answers"));
    act(() => requestPendingJump(Date.now(), "t2"));
    expect(hasPendingJump(Date.now(), "t2")).toBe(true);
    expect(screen.getAllByTestId("conv-row")).toHaveLength(1);
    act(() => requestPendingJump(Date.now(), "t1"));
    await waitFor(() => expect(document.activeElement?.getAttribute("data-turn")).toBe("t-cccccccccccc"));
    expect(screen.getAllByTestId("conv-row")).toHaveLength(3);
    expect(toastInfo).not.toHaveBeenCalled();
  });

  it("a jump request focuses and scrolls the pending row, then clears", async () => {
    mockFetch(200);
    liveMock.rows = [asks()];
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    const rows = byTime();
    expect(rows[2].hasAttribute("tabindex")).toBe(false);
    act(() => requestPendingJump());
    await waitFor(() => expect(document.activeElement).toBe(rows[2]));
    expect(rows[2].getAttribute("tabindex")).toBe("-1");
    expect(scroll).toHaveBeenCalledWith({ block: "nearest" });
    expect(rows[0].hasAttribute("tabindex")).toBe(false);
    expect(hasPendingJump()).toBe(false);
  });

  it("a request made before the rail loads is honoured once rows render", async () => {
    mockFetch(200);
    liveMock.rows = [asks()];
    Element.prototype.scrollIntoView = vi.fn();
    requestPendingJump();
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    await waitFor(() => expect(document.activeElement).toBe(byTime()[2]));
  });

  it("no pending row: no throw, nothing focused, the request is cleared", async () => {
    mockFetch(200, {
      kb: "demo",
      conversation: { ...rowsBody, rows: [rowsBody.rows[1]] },
    });
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    const before = document.activeElement;
    act(() => requestPendingJump());
    await waitFor(() => expect(hasPendingJump()).toBe(false));
    expect(document.activeElement).toBe(before);
  });

  it("a request made while the rail shows a terminal non-ready state is cleared, not left to steal focus later", async () => {
    mockFetch(404, {});
    mount("sid-1");
    act(() => requestPendingJump());
    await waitFor(() => expect(hasPendingJump()).toBe(false));
  });

  it("CONVRESEND: the resend actions sit beside the existing jump and copy controls", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    const rows = byTime();
    expect(screen.getAllByTestId("conv-jump")).toHaveLength(3);
    expect(screen.getAllByTestId("conv-copy")).toHaveLength(3);
    expect(screen.getAllByTestId("conv-paste-prompt")).toHaveLength(3);
    expect(screen.getAllByTestId("conv-paste-excerpt")).toHaveLength(1);
    expect(rows[0].querySelector('[data-testid="conv-paste-excerpt"]')).toBeTruthy();
    expect(rows[1].querySelector('[data-testid="conv-paste-excerpt"]')).toBeNull();
    // The session detail here has no project slug: no Save to queue.
    expect(screen.queryByTestId("conv-save-queue")).toBeNull();
    expect(screen.queryByTestId("conv-resend-why")).toBeNull();
  });

  it("CONVRESEND: a blocked session shows ONE shared caption for every row", async () => {
    liveMock.rows = [{ session_id: "sid-1", blocked: true }];
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(screen.getAllByTestId("conv-resend-why")).toHaveLength(1);
    expect(screen.getByTestId("conv-resend-why").textContent).toBe("Session is waiting on you; answer it first");
    for (const b of screen.getAllByTestId("conv-paste-prompt")) expect(b.hasAttribute("disabled")).toBe(true);
  });

  it("CONVRESEND: Save to queue appears once the session names a project", async () => {
    detailMock.mockReturnValue({ detail: { source_relative: "sessions/x.html", project_slug: "demo" } });
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    // The project comes from the session card then the detail: it lands a tick after the rows.
    await waitFor(() => expect(screen.getAllByTestId("conv-save-queue")).toHaveLength(3));
  });
});

describe("ConversationRail memoised rows", () => {
  it("the freshness tick redraws the caption and re-renders no row", async () => {
    const timers = vi.spyOn(window, "setInterval");
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    await act(async () => {});
    expect(screen.getByTestId("conv-fresh").textContent).toBe("As of last capture, 5 min ago");
    const ticks = timers.mock.calls.filter((c) => c[1] === 30_000).map((c) => c[0] as unknown as () => void);
    expect(ticks.length).toBeGreaterThan(0);

    rowRenders.ids = [];
    vi.mocked(Date.now).mockReturnValue((NOW + 120) * 1000);
    act(() => ticks.forEach((tick) => tick()));
    expect(screen.getByTestId("conv-fresh").textContent).toBe("As of last capture, 7 min ago");
    expect(rowRenders.ids).toEqual([]);
  });

  it("a find keystroke re-renders only the rows whose match mark changed", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    await act(async () => {});
    rowRenders.ids = [];
    openSearch();
    expect(rowRenders.ids).toEqual([]);
    // Only the second turn's prompt says "second".
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "second" } });
    expect(screen.getAllByTestId("conv-row").map((r) => r.getAttribute("data-match"))).toEqual([null, "current", null]);
    expect(rowRenders.ids).toEqual(["t-bbbbbbbbbbbb"]);
  });
});

describe("CONVPAGE paging, search and row labels", () => {
  it("rows say Open turn and Copy excerpt, and the aria label says what is copied", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    const rows = byTime();
    const jump = rows[0].querySelector('[data-testid="conv-jump"]') as HTMLElement;
    expect(jump.textContent).toBe("Open turn");
    const copy = rows[0].querySelector('[data-testid="conv-copy"]') as HTMLElement;
    expect(copy.textContent).toBe("Copy excerpt");
    expect(copy.getAttribute("aria-label")).toBe("Copy excerpt of turn 1 (prompt and answer as shown)");
  });

  it("all turns held: no Load earlier", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(screen.getByTestId("conv-loaded").textContent).toBe("3 of 3 turns loaded");
    expect(screen.queryByTestId("conv-load-earlier")).toBeNull();
  });

  it("Load earlier merges the older page by turn id, updates the caption and hides itself when all are held", async () => {
    const all = mkRows(130);
    serverFetch(all);
    mount("sid-1");
    expect(await screen.findAllByTestId("conv-row")).toHaveLength(100);
    expect(screen.getByTestId("conv-loaded").textContent).toBe("100 of 130 turns loaded");
    fireEvent.click(screen.getByTestId("conv-load-earlier"));
    await waitFor(() => expect(screen.getAllByTestId("conv-row")).toHaveLength(130));
    expect(screen.getByTestId("conv-loaded").textContent).toBe("130 of 130 turns loaded");
    expect(screen.queryByTestId("conv-load-earlier")).toBeNull();
    expect(byTime()[0].getAttribute("data-turn")).toBe(all[0].id);
  });

  it("Jump to first loads everything before the held rows", async () => {
    serverFetch(mkRows(130));
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-jump-first"));
    await waitFor(() => expect(screen.getByTestId("conv-loaded").textContent).toBe("130 of 130 turns loaded"));
  });

  it("Jump to first refuses above the cap and says so", async () => {
    serverFetch(mkRows(2500));
    mount("sid-1");
    await screen.findAllByTestId("conv-jump-first");
    fireEvent.click(screen.getByTestId("conv-jump-first"));
    expect((await screen.findByTestId("conv-page-note")).textContent).toBe("Too many turns to load (2,500 above 2,000)");
  });

  it("Jump to latest is always offered", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(screen.getByTestId("conv-jump-latest").getAttribute("aria-label")).toBe("Jump to latest");
    fireEvent.click(screen.getByTestId("conv-jump-latest"));
  });

  it("search marks matches, counts them and next/previous wrap", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(screen.queryByTestId("conv-search-count")).toBeNull();
    openSearch();
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "IR" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 2");
    const marks = () => screen.getAllByTestId("conv-row").map((r) => r.getAttribute("data-match"));
    expect(marks()).toEqual(["current", null, "match"]);
    fireEvent.click(screen.getByTestId("conv-search-next"));
    expect(screen.getByTestId("conv-search-count").textContent).toBe("2 of 2");
    expect(marks()).toEqual(["match", null, "current"]);
    fireEvent.click(screen.getByTestId("conv-search-next"));
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 2");
    fireEvent.click(screen.getByTestId("conv-search-prev"));
    expect(screen.getByTestId("conv-search-count").textContent).toBe("2 of 2");
    fireEvent.keyDown(screen.getByTestId("conv-search"), { key: "Enter", shiftKey: true });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 2");
  });

  it("Mine only hides answer excerpts and makes search match prompts only", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    openSearch();
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "done" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    const mine = screen.getByTestId("conv-filter-mine");
    expect(mine.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(mine);
    expect(mine.getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("0 matches");
    expect(byTime()[0].textContent).not.toContain("done one");
    expect(byTime()[0].textContent).toContain("first");
  });

  it("the radio filter and the search compose: the search runs over the filtered rows", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    openSearch();
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "ir" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 2");
    fireEvent.click(screen.getByTestId("conv-filter-answers"));
    expect(screen.getAllByTestId("conv-row")).toHaveLength(1);
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
  });

  it("with turns not loaded the find asks the server over the whole session; once every turn is held it is client-side again", async () => {
    const all = mkRows(130);
    const f = serverFetch(all);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(screen.queryByTestId("conv-find-caption")).toBeNull();
    openSearch();
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "prompt 5" } });
    await waitFor(() => expect(screen.getByTestId("conv-find-caption").textContent).toContain("Searched all 130 turns on the server"), { timeout: 4000 });
    expect(screen.getByTestId("conv-find-caption").getAttribute("data-lane")).toBe("server");
    expect(screen.getByTestId("conv-find-caption").textContent).toContain("11 matches");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 11");
    expect(screen.queryByTestId("conv-search-partial")).toBeNull();
    expect(f.mock.calls.some(([u]) => new URL(String(u), "http://x").searchParams.get("conv_q") === "prompt 5")).toBe(true);
    fireEvent.click(screen.getByTestId("conv-load-earlier"));
    await waitFor(() => expect(screen.getByTestId("conv-loaded").textContent).toBe("130 of 130 turns loaded"));
    expect(screen.getByTestId("conv-find-caption").textContent).toBe("Searched all 130 loaded turns (excerpts)");
    expect(screen.getByTestId("conv-find-caption").getAttribute("data-lane")).toBe("client");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 11");
  });
});

describe("New since you looked", () => {
  /** `count` rows, one a minute, the last one a minute ago. */
  const dated = (count: number) =>
    mkRows(count).map((r, i) => ({ ...r, ts: new Date((NOW - (count - i) * 60) * 1000).toISOString() }));
  let stop: (() => void) | null = null;
  const look = (): void => {
    act(() => {
      stop = watchLooking("t1", "sid-1", () => true);
    });
  };
  beforeEach(() => {
    window.localStorage.clear();
    __resetLooked();
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
  });
  afterEach(() => {
    act(() => stop?.());
    stop = null;
  });

  it("stands under the first turn asked since: all the new ones are above it, with the number and a control that goes there", async () => {
    const rows = dated(5);
    serverFetch(rows);
    writeMark("sid-1", { at: (NOW - 150) * 1000, turn: null });
    mount("sid-1");
    look();
    await screen.findAllByTestId("conv-row");
    expect(screen.getByTestId("conv-since").textContent).toBe("Above: 2 new prompts since you looked");
    expect(screen.getByTestId("conv-since").closest("[data-turn]")!.getAttribute("data-turn")).toBe(rows[3].id);
    const row = screen.getByTestId("conv-since").parentElement!;
    expect(row.lastElementChild).toBe(screen.getByTestId("conv-since"));
    expect(turnsShown().slice(0, 2)).toEqual([rows[4].id, rows[3].id]);
    expect(screen.getByRole("button", { name: "2 new prompts since you looked. Go to the oldest" })).toBeTruthy();
  });

  it("with the oldest first it stands before that turn, and says so", async () => {
    setConvOrder("oldest");
    const rows = dated(5);
    serverFetch(rows);
    writeMark("sid-1", { at: (NOW - 150) * 1000, turn: null });
    mount("sid-1");
    look();
    await screen.findAllByTestId("conv-row");
    const line = screen.getByTestId("conv-since");
    expect(line.textContent).toBe("New since you looked: 2 prompts");
    expect(line.parentElement!.getAttribute("data-turn")).toBe(rows[3].id);
    expect(line.parentElement!.firstElementChild).toBe(line);
    expect(screen.getByRole("button", { name: "2 new prompts since you looked. Go to the first" })).toBeTruthy();
  });

  it("a first visit has neither", async () => {
    serverFetch(dated(5));
    mount("sid-1");
    look();
    await screen.findAllByTestId("conv-row");
    expect(screen.queryByTestId("conv-since")).toBeNull();
    expect(screen.queryByTestId("conv-jump-since")).toBeNull();
  });

  it("with more new turns than are loaded it has no place yet, and the number says there are more", async () => {
    const rows = dated(130);
    serverFetch(rows);
    writeMark("sid-1", { at: (NOW - 125 * 60 - 30) * 1000, turn: null });
    mount("sid-1");
    look();
    expect((await screen.findByTestId("conv-jump-since")).textContent).toBe("100+ new prompts since you looked. Go to the oldest");
    expect(screen.queryByTestId("conv-since")).toBeNull();
    fireEvent.click(screen.getByTestId("conv-load-earlier"));
    await waitFor(() => expect(screen.getByTestId("conv-jump-since").textContent).toBe("125 new prompts since you looked. Go to the oldest"));
  });
});

describe("which end is on top", () => {
  beforeEach(() => window.localStorage.clear());

  it.each(["claude", "omp"] as const)("%s: the newest turn, and in a turn the prompt before its answer", async (harness) => {
    mockFetch(200);
    mount("sid-1", harness);
    await screen.findAllByTestId("conv-row");
    expect(turnsShown()).toEqual(["t-cccccccccccc", "t-bbbbbbbbbbbb", "t-aaaaaaaaaaaa"]);
    expect(screen.getByTestId("conv-scroll").scrollTop).toBe(0);
    const first = byTime()[0].textContent!;
    expect(first.indexOf("first")).toBeLessThan(first.indexOf("done one"));
    expect(screen.getByTestId("conv-order").getAttribute("aria-label")).toBe("Newest first");
  });

  it("one press turns the list over, this browser keeps it, one more goes back", async () => {
    mockFetch(200);
    const one = mount("sid-1");
    await screen.findAllByTestId("conv-row");
    screen.getByTestId("conv-scroll").scrollTop = 500;
    fireEvent.click(screen.getByTestId("conv-order"));
    expect(turnsShown()).toEqual(["t-aaaaaaaaaaaa", "t-bbbbbbbbbbbb", "t-cccccccccccc"]);
    expect(screen.getByTestId("conv-scroll").scrollTop).toBe(0);
    expect(screen.getByTestId("conv-order").getAttribute("aria-label")).toBe("Oldest first");
    expect(window.localStorage.getItem(CONV_ORDER_KEY)).toBe("oldest");
    one.unmount();
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(turnsShown()[0]).toBe("t-aaaaaaaaaaaa");
    fireEvent.click(screen.getByTestId("conv-order"));
    expect(turnsShown()[0]).toBe("t-cccccccccccc");
    expect(window.localStorage.getItem(CONV_ORDER_KEY)).toBeNull();
  });

  it("Load earlier turns stands at the end where they come, in both orders", async () => {
    serverFetch(mkRows(250));
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    const scroller = screen.getByTestId("conv-scroll");
    expect(scroller.lastElementChild).toBe(screen.getByTestId("conv-older"));
    fireEvent.click(screen.getByTestId("conv-order"));
    expect(scroller.firstElementChild).toBe(screen.getByTestId("conv-older"));
    expect(screen.getAllByTestId("conv-load-earlier")).toHaveLength(1);
  });

  it("Oldest goes to the oldest turn also when the list was turned over while it loaded", async () => {
    const all = mkRows(130);
    const ok = serverFetch(all);
    let go = (): void => undefined;
    const held = new Promise<void>((r) => (go = r));
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.includes("conv_from")) await held;
      return ok(url);
    }));
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    const scroller = screen.getByTestId("conv-scroll");
    Object.defineProperty(scroller, "scrollHeight", { value: 5000 });
    fireEvent.click(screen.getByTestId("conv-jump-first"));
    fireEvent.click(screen.getByTestId("conv-order"));
    go();
    await waitFor(() => expect(screen.getByTestId("conv-loaded").textContent).toBe("130 of 130 turns loaded"));
    await waitFor(() => expect(screen.queryByTestId("conv-progress")).toBeNull());
    await act(async () => undefined);
    expect(turnsShown()[0]).toBe(all[0].id);
    expect(scroller.scrollTop).toBe(0);
  });

  it("a load that fails says so beside its control, not in the header", async () => {
    const all = mkRows(130);
    const ok = serverFetch(all);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    vi.stubGlobal("fetch", vi.fn(async (url: string) => (url.includes("conv_from") ? { ok: false, status: 500, json: async () => ({}) } : ok(url))));
    fireEvent.click(screen.getByTestId("conv-load-earlier"));
    const said = await screen.findByTestId("conv-page-note");
    expect(said.textContent).toBe("Could not load earlier turns.");
    expect(screen.getByTestId("conv-older").contains(said)).toBe(true);
    expect(screen.getByTestId("conv-load-earlier").getAttribute("aria-disabled")).toBe("false");
  });

  it("find goes down the screen: the newest match first, the next one under it", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    openSearch();
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "ir" } });
    const current = () => screen.getAllByTestId("conv-row").find((r) => r.getAttribute("data-match") === "current")?.getAttribute("data-turn");
    expect(current()).toBe("t-cccccccccccc");
    fireEvent.click(screen.getByTestId("conv-search-next"));
    expect(current()).toBe("t-aaaaaaaaaaaa");
    // Turned over, the match stays the current one and its number follows the screen.
    expect(screen.getByTestId("conv-search-count").textContent).toBe("2 of 2");
    fireEvent.click(screen.getByTestId("conv-order"));
    expect(current()).toBe("t-aaaaaaaaaaaa");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 2");
  });

  it("a jump to what is asked goes to the newest question", async () => {
    liveMock.rows = [asks()];
    Element.prototype.scrollIntoView = vi.fn();
    const old = { ...rowsBody.rows[2], n: 0, id: "t-000000000000" };
    mockFetch(200, { kb: "demo", conversation: { ...rowsBody, rows: [old, ...rowsBody.rows], total: 4, from: 0 } });
    setConvOrder("oldest");
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    act(() => requestPendingJump());
    await waitFor(() => expect(document.activeElement?.getAttribute("data-turn")).toBe("t-cccccccccccc"));
  });
});
