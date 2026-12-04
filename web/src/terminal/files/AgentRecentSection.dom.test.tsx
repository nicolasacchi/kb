// @vitest-environment jsdom
// FILERECENT — the "Recent from the agent" section of the Files tab.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentRecentSection, FRESH_TICK_MS } from "./AgentRecentSection";

const ENTRIES = [
  { path: "a/b/out.txt", name: "out.txt", bytes: 12, mtime_unix: 1_700_000_200 },
  { path: "notes.md", name: "notes.md", bytes: 2048, mtime_unix: 1_700_000_100 },
];
const ANSWER = { since_unix: 1_700_000_000, entries: ENTRIES, truncated: false, skipped: 0 };
const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

let fetchMock: ReturnType<typeof vi.fn>;
let routes: (u: string, init?: RequestInit) => Response | Promise<Response>;

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <AgentRecentSection termId="t1" />
    </QueryClientProvider>,
  );
}
const lsCalls = (): number => fetchMock.mock.calls.filter((c) => String(c[0]).includes("/ls?recent=1")).length;

beforeEach(() => {
  routes = (u) => (u.includes("/ls?recent=1") ? json(200, ANSWER) : json(404, {}));
  fetchMock = vi.fn(async (u: string, init?: RequestInit) => routes(String(u), init));
  vi.stubGlobal("fetch", fetchMock);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("AgentRecentSection", () => {
  it("lists the rows in server order with name, directory, size and time", async () => {
    mount();
    await waitFor(() => expect(screen.getAllByTestId("agent-recent-row")).toHaveLength(2));
    const rows = screen.getAllByTestId("agent-recent-row");
    expect(rows.map((r) => within(r).getByText(/\.(txt|md)$/).textContent)).toEqual(["out.txt", "notes.md"]);
    expect(within(rows[0]).getByText("a/b/")).toBeTruthy();
    expect(within(rows[0]).getByText(/12 B/)).toBeTruthy();
    expect(within(rows[1]).getByText(/2\.0 KiB/)).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Recent from the agent" })).toBeTruthy();
    expect(lsCalls()).toBe(1);
  });

  it("Download fetches /file?root=cwd&path=<rel> with the intent header and saves through the anchor", async () => {
    routes = (u) =>
      u.includes("/file?") ? new Response(new Uint8Array([1, 2, 3]), { status: 200, headers: { "Content-Length": "3" } }) : json(200, ANSWER);
    const create = vi.fn(() => "blob:t/1");
    Object.assign(URL, { createObjectURL: create, revokeObjectURL: vi.fn() });
    let saved: HTMLAnchorElement | null = null;
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      saved = this;
    });
    mount();
    await waitFor(() => screen.getAllByTestId("agent-recent-row"));
    fireEvent.click(within(screen.getAllByTestId("agent-recent-row")[0]).getByText("Download"));
    await waitFor(() => expect(click).toHaveBeenCalledTimes(1));
    const call = fetchMock.mock.calls.find((c) => String(c[0]).includes("/file?"))!;
    expect(String(call[0])).toBe("/api/terms/t1/file?root=cwd&path=a%2Fb%2Fout.txt");
    expect((call[1] as RequestInit).headers).toMatchObject({ "X-Kb-Intent": "terminal" });
    expect(create).toHaveBeenCalledTimes(1);
    expect((saved as HTMLAnchorElement | null)?.download).toBe("out.txt");
  });

  it("shows the empty state", async () => {
    routes = () => json(200, { ...ANSWER, entries: [] });
    mount();
    await waitFor(() => expect(screen.getByText("Nothing written since this terminal started")).toBeTruthy());
    expect(screen.queryAllByTestId("agent-recent-row")).toHaveLength(0);
  });

  it("shows an error with Retry, and Retry refetches once", async () => {
    let fail = true;
    routes = () => (fail ? json(500, { detail: "boom" }) : json(200, ANSWER));
    mount();
    await waitFor(() => expect(screen.getByText("Could not list recent files")).toBeTruthy());
    expect(screen.getByText("boom")).toBeTruthy();
    expect(lsCalls()).toBe(1);
    fail = false;
    fireEvent.click(screen.getByText("Retry"));
    await waitFor(() => expect(screen.getAllByTestId("agent-recent-row")).toHaveLength(2));
    expect(lsCalls()).toBe(2);
  });

  it("shows the truncated hint only when the runner said so", async () => {
    routes = () => json(200, { ...ANSWER, truncated: true });
    mount();
    await waitFor(() => expect(screen.getByTestId("agent-recent-truncated")).toBeTruthy());
    cleanup();
    routes = () => json(200, ANSWER);
    mount();
    await waitFor(() => screen.getAllByTestId("agent-recent-row"));
    expect(screen.queryByTestId("agent-recent-truncated")).toBeNull();
  });

  it("an old runner (501 runner-too-old) is a plain status caption: no alert, no Retry, no loop", async () => {
    routes = () => json(501, { type: "urn:kb:errors:terminal-runner-too-old", detail: "update kb-termd" });
    mount();
    const cap = await screen.findByTestId("agent-recent-too-old");
    expect(cap.textContent).toBe("Update the host runner to see recent files");
    expect(cap.getAttribute("role")).toBe("status");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("Retry")).toBeNull();
    expect(screen.queryByTestId("agent-recent-fresh")).toBeNull();
    await act(async () => {
      for (let i = 0; i < 20; i += 1) await Promise.resolve();
    });
    expect(lsCalls()).toBe(1);
  });

  it("Refresh refetches once and nothing polls", async () => {
    mount();
    await waitFor(() => screen.getAllByTestId("agent-recent-row"));
    expect(lsCalls()).toBe(1);
    await act(async () => fireEvent.click(screen.getByTestId("agent-recent-refresh")));
    await waitFor(() => expect(lsCalls()).toBe(2));
    await act(async () => {
      for (let i = 0; i < 20; i += 1) await Promise.resolve();
    });
    expect(lsCalls()).toBe(2);
  });

  it("the caption says how old the listing is and the tick never fetches", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    mount();
    await vi.waitFor(() => expect(screen.getAllByTestId("agent-recent-row")).toHaveLength(2));
    expect(screen.getByTestId("agent-recent-fresh").textContent).toBe("Listed now");
    expect(lsCalls()).toBe(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(FRESH_TICK_MS * 5);
    });
    expect(screen.getByTestId("agent-recent-fresh").textContent).toBe("Listed 2m ago");
    expect(lsCalls()).toBe(1);
  });

  it("renders a hostile name as text and escapes control characters", async () => {
    const hostile = "<img src=x onerror=alert(1)>‮.txt";
    routes = () => json(200, { ...ANSWER, entries: [{ path: hostile, name: hostile, bytes: 1, mtime_unix: 1_700_000_001 }] });
    const { container } = mount();
    await waitFor(() => screen.getAllByTestId("agent-recent-row"));
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("<img src=x onerror=alert(1)>");
    expect(container.textContent).toContain("\\u{202e}");
  });
});
