// @vitest-environment jsdom
// The Worklog over a stubbed daemon: which days it asks for, one row for each conversation with one way to open it,
// the lines that stay closed, the ways to other days, and what it shows when there is nothing to show.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Link, MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import type { ChangesProject, ChangesResponse, ChangesSession } from "../api/changes";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";
import { forgetWorklogSearch } from "../components/worklog/useWorklogSearch";
import { wayBack } from "../lib/foundPlace";
import { installMemStorage } from "../lib/memStorage.testutil";
import { resetSingleKeysForTest, setSingleKeys, useSingleKeyGate } from "../lib/singleKeys";
import { mkWay, ORIGIN_WORDS } from "../lib/sessionWays.testutil";
import { sessionsUrl } from "../lib/sessionsUrl";
import { refreshGroups } from "../terminal/groups/groupMoves";
import { GROUPS_KEY } from "../terminal/groups/groupsApi";
import WorklogRoute from "./worklog";

const m = vi.hoisted(() => ({
  identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null,
  live: [] as unknown[],
  liveLoading: false,
  terms: [] as { term: { id: string; session_id?: string }; ended?: boolean }[],
  needs: 0,
  questions: 0,
  phone: false,
}));
vi.mock("../hooks/useArtifactHost", async (o) => ({
  ...(await o<typeof import("../hooks/useArtifactHost")>()),
  useIdentity: () => m.identity,
}));
vi.mock("../hooks/useLiveSessions", async (o) => ({
  ...(await o<typeof import("../hooks/useLiveSessions")>()),
  useLiveSessions: () => ({ rows: m.live, loading: m.liveLoading, snoozed: new Map() }),
}));
vi.mock("../hooks/useNavState", () => ({ useNavState: () => ({ terminalAdmitted: true, blockedTerms: m.needs }) }));
vi.mock("../hooks/useSlates", async (o) => ({
  ...(await o<typeof import("../hooks/useSlates")>()),
  useSlatesAttention: () => m.questions,
}));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => m.phone, usePhonePanel: () => m.phone }));
vi.mock("../terminal/hub/useSwitchRows", () => ({ useSwitchRows: () => m.terms }));
vi.mock("../terminal/hub/hubActions", async (o) => ({
  ...(await o<typeof import("../terminal/hub/hubActions")>()),
  isEndedRow: (r: { ended?: boolean }) => r.ended === true,
}));

// Noon of a local day, so the day is the same in every zone the tests run in.
const NOON = new Date(2026, 4, 9, 12, 0, 0);
const day = (d: number, h = 0): number => new Date(2026, 4, d, h).getTime() / 1000;

function talk(id: string, over: Partial<ChangesSession> = {}): ChangesSession {
  return {
    kb: "sessions",
    session_id: id,
    display_name: `work on ${id}`,
    harness: "claude",
    started_at: day(8, 9),
    ended_at: day(8, 10),
    started_before_since: false,
    closing: "**It is done.**",
    commits: [],
    commits_total: 0,
    active_secs: 60,
    ...over,
  };
}

function project(label: string, over: Partial<ChangesProject> = {}): ChangesProject {
  return {
    project: `-w-${label}`,
    label,
    source: "derived",
    latest_unix: 1,
    sessions: [talk(`s-${label}`)],
    sessions_total: 1,
    talks_total: 1,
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

const alpha = project("alpha", {
  sessions: [
    talk("s-alpha", {
      commits: [{ kind: "commit", sha: "abc1234def", subject: "keep the rows" }],
      commits_total: 1,
      checks: { passed: 3, failed: 2, unknown: 1 },
    }),
  ],
  sessions_total: 3,
  commit_count: 3,
  written: {
    memories: 1,
    documents: 0,
    items: [{ kb: "memory", id: "m-1", title: "Rows are kept", source_relative: "rows.html", memory: true, at: 1 }],
  },
  short_runs: { total: 2, commits: 2, sessions: [talk("r-1"), talk("r-2")] },
});
const beta = project("beta", { sessions: [talk("s-beta", { harness: "omp" })] });

let asked: string[] = [];
let sent: { url: string; body: string }[] = [];
let reply: (url: string) => Response | Promise<Response>;
const json = (body: unknown): Response => new Response(JSON.stringify(body), { status: 200 });

function Where() {
  useSingleKeyGate();
  const loc = useLocation();
  const navigate = useNavigate();
  return (
    <>
      <output data-testid="where">{loc.pathname + loc.search}</output>
      <button type="button" onClick={() => navigate(-1)}>
        browser back
      </button>
    </>
  );
}

/** The page of a conversation, as far as its arrow back goes. */
function Elsewhere() {
  const back = wayBack(useLocation().state);
  return back === null ? <p>elsewhere</p> : <Link to={back.to} state={back.state}>arrow back</Link>;
}

function mount(path = "/sessions") {
  const qc = new QueryClient({ defaultOptions: { queries: { retryDelay: 0 } } });
  const shown = render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path="/sessions" element={<WorklogRoute />} />
          <Route path="/day" element={<WorklogRoute />} />
          <Route path="*" element={<Elsewhere />} />
        </Routes>
        <Where />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { ...shown, client: qc };
}

const where = (): string | null => screen.getByTestId("where").textContent;
const press = (key: string, el: Element = document.body): void => void fireEvent.keyDown(el, { key });
const group = (id: string): HTMLElement => {
  const g = screen.getAllByTestId("worklog-group").find((x) => x.dataset.project === id);
  if (g === undefined) throw new Error(`no group ${id}`);
  return g;
};
const rowsIn = (el: HTMLElement): HTMLElement[] => within(el).queryAllByTestId("worklog-row");
const open = (el: HTMLElement): void => void fireEvent.click(el.querySelector("summary") as HTMLElement);
const row = (id: string): HTMLElement => {
  const item = screen.getAllByTestId("worklog-item").find((x) => x.dataset.sessionId === id);
  if (item === undefined) throw new Error(`no row ${id}`);
  return item;
};

beforeEach(() => {
  installMemStorage();
  resetSingleKeysForTest();
  forgetWorklogSearch();
  vi.useFakeTimers({ toFake: ["Date"], now: NOON });
  vi.spyOn(console, "warn").mockImplementation(() => {});
  Object.assign(m, { identity: { terminal_admitted: true }, live: [], liveLoading: false, terms: [], needs: 0, questions: 0, phone: false });
  asked = [];
  sent = [];
  reply = () => json(answer([alpha, beta]));
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (/\/api\/terms\/search\/past$|\/api\/sessions\/recollect/.test(url)) {
      sent.push({ url, body: String(init?.body ?? "") });
      return reply(url);
    }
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

describe("the last seven days", () => {
  it("asks once for the seven local days that end today, and says which they are", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    expect(asked).toEqual([`/api/changes?since=${day(3)}&until=${day(10)}&detail=day&fold=short`]);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Worklog");
    expect(screen.getByTestId("worklog-when").textContent).toBe("What was done, May 3 to May 9");
    expect(screen.getByTestId("worklog-days-7").getAttribute("aria-current")).toBe("true");
    expect(document.title).toBe("Worklog \u00b7 kb");
  });

  it("has every project open, each conversation with one link to it and one way to go on", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    expect(screen.getAllByTestId("worklog-group").map((g) => g.dataset.project)).toEqual(["-w-alpha", "-w-beta"]);
    const item = row("s-alpha");
    const links = within(item).getAllByRole("link");
    expect(links.map((a) => a.getAttribute("href"))).toEqual(["/sessions/s-alpha", "/terminals?launch=1&resume=s-alpha"]);
    expect(links[1].textContent).toBe("Go on");
    // Three lines: its name, its last answer as plain words, and the facts. What passed is not one of them.
    expect(links[0].textContent).toContain("work on s-alpha");
    expect(links[0].textContent).toContain("It is done.");
    expect(links[0].textContent).not.toContain("*");
    expect(links[0].textContent).toContain("Friday 10:00 · Claude Code · 1 commit · 2 checks failed");
    expect(links[0].textContent).not.toMatch(/passed|clear end|at work/);
    // The same for the other tool, and a zero is not printed.
    expect(row("s-beta").textContent).toContain("Friday 10:00 · omp");
    expect(row("s-beta").textContent).not.toMatch(/\b0\b/);
    expect(within(row("s-beta")).getByTestId("continue-in-terminal").getAttribute("href")).toBe("/terminals?launch=1&resume=s-beta");
    // Which commits there were, and when kb knows of them, is of one day.
    expect(screen.queryByTestId("worklog-commits")).toBeNull();
    expect(document.body.textContent).not.toContain("kb does not know when they were made");
    expect(screen.queryByRole("button", { name: /fold|open all/i })).toBeNull();
  });

  it.each([
    ["a computer", false],
    ["a phone", true],
  ])("renames a conversation from its row's menu on %s", async (_where, phone) => {
    m.phone = phone;
    const days = globalThis.fetch;
    const put: string[] = [];
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      if (!url.endsWith("/name")) return days(url, init);
      if (init?.method === "PUT") {
        put.push(`${url} ${String(init.body)}`);
        reply = () => json(answer([project("alpha", { sessions: [talk("s-alpha", { display_name: "Garden plan" })] }), beta]));
      }
      return json({ session_id: "s-alpha", name: null });
    });
    mount();
    await screen.findAllByTestId("worklog-group");
    const more = within(row("s-alpha")).getByTestId("worklog-row-menu");
    expect(more.getAttribute("aria-label")).toBe("More for work on s-alpha");
    fireEvent.click(more);
    fireEvent.click(await screen.findByTestId("worklog-rename"));
    const input = await screen.findByLabelText("Name of the session");
    fireEvent.change(input, { target: { value: "Garden plan" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(row("s-alpha").textContent).toContain("Garden plan"));
    expect(put).toEqual(['/api/sessions/s-alpha/name {"name":"Garden plan"}']);
    await waitFor(() => expect(screen.queryByTestId("session-rename-body")).toBeNull());
  });

  it("leads to the terminal a conversation runs in, and says so of one that runs elsewhere", async () => {
    m.live = [{ session_id: "s-beta", source: "hook", place: "outside", state: "working", holder: "agent", blocked: false }];
    reply = () => json(answer([project("alpha", { sessions: [talk("s-alpha", { term: "abc123", live: "working" })] }), beta]));
    mount();
    await screen.findAllByTestId("worklog-group");
    const go = within(row("s-alpha")).getByTestId("continue-in-terminal");
    expect([go.textContent, go.getAttribute("href")]).toEqual(["Open terminal", "/terminals/abc123"]);
    expect(within(row("s-beta")).queryByTestId("continue-in-terminal")).toBeNull();
    expect(within(row("s-beta")).getByTestId("running-elsewhere")).toBeTruthy();
  });

  it("goes on with the whole conversation from a later part of it", async () => {
    m.live = [{ session_id: "whole", source: "hook", place: "outside", state: "working", holder: "agent", blocked: false }];
    reply = () => json(answer([project("alpha", { sessions: [talk("part-2", { conversation: "whole" })] })]));
    mount();
    await screen.findAllByTestId("worklog-group");
    expect(within(row("part-2")).getByTestId("running-elsewhere")).toBeTruthy();
  });

  it("keeps short runs and what was written closed, with nothing in them until they are opened", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    const a = group("-w-alpha");
    expect(rowsIn(a)).toHaveLength(1);
    expect(within(a).getByText("1 conversation, 3 commits")).toBeTruthy();
    const short = within(a).getByTestId("worklog-short");
    expect(short.querySelector("summary")?.textContent).toBe("and 2 short runs, 2 commits");
    open(short);
    expect(rowsIn(short)).toHaveLength(2);
    expect(short.textContent).toContain("Sessions with one request only, often started by another agent.");
    const written = within(a).getByTestId("worklog-written");
    expect(written.querySelector("summary")?.textContent).toBe("1 memory");
    expect(within(written).queryByRole("link")).toBeNull();
    open(written);
    expect(within(written).getByRole("link", { name: "Rows are kept" }).getAttribute("href")).toBe("/a/memory/rows.html");
    open(written);
    expect(within(written).queryByRole("link")).toBeNull();
  });

  it("offers day by day where a project has more than the page lists", async () => {
    reply = () => json(answer([project("alpha", { sessions_total: 44, talks_total: 44 })]));
    mount();
    const more = await screen.findByTestId("worklog-more");
    expect(more.textContent).toContain("43 more conversations.");
    expect(screen.getByTestId("worklog-by-day").getAttribute("href")).toBe("/sessions?days=1&project=-w-alpha");
  });

  it("tells two conversations with one name apart", async () => {
    const twins = [talk("a-111111", { display_name: "tidy up", worktree: "north" }), talk("b-222222", { display_name: "tidy up", worktree: "south" })];
    reply = () => json(answer([project("alpha", { sessions: twins, sessions_total: 2, talks_total: 2 })]));
    mount();
    await screen.findAllByTestId("worklog-group");
    expect(row("a-111111").textContent).toContain("tidy up (north)");
    expect(row("b-222222").textContent).toContain("tidy up (south)");
  });
});

describe("one day", () => {
  it("adds the titles of the commits and what was used of the plan", async () => {
    const tokens = { input: 0, output: 0, cache_read: 0, cache_write: 0, total: 1_200_000 };
    const used = {
      window: "day",
      from: 1,
      as_of: 2,
      provider: null,
      tokens,
      projects: [{ project: "-w-alpha", label: "alpha", sessions: 1, tokens, share_pct: 100, cost_usd: null }],
      sessions: [],
      not_covered: { waiting: 0, no_figures: [], older_left_out: false, unread: 0, workflow_agents_since: null, workflow_agents_waiting: 0 },
    };
    reply = (url) => json(url.includes("usage-by-session") ? used : answer([alpha, beta]));
    mount("/sessions?days=1");
    expect(await screen.findByText(/1\.2 M tokens, 100%/)).toBeTruthy();
    expect(asked).toEqual([
      `/api/changes?since=${day(9)}&until=${day(10)}&detail=day&fold=short`,
      `/api/usage-by-session?window=day&from=${day(9)}&until=${day(10)}`,
    ]);
    expect(screen.getByTestId("worklog-when").textContent).toBe("What was done today");
    const commits = within(group("-w-alpha")).getByTestId("worklog-commits");
    expect(commits.querySelector("summary")?.textContent).toBe("3 commits");
    expect(commits.textContent).not.toContain("keep the rows");
    open(commits);
    expect(commits.textContent).toContain("abc1234");
    expect(commits.textContent).toContain("keep the rows");
    expect(commits.textContent).toContain("2 commits of the short runs");
    expect(commits.textContent).not.toContain("not listed");
    expect(screen.getByTestId("worklog-foot").textContent).toContain("kb does not know when they were made");
  });

  it("asks nothing about the plan for seven days, nor for a caller who may not know", async () => {
    const first = mount();
    await screen.findAllByTestId("worklog-group");
    first.unmount();
    m.identity = { terminal_admitted: false };
    mount("/sessions?days=1");
    await screen.findAllByTestId("worklog-group");
    expect(asked.filter((u) => u.includes("usage-by-session"))).toEqual([]);
  });
});

describe("other days", () => {
  it("goes seven days back and forth with the arrows and the keys, and not past today", async () => {
    mount();
    fireEvent.click(screen.getByTestId("worklog-earlier"));
    expect(where()).toBe("/sessions?d=2026-05-02");
    expect(screen.getByTestId("worklog-when").textContent).toBe("What was done, Apr 26 to May 2");
    press("[");
    expect(where()).toBe("/sessions?d=2026-04-25");
    press("]");
    press("]");
    expect(where()).toBe("/sessions");
    press("]");
    fireEvent.click(screen.getByTestId("worklog-later"));
    expect(where()).toBe("/sessions");
    expect(screen.getByTestId("worklog-later").getAttribute("aria-disabled")).toBe("true");
  });

  it("loses no key pressed before the page is drawn again", () => {
    mount();
    act(() => {
      press("[");
      press("]");
    });
    expect(where()).toBe("/sessions");
    act(() => {
      press("[");
      press("[");
    });
    expect(where()).toBe("/sessions?d=2026-04-25");
    // The browser's own way back is where the next step starts from.
    fireEvent.click(screen.getByText("browser back"));
    expect(where()).toBe("/sessions?d=2026-05-02");
    press("]");
    expect(where()).toBe("/sessions");
  });

  it("goes one day where one day is shown, and never further than today", () => {
    mount("/sessions?days=1&d=2026-05-08");
    press("[");
    expect(where()).toBe("/sessions?days=1&d=2026-05-07");
    press("]");
    press("]");
    expect(where()).toBe("/sessions?days=1");
    cleanup();
    // Seven days that would end after today end today.
    mount("/sessions?d=2026-05-06");
    press("]");
    expect(where()).toBe("/sessions");
    cleanup();
    // A day that has not begun is no day to show.
    mount("/sessions?d=2027-01-01");
    expect(screen.getByTestId("worklog-when").textContent).toBe("What was done, May 3 to May 9");
  });

  it("keeps the last day and the project over the switch", async () => {
    mount("/sessions?d=2026-05-02&project=-w-alpha");
    expect(screen.getByTestId("worklog-days-1").getAttribute("href")).toBe("/sessions?days=1&d=2026-05-02&project=-w-alpha");
    fireEvent.click(await screen.findByTestId("worklog-before"));
    expect(where()).toBe("/sessions?d=2026-04-25&project=-w-alpha");
  });

  it("leaves the keys alone while somebody types, with a modifier, and with single keys off", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    press("[", screen.getByTestId("worklog-search-input"));
    fireEvent.keyDown(document.body, { key: "[", ctrlKey: true });
    act(() => setSingleKeys(false));
    press("[");
    press("j");
    expect(where()).toBe("/sessions");
    expect(document.activeElement).toBe(document.body);
    act(() => setSingleKeys(true));
    press("[");
    expect(where()).toBe("/sessions?d=2026-05-02");
  });
});

describe("one project", () => {
  it("shows only that one, from the answer it already has", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    fireEvent.click(within(screen.getByTestId("worklog-chips")).getByRole("link", { name: "beta" }));
    expect(where()).toBe("/sessions?project=-w-beta");
    expect(screen.getAllByTestId("worklog-group").map((g) => g.dataset.project)).toEqual(["-w-beta"]);
    expect(asked).toHaveLength(1);
    const chips = within(screen.getByTestId("worklog-chips"));
    expect(chips.getByRole("link", { name: "beta" }).getAttribute("aria-current")).toBe("true");
    fireEvent.click(chips.getByRole("link", { name: "All projects" }));
    expect(where()).toBe("/sessions");
  });

  it("asks by name for one that the answer of all projects does not have", async () => {
    reply = (url) => json(url.includes("project=") ? answer([project("gamma")]) : answer([alpha, beta]));
    mount("/sessions?project=gamma");
    await waitFor(() => expect(screen.getAllByTestId("worklog-group").map((g) => g.dataset.project)).toEqual(["-w-gamma"]));
    expect(asked[1]).toBe(`/api/changes?since=${day(3)}&until=${day(10)}&detail=day&fold=short&project=gamma`);
    expect(within(screen.getByTestId("worklog-chips")).getByRole("link", { name: "gamma" }).getAttribute("aria-current")).toBe("true");
  });

  it("keeps the chosen project in view when there are too many for one line", async () => {
    reply = () => json(answer("abcdefghi".split("").map((l) => project(l))));
    mount("/sessions?project=-w-i");
    await screen.findAllByTestId("worklog-group");
    const chips = screen.getByTestId("worklog-chips");
    expect(within(chips).getByRole("link", { name: "i" }).getAttribute("aria-current")).toBe("true");
    fireEvent.click(within(chips).getByRole("button", { name: "3 more projects" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "h" }));
    expect(where()).toBe("/sessions?project=-w-h");
  });
});

describe("when there is nothing to show", () => {
  it("says that nothing was done, with the one way on from there", async () => {
    reply = () => json(answer([]));
    mount();
    expect(await screen.findByRole("heading", { name: "Nothing was done in these 7 days." })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show the 7 days before" }));
    expect(where()).toBe("/sessions?d=2026-05-02");
    cleanup();
    mount("/sessions?days=1");
    expect(await screen.findByRole("heading", { name: "Nothing was done today." })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show the day before" }));
    expect(where()).toBe("/sessions?days=1&d=2026-05-08");
    expect(await screen.findByRole("heading", { name: "Nothing was done on this day." })).toBeTruthy();
  });

  it("offers to try again after a failure, and then shows the days", async () => {
    reply = () => new Response("", { status: 500 });
    mount();
    expect(await screen.findByRole("heading", { name: "Cannot read the worklog" })).toBeTruthy();
    reply = () => json(answer([beta]));
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect((await screen.findAllByTestId("worklog-group")).length).toBe(1);
  });

  it("keeps what it has read when a later read fails, and says of when it is", async () => {
    const qc = new QueryClient({ defaultOptions: { queries: { retryDelay: 0 } } });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/sessions"]}>
          <WorklogRoute />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await screen.findAllByTestId("worklog-group");
    reply = () => new Response("", { status: 500 });
    await act(() => qc.invalidateQueries({ queryKey: ["changes"] }));
    expect((await screen.findByTestId("worklog-stale")).textContent).toContain("Not up to date: this was read at 12:00.");
    expect(screen.getAllByTestId("worklog-group")).toHaveLength(2);
  });

  it("names what could not be read, and what is not on the page", async () => {
    reply = () =>
      json(answer([beta], { projects_total: 3, sessions_scan_capped: true, degraded: [{ kb: "sessions", lane: "commits", error_class: "timeout" }] }));
    mount();
    await screen.findAllByTestId("worklog-group");
    expect(within(screen.getByTestId("worklog-missing")).getByText("kb could not read the commits of sessions.")).toBeTruthy();
    const foot = screen.getByTestId("worklog-foot");
    expect(foot.textContent).toContain("There are more conversations than kb reads at once. The latest are here.");
    expect(foot.textContent).toContain("2 more projects not shown.");
  });

  it("says that a daemon is too old for days instead of showing what is not of them", async () => {
    reply = () => json(answer([beta], { totals: undefined }));
    mount();
    expect(await screen.findByRole("heading", { name: "This daemon does not know days yet" })).toBeTruthy();
    expect(screen.queryByTestId("worklog-group")).toBeNull();
  });
});

describe("the keys", () => {
  it("have one Tab stop, move with the arrows, Home and End, and stay out of the short runs until those have the focus", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    const stops = (): string[] => screen.getAllByTestId("worklog-row").filter((r) => r.tabIndex === 0).map((r) => r.getAttribute("href") ?? "");
    expect(stops()).toEqual(["/sessions/s-alpha"]);
    const first = within(row("s-alpha")).getByTestId("worklog-row");
    act(() => first.focus());
    press("ArrowDown", first);
    expect(document.activeElement).toBe(within(row("s-beta")).getByTestId("worklog-row"));
    expect(stops()).toEqual(["/sessions/s-beta"]);
    press("Home", document.activeElement as Element);
    expect(document.activeElement).toBe(first);
    press("End", first);
    expect(document.activeElement).toBe(within(row("s-beta")).getByTestId("worklog-row"));
    open(screen.getByTestId("worklog-short"));
    expect(stops()).toEqual(["/sessions/r-1", "/sessions/s-beta"]);
    const run = within(row("r-1")).getByTestId("worklog-row");
    act(() => run.focus());
    press("End", run);
    expect(document.activeElement).toBe(within(row("r-2")).getByTestId("worklog-row"));
  });

  it("j and k go from row to row from anywhere on the page", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    press("j");
    expect(document.activeElement?.getAttribute("href")).toBe("/sessions/s-alpha");
    press("j", document.activeElement as Element);
    expect(document.activeElement?.getAttribute("href")).toBe("/sessions/s-beta");
    press("j", document.activeElement as Element);
    expect(document.activeElement?.getAttribute("href")).toBe("/sessions/s-beta");
    press("k", document.activeElement as Element);
    expect(document.activeElement?.getAttribute("href")).toBe("/sessions/s-alpha");
  });
});

describe("the search", () => {
  const ask = (text: string): void => {
    fireEvent.change(screen.getByTestId("worklog-search-input"), { target: { value: text } });
    fireEvent.submit(screen.getByRole("search", { name: "Search past conversations" }));
  };
  const past = {
    schema: "x",
    more: false,
    partial: false,
    sessions: [{ session_id: "s-old", kb: "sessions", title: "an old one", project: "alpha", harness: "omp", ended_unix: day(1), open_term: null, lines: [{ turn: "t-0a1b2c3d4e5f", role: "user", text: "keep the rows" }] }],
  };

  it("asks on Enter only, in the body and never in the address, and shows what it found in place of the days", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    reply = () => json(past);
    fireEvent.change(screen.getByTestId("worklog-search-input"), { target: { value: "rows" } });
    expect(sent).toEqual([]);
    ask("rows");
    expect(await screen.findByText("Found in 1 past conversation.")).toBeTruthy();
    expect(sent).toEqual([{ url: "/api/terms/search/past", body: JSON.stringify({ text: "rows" }) }]);
    expect(where()).toBe("/sessions");
    expect(screen.queryByTestId("worklog-group")).toBeNull();
    expect(screen.getByTestId("hub-past-line").getAttribute("href")).toBe("/sessions/s-old#t-0a1b2c3d4e5f");
    // Emptied, the days are there again.
    fireEvent.change(screen.getByTestId("worklog-search-input"), { target: { value: "" } });
    expect(screen.getAllByTestId("worklog-group")).toHaveLength(2);
  });

  it("asks by itself for the words of the address", async () => {
    reply = (url) => json(url.includes("search") ? past : answer([alpha]));
    mount(sessionsUrl({ q: "rows" }));
    expect(await screen.findByText("Found in 1 past conversation.")).toBeTruthy();
    expect(sent).toHaveLength(1);
  });

  it("has the same answer again after Back from a found conversation", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    reply = () => json(past);
    ask("rows");
    fireEvent.click(await screen.findByTestId("hub-past-title"));
    expect(where()).toBe("/sessions/s-old");
    fireEvent.click(screen.getByRole("button", { name: "browser back" }));
    expect(await screen.findByText("Found in 1 past conversation.")).toBeTruthy();
    expect((screen.getByTestId("worklog-search-input") as HTMLInputElement).value).toBe("rows");
    expect(sent).toHaveLength(1);
  });

  it.each([
    ["with terminals", true, "hub-past-line"],
    ["without terminals", false, "worklog-saved"],
  ])("has it again after the arrow back of that page too, %s, and asks nothing a second time", async (_who, admitted, testid) => {
    m.identity = { terminal_admitted: admitted };
    mount("/sessions?project=-w-alpha");
    await screen.findAllByTestId("worklog-group");
    const days = reply;
    reply = (url) =>
      /search|recollect/.test(url) ? json(admitted ? past : { sessions: [{ session_id: "s-old", kb: "sessions", display_name: "an old one", started_at: day(1), score: 1, harness: "omp", summary: "keep the rows" }] }) : days(url);
    ask("rows");
    const found = await screen.findByTestId(testid);
    // Twice: the way back is itself an entry that the next one leads to.
    for (const el of [found, null]) {
      const at = el ?? screen.getByTestId(testid);
      fireEvent.click(at.tagName === "A" ? at : within(at).getByRole("link"));
      expect(where()).toBe("/sessions/s-old");
      fireEvent.click(screen.getByRole("link", { name: "arrow back" }));
      expect(where()).toBe("/sessions?project=-w-alpha");
      expect((screen.getByTestId("worklog-search-input") as HTMLInputElement).value).toBe("rows");
      expect(screen.getByTestId(testid)).toBeTruthy();
    }
    expect(sent).toHaveLength(1);
  });

  it("says why it found nothing: too short, nothing there, not answered", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    ask("r");
    expect(screen.getByTestId("worklog-found-note").textContent).toBe("Type at least 2 characters.");
    expect(sent).toEqual([]);
    reply = () => json({ ...past, sessions: [] });
    ask("rows");
    expect(await screen.findByText("Nothing found in past conversations.")).toBeTruthy();
    reply = () => new Response("", { status: 500 });
    ask("rows");
    expect(await screen.findByText("The search in past conversations did not work. Try again.")).toBeTruthy();
  });

  it("for a caller without terminals searches the saved sessions, and offers no way to go on", async () => {
    m.identity = { terminal_admitted: false };
    mount();
    await screen.findAllByTestId("worklog-group");
    const days = globalThis.fetch;
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) =>
      url.includes("/api/sessions?") ? new Response("", { status: 500 }) : days(url, init),
    );
    reply = () => json({ sessions: [{ session_id: "s-old", kb: "sessions", display_name: "an old one", started_at: day(1), score: 1, harness: "omp", summary: "keep the rows" }] });
    ask("rows");
    const found = await screen.findByTestId("worklog-saved");
    expect(within(found).getByRole("link").getAttribute("href")).toBe("/sessions/s-old");
    expect(sent[0].url).toContain("/api/sessions/recollect");
    expect(screen.queryByText("Go on")).toBeNull();
    // The names could not be asked for.
    expect(screen.getByTestId("worklog-found-note").textContent).toBe("Found in 1 past conversation. Not finished: some could not be searched.");
  });

  it("for a caller without terminals finds a session by the name a person gave it, first and once", async () => {
    m.identity = { terminal_admitted: false };
    mount();
    await screen.findAllByTestId("worklog-group");
    const hit = (session_id: string, display_name: string, more = {}) => ({ session_id, kb: "sessions", display_name, started_at: day(1), harness: "omp", ...more });
    const days = globalThis.fetch;
    let more = {};
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) =>
      url.includes("/api/sessions?")
        ? json({ sessions: [hit("s-plain", "garden"), hit("s-named", "Garden plan", { given_name: "Garden plan" })], ...more })
        : days(url, init),
    );
    reply = () => json({ sessions: [hit("s-about", "about gardens"), hit("s-named", "Garden plan")] });
    ask("garden");
    await screen.findAllByTestId("worklog-saved");
    expect(screen.getAllByTestId("worklog-saved").map((s) => s.dataset.session)).toEqual(["s-named", "s-about"]);
    expect(screen.getByTestId("worklog-found-note").textContent).toBe("Found in 2 past conversations.");
    // More sessions have the words than were looked through: one of them may have the name.
    more = { next_cursor: 1, next_cursor_id: "x" };
    ask("gardens");
    await waitFor(() => expect(screen.getByTestId("worklog-found-note").textContent).toBe("Found in 2 past conversations. Not finished: some could not be searched."));
  });
});

describe("what runs now", () => {
  const live = (sid: string, over: Partial<LiveStatusRow> = {}): LiveStatusRow =>
    ({
      session_id: sid,
      harness: "claude",
      holder: "agent",
      state: "working",
      source: "hook",
      confidence: "observed",
      since_unix: day(9),
      since_secs: 60,
      resume: "",
      blocked: false,
      name: `Name ${sid}`,
      ...over,
    }) as LiveStatusRow;

  it("is one line that leads to the terminals, and is not there when nothing runs", async () => {
    m.terms = [{ term: { id: "t1" } }, { term: { id: "t2" } }, { term: { id: "t3" }, ended: true }];
    m.needs = 1;
    const first = mount();
    const line = screen.getByTestId("worklog-now");
    expect([line.textContent, line.getAttribute("href")]).toEqual(["2 running now, 1 needs you", "/terminals"]);
    expect(screen.queryByTestId("worklog-boards")).toBeNull();
    expect(screen.queryByTestId("hub-elsewhere")).toBeNull();
    first.unmount();
    m.terms = [];
    m.needs = 0;
    mount();
    expect(screen.queryByTestId("worklog-now")).toBeNull();
    await screen.findAllByTestId("worklog-group");
  });

  it("on a phone stands in the head, and no row is kept for it when nothing runs", async () => {
    m.phone = true;
    m.terms = [{ term: { id: "t1" } }];
    const first = mount();
    expect(screen.getByTestId("worklog-now").closest(".kb-pagehead")).not.toBeNull();
    expect(document.querySelector(".kb-wlog__tools")).toBeNull();
    first.unmount();
    m.terms = [];
    mount();
    await screen.findAllByTestId("worklog-group");
    expect(document.querySelector(".kb-wlog__tools, .kb-wlog__aside")).toBeNull();
    // Without terminals the ways to the boards are always there, on a row of their own.
    cleanup();
    m.identity = { terminal_admitted: false };
    mount();
    expect(screen.getByTestId("worklog-boards").closest(".kb-wlog__aside")).not.toBeNull();
  });

  it("is the list itself at the top for a caller without terminals, with the boards and the questions on them", async () => {
    m.identity = { terminal_admitted: false };
    m.questions = 2;
    m.live = [live("out", { blocked: true })];
    mount();
    await screen.findAllByTestId("worklog-group");
    const list = screen.getByTestId("hub-elsewhere") as HTMLDetailsElement;
    expect([list.id, list.open]).toEqual(["running-elsewhere", true]);
    expect(within(list).getByText("Name out")).toBeTruthy();
    // It stands before the days.
    expect(list.compareDocumentPosition(group("-w-alpha")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const boards = within(screen.getByTestId("worklog-boards"));
    expect(boards.getByRole("link", { name: "Boards" }).getAttribute("href")).toBe("/slates");
    expect(boards.getByRole("link", { name: "2 questions for you" }).getAttribute("href")).toBe("/slates");
    expect(screen.queryByTestId("continue-in-terminal")).toBeNull();
    expect(screen.queryByTestId("worklog-now")).toBeNull();
  });

  it("without terminals keeps the days back for a moment while it is not known what runs, so that nothing is pushed down", async () => {
    m.identity = { terminal_admitted: false };
    m.liveLoading = true;
    mount();
    await waitFor(() => expect(asked).toHaveLength(1));
    await act(() => new Promise((r) => setTimeout(r, 50)));
    expect(screen.queryByTestId("worklog-group")).toBeNull();
    // Not for ever.
    expect((await screen.findAllByTestId("worklog-group", undefined, { timeout: 3_000 })).length).toBe(2);
  });

  it("with terminals does not wait for it: its line has its room", async () => {
    m.liveLoading = true;
    mount();
    await waitFor(() => expect(asked).toHaveLength(1));
    await act(() => new Promise((r) => setTimeout(r, 50)));
    expect(screen.getAllByTestId("worklog-group")).toHaveLength(2);
  });

  it("says nothing of now until it is known who asks", () => {
    m.identity = null;
    m.live = [live("out")];
    mount();
    expect(screen.queryByTestId("hub-elsewhere")).toBeNull();
    expect(screen.queryByTestId("worklog-boards")).toBeNull();
    expect(screen.queryByTestId("worklog-now")).toBeNull();
  });
});

describe("the head", () => {
  it("copies the days as text from the menu, with what the page has no room for", async () => {
    const written: string[] = [];
    const writeText = async (t: string): Promise<void> => void written.push(t);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    mount();
    await screen.findAllByTestId("worklog-group");
    fireEvent.click(screen.getByTestId("worklog-menu"));
    fireEvent.click(screen.getByTestId("worklog-copy"));
    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]).toContain("## alpha\n");
    expect(written[0]).toContain("3 checks passed, 2 failed, 1 without a clear end");
    expect(written[0]).toContain("2 short runs, 2 commits:");
    Reflect.deleteProperty(navigator, "clipboard");
  });

  it("has no filled button, and five controls or fewer before the first row", async () => {
    mount();
    await screen.findAllByTestId("worklog-group");
    const view = screen.getByTestId("worklog-view");
    expect(view.querySelector(".btn--primary, .kb-btn--primary, [data-variant='primary']")).toBeNull();
    const first = screen.getAllByTestId("worklog-row")[0];
    // The switch, the two arrows and the row of chips are one each.
    const one = (el: Element): Element =>
      el.closest('[data-testid="worklog-switch"], [data-testid="worklog-chips"], form') ??
      (el.matches('[data-testid="worklog-earlier"], [data-testid="worklog-later"]') ? screen.getByTestId("worklog-earlier") : el);
    const before = [...view.querySelectorAll("a, button, input")].filter(
      (el) => first.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_PRECEDING && el.closest("h2") === null,
    );
    expect(new Set(before.map(one)).size).toBeLessThanOrEqual(5);
  });

  it("on a phone has the search behind an icon, and its words go away with it", async () => {
    m.phone = true;
    mount();
    await screen.findAllByTestId("worklog-group");
    const toggle = screen.getByRole("button", { name: "Search past conversations" });
    expect(screen.queryByTestId("worklog-search-input")).toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    fireEvent.change(screen.getByTestId("worklog-search-input"), { target: { value: "r" } });
    fireEvent.submit(screen.getByRole("search"));
    expect(screen.queryByTestId("worklog-group")).toBeNull();
    fireEvent.click(toggle);
    expect(screen.queryByTestId("worklog-search-input")).toBeNull();
    expect(screen.getAllByTestId("worklog-group")).toHaveLength(2);
  });
});

describe("the addresses of the pages that were here before", () => {
  it.each([
    ["/day", "/sessions?days=1"],
    ["/day?d=2026-05-01", "/sessions?d=2026-05-01&days=1"],
    ["/sessions?focus=s-1", "/sessions/s-1"],
    ["/sessions?folder=%2Fw%2Falpha", "/sessions?project=alpha"],
    ["/sessions?term=abc234", "/terminals/abc234"],
  ])("%s leads to %s", (from, to) => {
    mount(from);
    expect(where()).toBe(to);
  });
});

describe("the ways of one conversation", () => {
  const family = { family: "s-first", way_count: 2 };
  const two = project("fonts", {
    sessions: [
      talk("s-2", { ...family, display_name: "Reader fonts, way 2", ended_at: day(8, 14), origin: mkWay() }),
      talk("s-other"),
      talk("s-first", { ...family, display_name: "Reader fonts" }),
    ],
    sessions_total: 3,
    talks_total: 3,
  });
  const names = (): (string | undefined)[] => screen.getAllByTestId("worklog-row").map((r) => r.querySelector(".kb-wlog__name")?.textContent ?? undefined);

  it("are one closed row in the place of the newest; a press opens it, a second one closes it", async () => {
    reply = () => json(answer([two]));
    mount();
    const press = await screen.findByTestId("worklog-family-row");
    expect(press.querySelector(".kb-wlog__name")?.textContent).toBe("Reader fonts");
    expect(press.querySelector(".kb-wlog__facts")?.textContent).toMatch(/^\s*2 ways \u00b7 Friday /);
    expect(press.getAttribute("aria-expanded")).toBe("false");
    expect(names()).toEqual(["work on s-other"]);
    expect(press.compareDocumentPosition(row("s-other")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(group("-w-fonts")).getByText(/2 conversations/)).toBeTruthy();
    fireEvent.click(press);
    expect(names()).toEqual(["Reader fonts, way 2", "Reader fonts", "work on s-other"]);
    expect(row("s-2").querySelector(".kb-wlog__facts")?.textContent).toContain("parts at message 12");
    fireEvent.click(press);
    expect(names()).toEqual(["work on s-other"]);
  });

  it("a closed one holds the page's Tab stop, and the arrows pass over it", async () => {
    reply = () => json(answer([two]));
    mount();
    const first = await screen.findByTestId("worklog-family-row");
    expect(first.tabIndex).toBe(0);
    first.focus();
    fireEvent.keyDown(first, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByTestId("worklog-row"));
  });

  it("one that is alone in these days says where it came from", async () => {
    reply = () => json(answer([project("fonts", { sessions: [talk("s-2", { ...family, origin: mkWay() })] })]));
    mount();
    await screen.findByTestId("worklog-row");
    expect(screen.queryByTestId("worklog-family")).toBeNull();
    expect(row("s-2").textContent).toContain(ORIGIN_WORDS);
  });
});

describe("a named group", () => {
  const named = (id: string, name: string, closed_unix?: number) => ({ id, name, created_unix: 1, used_unix: 1, closed_unix, kept: true, heading: true });
  const saved = (session_id: string) => ({ kb: "sessions", session_id, display_name: `work on ${session_id}`, harness: "omp", started_at: day(1), ended_at: day(1, 1), folder: "alpha" });
  let groups = [named("g1", "Corpora"), named("g2", "Reader fonts", 5)];
  let listed: string[] = [];
  let patched: string[] = [];
  beforeEach(() => {
    groups = [named("g1", "Corpora"), named("g2", "Reader fonts", 5)];
    listed = [];
    patched = [];
    const days = globalThis.fetch;
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      if (init?.method === "PATCH") {
        patched.push(`${url} ${String(init.body)}`);
        groups = [named("g1", "Corpora"), named("g2", "Reader fonts")];
        return json({ rev: 2 });
      }
      if (url.endsWith("/api/groups")) return json({ rev: 1, groups });
      if (url.includes("/api/sessions?")) {
        listed.push(url);
        if (url.includes("group=gone")) return new Response("", { status: 404 });
        if (url.includes("cursor=")) return json({ sessions: [saved("older")] });
        return json({ sessions: [saved("newer")], next_cursor: 7, next_cursor_id: "a" });
      }
      return days(url, init);
    });
  });

  it("is one control, with the open groups before the closed ones, and leads to the group's address", async () => {
    mount();
    fireEvent.click(await screen.findByTestId("worklog-group-pick"));
    expect(screen.getByTestId("worklog-group-pick").textContent).toBe("Group: all");
    expect(screen.getAllByTestId("worklog-group-choice").map((c) => c.textContent)).toEqual(["Corpora", "Reader fonts"]);
    fireEvent.click(screen.getAllByTestId("worklog-group-choice")[0]);
    expect(where()).toBe("/sessions?group=g1");
    expect((await screen.findByTestId("worklog-named")).dataset.group).toBe("g1");
  });

  it("has its choices in a sheet outside the scrolling strip on a phone, where a menu would be cut off", async () => {
    m.phone = true;
    mount();
    fireEvent.click(await screen.findByTestId("worklog-group-pick"));
    const choices = await screen.findAllByTestId("worklog-group-choice");
    expect(choices.map((c) => c.textContent)).toEqual(["Corpora", "Reader fonts"]);
    expect(choices.every((c) => c.closest(".kb-hub__filters") === null)).toBe(true);
    fireEvent.click(choices[1]);
    expect(where()).toBe("/sessions?group=g2");
    await screen.findByTestId("worklog-named");
    expect(screen.queryAllByTestId("worklog-group-choice")).toHaveLength(0);
  });

  it("does not move its rows when an agent joins the group, and reads them again after a move made here", async () => {
    const { client } = mount("/sessions?group=g1");
    await screen.findByTestId("worklog-item");
    // What `groups.changed` does.
    await act(() => client.invalidateQueries({ queryKey: GROUPS_KEY }));
    expect(listed).toHaveLength(1);
    act(() => refreshGroups(client));
    await waitFor(() => expect(listed).toHaveLength(2));
  });

  it("says when each one started, which is the order of the list", async () => {
    mount("/sessions?group=g1");
    await screen.findByTestId("worklog-item");
    expect(row("newer").textContent).toContain("alpha · omp · started 8d ago");
  });

  it("lists its sessions of any day in the daemon's order, the older ones on one press, and asks for no days", async () => {
    mount("/sessions?group=g1");
    await screen.findByTestId("worklog-item");
    expect(listed).toEqual(["/api/sessions?limit=20&group=g1"]);
    expect(asked).toEqual([]);
    expect(screen.queryByTestId("worklog-switch")).toBeNull();
    expect(screen.queryByTestId("worklog-group-open")).toBeNull();
    fireEvent.click(screen.getByTestId("worklog-group-more"));
    await waitFor(() => expect(screen.getAllByTestId("worklog-item").map((i) => i.dataset.sessionId)).toEqual(["newer", "older"]));
    expect(within(row("newer")).getByTestId("continue-in-terminal")).toBeTruthy();
  });

  it("folds the ways of one conversation too, and a side question is no row", async () => {
    const all = globalThis.fetch;
    const family = { family: "s-first", way_count: 2 };
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) =>
      url.includes("/api/sessions?")
        ? json({ sessions: [{ ...saved("s-2"), ...family, origin: mkWay() }, { ...saved("s-q"), ...family, aside: true }, { ...saved("s-first"), ...family }] })
        : all(url, init),
    );
    mount("/sessions?group=g1");
    const press = await screen.findByTestId("worklog-family-row");
    expect(press.textContent).toContain("work on s-first");
    expect(press.textContent).toContain("2 ways");
    expect(screen.queryAllByTestId("worklog-row")).toHaveLength(0);
    fireEvent.click(press);
    expect(screen.getAllByTestId("worklog-item").map((i) => i.dataset.sessionId)).toEqual(["s-2", "s-first"]);
    expect(row("s-2").textContent).toContain("parts at message 12");
  });

  it("opens a closed one again", async () => {
    mount("/sessions?group=g2");
    fireEvent.click(await screen.findByTestId("worklog-group-open"));
    await waitFor(() => expect(screen.queryByTestId("worklog-group-open")).toBeNull());
    expect(patched).toEqual(['/api/groups/g2 {"open":true}']);
  });

  it("says so when the group is gone", async () => {
    mount("/sessions?group=gone");
    expect(await screen.findByRole("heading", { name: "This group is not there any more." })).toBeTruthy();
  });

  it("is not there for a daemon without groups: the days are shown", async () => {
    const all = globalThis.fetch;
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => (url.endsWith("/api/groups") ? new Response("", { status: 404 }) : all(url, init)));
    mount("/sessions?group=g1");
    expect((await screen.findAllByTestId("worklog-group")).length).toBe(2);
    expect(screen.queryByTestId("worklog-group-pick")).toBeNull();
    expect(listed).toEqual([]);
  });
});
