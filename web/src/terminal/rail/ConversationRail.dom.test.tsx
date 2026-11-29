// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const toastErr = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast", () => ({ toast: { err: toastErr, ok: vi.fn(), info: vi.fn() } }));
const clip = vi.hoisted(() => vi.fn());
vi.mock("../clipboard", () => ({ tryWriteClipboardText: clip }));
const detailMock = vi.hoisted(() => vi.fn());
const liveMock = vi.hoisted(() => ({ rows: [] as unknown[], terms: [] as unknown[] }));
vi.mock("../../hooks/useSessions", () => ({ useSessionDetail: detailMock }));

vi.mock("../../components/ConfirmProvider", () => ({ useConfirmOptional: () => vi.fn(async () => true) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: liveMock.rows, loading: false }) }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: liveMock.terms, isLoading: false, isError: false }) }));

import { ConversationRail } from "./ConversationRail";
import { TermRailContext } from "./context";
import { requestPendingJump, resetPendingJumpForTests, hasPendingJump } from "../needs/pendingJump";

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

function mockFetch(status: number, body: unknown = { kb: "demo", conversation: rowsBody }) {
  vi.stubGlobal("fetch", vi.fn(async () => ({ ok: status < 400, status, json: async () => body })));
}
function mount(sid: string | undefined) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid }}>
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
  resetPendingJumpForTests();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  toastErr.mockReset();
});

describe("ConversationRail", () => {
  it("shows every row field, the pending chip and the freshness caption", async () => {
    mockFetch(200);
    mount("sid-1");
    expect(await screen.findAllByTestId("conv-row")).toHaveLength(3);
    const rows = screen.getAllByTestId("conv-row");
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
    expect(screen.getByText(/Live capture may be off/)).toBeTruthy();
  });

  it("HTML in a prompt stays text", async () => {
    mockFetch(200);
    const { container } = mount("sid-1");
    await screen.findAllByTestId("conv-row");
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getAllByTestId("conv-row")[0].textContent).toContain("<img src=x onerror=alert(1)> first");
  });

  it("filters narrow the list and an empty filter offers Show all", async () => {
    mockFetch(200);
    mount("sid-1");
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-filter-questions"));
    expect(screen.getAllByTestId("conv-row").map((r) => r.getAttribute("data-turn"))).toEqual(["t-aaaaaaaaaaaa", "t-cccccccccccc"]);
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
    expect(links[2].getAttribute("href")).toBe("/a/demo/sessions/x.html?turn=t-cccccccccccc");
    expect(links[2].getAttribute("target")).toBe("_blank");
    expect(links[2].getAttribute("rel")).toContain("noreferrer");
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
    fireEvent.click(copies[0]);
    await waitFor(() => expect(clip).toHaveBeenCalledWith("<img src=x onerror=alert(1)> first\n\ndone one"));
    expect(toastErr).not.toHaveBeenCalled();
    clip.mockResolvedValue(false);
    fireEvent.click(copies[1]);
    await waitFor(() => expect(toastErr).toHaveBeenCalled());
  });

  it("window caption when the capture holds more turns than shown", async () => {
    mockFetch(200, { kb: "demo", conversation: { ...rowsBody, total: 250 } });
    mount("sid-1");
    expect((await screen.findByTestId("conv-window")).textContent).toBe("Showing last 3 of 250 turns");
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

  it("a jump request focuses and scrolls the pending row, then clears", async () => {
    mockFetch(200);
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    mount("sid-1");
    const rows = await screen.findAllByTestId("conv-row");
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
    Element.prototype.scrollIntoView = vi.fn();
    requestPendingJump();
    mount("sid-1");
    const rows = await screen.findAllByTestId("conv-row");
    await waitFor(() => expect(document.activeElement).toBe(rows[2]));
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
    const rows = await screen.findAllByTestId("conv-row");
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
