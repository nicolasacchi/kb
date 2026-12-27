// @vitest-environment jsdom
// The Day page over a stubbed daemon: which two instants it asks for, what is folded, the ways to another
// day, and what it shows when there is no day to show.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import type { ChangesProject, ChangesResponse } from "../api/changes";
import { installMemStorage } from "../lib/memStorage.testutil";
import { resetSingleKeysForTest, setSingleKeys, useSingleKeyGate } from "../lib/singleKeys";
import DayRoute from "./day";

const m = vi.hoisted(() => ({ admitted: false }));
vi.mock("../hooks/useArtifactHost", async (o) => ({
  ...(await o<typeof import("../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: m.admitted }),
}));

// Noon of a local day, so the day is the same in every zone the tests run in.
const NOON = new Date(2026, 4, 2, 12, 0, 0);
const start = (day: number): number => new Date(2026, 4, day).getTime() / 1000;

function project(label: string, over: Partial<ChangesProject> = {}): ChangesProject {
  return {
    project: `-w-${label}`,
    label,
    source: "derived",
    latest_unix: 1,
    sessions: [
      {
        kb: "sessions",
        session_id: `s-${label}`,
        display_name: `work on ${label}`,
        harness: "claude",
        started_at: 1,
        ended_at: 2,
        started_before_since: false,
        closing: "It is done.",
        commits: [],
        commits_total: 0,
        active_secs: 60,
      },
    ],
    sessions_total: 1,
    sessions_truncated: false,
    commit_count: 0,
    ...over,
  };
}

function answer(projects: ChangesProject[], over: Partial<ChangesResponse> = {}): ChangesResponse {
  return {
    since_unix: 1,
    to_unix: 2,
    window_clamped: false,
    projects,
    projects_total: projects.length,
    projects_truncated: false,
    sessions_scan_capped: false,
    trivial_sessions_hidden: 0,
    totals: {
      projects: projects.length,
      conversations: projects.length,
      commits: 0,
      checks: { passed: 0, failed: 0, unknown: 0 },
      active_secs: 60,
      active_is_most: false,
      waiting: 0,
    },
    ...over,
  };
}

const failing = project("alpha", { checks: { passed: 1, failed: 2, unknown: 0 } });
const quiet = project("beta");

let asked: string[] = [];
let reply: (url: string) => Response;
const json = (body: unknown): Response => new Response(JSON.stringify(body), { status: 200 });

function Where() {
  useSingleKeyGate();
  const loc = useLocation();
  return <output data-testid="where">{loc.pathname + loc.search}</output>;
}

function mount(path = "/day") {
  const qc = new QueryClient({ defaultOptions: { queries: { retryDelay: 0 } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <DayRoute />
        <Where />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const where = (): string | null => screen.getByTestId("where").textContent;
const press = (key: string, el: Element = document.body): void => void fireEvent.keyDown(el, { key });
const fold = (name: RegExp): HTMLElement => screen.getByRole("button", { name });

beforeEach(() => {
  installMemStorage();
  resetSingleKeysForTest();
  vi.useFakeTimers({ toFake: ["Date"], now: NOON });
  vi.spyOn(console, "warn").mockImplementation(() => {});
  m.admitted = false;
  asked = [];
  reply = () => json(answer([failing, quiet]));
  vi.stubGlobal("fetch", async (url: string) => {
    // The shell's own reads are not what is looked at here.
    if (!/\/api\/(changes|usage-by-session)\?/.test(url)) return new Response("", { status: 404 });
    asked.push(url);
    return reply(url);
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the Day page", () => {
  it("asks for the two ends of the local day and opens only what failed or waits", async () => {
    mount();
    const alpha = await screen.findByRole("button", { name: /^alpha/ });
    expect(asked).toEqual([`/api/changes?since=${start(2)}&until=${start(3)}&detail=day`]);
    expect(alpha.getAttribute("aria-expanded")).toBe("true");
    expect(fold(/^beta/).getAttribute("aria-expanded")).toBe("false");
    expect(screen.getByRole("link", { name: "work on alpha" }).getAttribute("href")).toBe("/sessions/s-alpha");
    expect(screen.queryByRole("link", { name: "work on beta" })).toBeNull();
    fireEvent.click(fold(/^beta/));
    expect(screen.getByRole("link", { name: "work on beta" })).toBeTruthy();
    fireEvent.click(fold(/^Fold all/));
    expect(screen.queryByTestId("day-conversation")).toBeNull();
    expect(document.title).toBe("Day \u00b7 kb");
  });

  it("goes to the day before, back to today and no further", async () => {
    mount("/day?d=2026-05-01");
    await screen.findByRole("button", { name: /^alpha/ });
    expect(asked[0]).toBe(`/api/changes?since=${start(1)}&until=${start(2)}&detail=day`);
    press("[");
    expect(where()).toBe("/day?d=2026-04-30");
    press("]");
    press("]");
    expect(where()).toBe("/day");
    press("]");
    fireEvent.click(screen.getByTestId("day-next"));
    expect(where()).toBe("/day");
    expect(screen.getByTestId("day-next").getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(screen.getByTestId("day-prev"));
    expect(where()).toBe("/day?d=2026-05-01");
    fireEvent.click(screen.getByTestId("day-today"));
    expect(where()).toBe("/day");
  });

  it("leaves the keys alone while somebody types, with a modifier, and with single keys off", () => {
    mount();
    const field = document.body.appendChild(document.createElement("input"));
    press("[", field);
    fireEvent.keyDown(document.body, { key: "[", ctrlKey: true });
    act(() => setSingleKeys(false));
    press("[");
    expect(where()).toBe("/day");
    act(() => setSingleKeys(true));
    press("[");
    expect(where()).toBe("/day?d=2026-05-01");
    field.remove();
  });

  it("does not ask for a day ahead", () => {
    mount("/day?d=2026-05-03");
    expect(screen.getByRole("heading", { name: "This day has not begun" })).toBeTruthy();
    expect(asked).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Go to today" }));
    expect(where()).toBe("/day");
  });

  it("says that nothing was recorded, and that a daemon is too old for days", async () => {
    reply = () => json(answer([]));
    const first = mount("/day?d=2026-05-01");
    expect(await screen.findByRole("heading", { name: "Nothing recorded on this day" })).toBeTruthy();
    first.unmount();
    reply = () => json(answer([quiet], { totals: undefined }));
    mount("/day?d=2026-05-01");
    expect(await screen.findByRole("heading", { name: "This daemon does not know days yet" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^beta/ })).toBeNull();
  });

  it("offers to try again after a failure, and then shows the day", async () => {
    reply = () => new Response("", { status: 500 });
    mount();
    expect(await screen.findByRole("heading", { name: "Cannot read this day" })).toBeTruthy();
    reply = () => json(answer([quiet]));
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    // The only project of a day is open.
    expect((await screen.findByRole("button", { name: /^beta/ })).getAttribute("aria-expanded")).toBe("true");
  });

  it("names what could not be read beside what could", async () => {
    reply = () => json(answer([quiet], { degraded: [{ kb: "sessions", lane: "commits", error_class: "timeout" }] }));
    mount();
    await screen.findByRole("button", { name: /^beta/ });
    expect(within(screen.getByTestId("day-notes")).getByText("kb could not read the commits of sessions.")).toBeTruthy();
  });

  it("links what waits to the terminal it waits in, else to its slate", async () => {
    const waits = project("alpha", {
      waiting: {
        asks: [{ slug: "alpha", seq: 7, line: "Which tree?", who: "omp/ab12", at: 1 }],
        asks_total: 1,
        sessions: [{ session_id: "s-x", name: "ask me", harness: "omp", question: "Which branch?", term: "abc123" }],
      },
    });
    waits.sessions[0] = { ...waits.sessions[0], live: "working", term: "def456" };
    reply = () => json(answer([waits]));
    mount();
    expect((await screen.findByRole("link", { name: "Which branch?" })).getAttribute("href")).toBe("/terminals/abc123");
    expect(screen.getByRole("link", { name: "Which tree?" }).getAttribute("href")).toBe("/slates/alpha");
    expect(screen.getByRole("link", { name: "Terminal of work on alpha" }).getAttribute("href")).toBe("/terminals/def456");
  });

  it("says the working copy beside the title, and not in the name of the link", async () => {
    const copies = project("alpha");
    copies.sessions = [
      { ...copies.sessions[0], worktree: "tell" },
      { ...copies.sessions[0], session_id: "s-2", display_name: "plain work" },
    ];
    reply = () => json(answer([copies]));
    mount();
    const link = await screen.findByRole("link", { name: "work on alpha" });
    expect(link.parentElement?.querySelector(".kb-day__copy")?.textContent).toBe("tell");
    const plain = screen.getByRole("link", { name: "plain work" });
    expect(plain.parentElement?.querySelector(".kb-day__copy")).toBeNull();
  });

  it("asks what the projects used of the plan only for a caller who may know", async () => {
    const tokens = { input: 0, output: 0, cache_read: 0, cache_write: 0, total: 1_200_000 };
    const used = {
      window: "day",
      from: 1,
      as_of: 2,
      provider: null,
      tokens,
      projects: [{ project: "-w-beta", label: "beta", sessions: 1, tokens, share_pct: 100, cost_usd: null }],
      sessions: [],
    };
    reply = (url) => json(url.includes("usage-by-session") ? used : answer([quiet]));
    const first = mount();
    await screen.findByRole("button", { name: /^beta/ });
    expect(asked).toHaveLength(1);
    first.unmount();
    m.admitted = true;
    mount();
    expect(await screen.findByRole("button", { name: /1\.2 M tokens, 100%/ })).toBeTruthy();
    expect(asked).toContain(`/api/usage-by-session?window=day&from=${start(2)}&until=${start(3)}`);
  });

  it("copies the day as Markdown", async () => {
    const written: string[] = [];
    const writeText = async (t: string): Promise<void> => void written.push(t);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    mount("/day?d=2026-05-01");
    await screen.findByRole("button", { name: /^alpha/ });
    fireEvent.click(screen.getByTestId("day-copy"));
    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]).toContain("## alpha\n");
    expect(written[0]).toContain("- **work on beta** (Claude Code, ");
    Reflect.deleteProperty(navigator, "clipboard");
  });
});
