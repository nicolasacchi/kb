// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

import { ChecksSection } from "../../../components/sessions/ChecksSection";
import { ChangesRail } from "./ChangesRail";
import { chooseCopy } from "../../changesview/copies";
import { composeHere } from "../../composeHere";
import { TermRailContext } from "../context";
import { fileDiffOptions } from "./useFileDiff";

vi.mock("../../hub/useSwitchRows", () => ({ useSwitchRows: () => [] }));

const NOW = 1_700_000_000;
const SID = "sid-1";
const CODE = "https://code.test";

type Detail = Record<string, unknown>;
interface World {
  card: Record<string, unknown> | number;
  detail: Detail | null;
  files: unknown[];
  commits: unknown[];
  codeUrl: string | null;
  codeRepos: Record<string, string>;
  lane: unknown;
  fetched: string[];
  /** CHGDIFF: the scripted `/diff` answer and the requests it received. */
  diff: { status: number; body: unknown };
  diffReqs: { url: string; headers: Record<string, string> }[];
  /** The scripted answers of `/copies` and `/changes`, and what was asked of the latter. */
  copies: unknown;
  changes: (u: URL) => { status: number; body: unknown };
  changesReqs: string[];
  /** What was written in the folder; null: not known. */
  recent: unknown;
}

const detailBase = (over: Detail = {}): Detail => ({
  id: "a1",
  kb: "mem",
  artifact_id: "a1",
  session_id: SID,
  started_at: NOW - 900,
  ended_at: NOW - 300,
  source_relative: "sessions/x.html",
  memory_ids: [],
  segment_chain: [],
  continued_in: [],
  checks: [
    { label: "tests", cmd: "just ci", runners: [], outcome: "pass", text: "passed", after_last_edit: true },
  ],
  evidence: { verdict: "verified", phrase: "Verified: tests passed after the last edit", checks_total: 1, checks_after_edit: 1, edits_ignored: 0, uncommitted: false },
  ...over,
});

const FILES = [
  { path: "src/a.ts", basename: "a.ts", action: "edit", in_corpus: false, via_subagent: false },
  { path: "docs/<script>x.md", basename: "<script>x.md", action: "write", in_corpus: true, kb: "mem", source_relative: "docs/n.md", via_subagent: true },
  { path: "src/r.ts", basename: "r.ts", action: "read", in_corpus: false, via_subagent: false },
];
const COMMITS = [
  { kind: "commit", sha: "abcdef0123456", subject: "<img src=x onerror=alert(1)> fix", resolved: true, trailers: [] },
  { kind: "commit", sha: "9999999aaaa", subject: "second", resolved: false, trailers: [] },
];
const LANE = {
  schema: "kbc-session-card/1",
  sid: SID,
  now_unix: NOW,
  commits: {
    available: true, total: 1, shown: 1, truncated: false,
    items: [{ repo: "demo", sha: "abcdef0123456789", visible: true, confidence: "trailer", via: "x", attributed_here: true }],
  },
};

const DIFF_TEXT =
  "diff --git a/src/a.ts b/src/a.ts\nindex 111..222 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,3 @@\n keep\n-old <img src=x onerror=alert(1)>\n+new\n--- not a header\n";
const DIFF_OK = { state: "diff", diff: DIFF_TEXT, bytes: DIFF_TEXT.length, truncated: false };

let world: World;
const res = (status: number, body: unknown) => ({
  ok: status < 400,
  status,
  statusText: "",
  headers: { get: () => "application/json" },
  url: "",
  json: async () => body,
});

function install(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown, init?: { headers?: Record<string, string> }) => {
      const url = String(input);
      world.fetched.push(url);
      if (url.endsWith("/copies")) return res(200, world.copies);
      if (url.includes("/changes?")) {
        const u = new URL(url, "http://kb.test");
        world.changesReqs.push(u.search);
        const a = world.changes(u);
        return res(a.status, a.body);
      }
      if (url.includes("/ls?")) return res(world.recent === null ? 404 : 200, world.recent);
      if (url.includes("/api/terms/")) {
        world.diffReqs.push({ url, headers: { ...(init?.headers ?? {}) } });
        return res(world.diff.status, world.diff.body);
      }
      if (url.includes("/api/session-card")) return res(200, world.lane);
      if (url.endsWith("/api/kbs")) {
        return res(200, [{ name: "mem", path: "/m", doc_count: 1, last_index_at: null, code_url: world.codeUrl, code_repos: world.codeRepos }]);
      }
      if (url.endsWith(`/api/sessions/${SID}/card`)) {
        return typeof world.card === "number" ? res(world.card, { title: "boom" }) : res(200, world.card);
      }
      if (url.endsWith(`/api/sessions/${SID}/files`)) return res(200, { files: world.files });
      if (url.endsWith(`/api/sessions/${SID}/commits`)) return res(200, { commits: world.commits });
      if (url.endsWith(`/api/sessions/${SID}`)) return world.detail ? res(200, world.detail) : res(404, {});
      return res(404, {});
    }),
  );
}

let qc: QueryClient;
function mount(sid: string | undefined, termId = "t1", cwd?: string) {
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId, harness: "claude", sid, cwd }}>
        <ChangesRail />
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  world = {
    card: { schema: "kb-session-card/1", session_id: SID },
    detail: detailBase(),
    files: FILES,
    commits: COMMITS,
    codeUrl: CODE,
    codeRepos: {},
    lane: structuredClone(LANE),
    fetched: [],
    diff: { status: 200, body: DIFF_OK },
    diffReqs: [],
    copies: { state: "not-a-repo", copies: [], more: 0 },
    changes: () => ({ status: 404, body: {} }),
    changesReqs: [],
    recent: null,
  };
  install();
  vi.spyOn(Date, "now").mockReturnValue(NOW * 1000);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("ChangesRail", () => {
  it("Review all opens the review of this terminal, also before a session is linked, and only where a page can show it", () => {
    const openReview = vi.fn<(id: string) => void>();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", openReview }}>
          <ChangesRail />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByTestId("changes-review-all"));
    expect(openReview.mock.calls).toEqual([["t1"]]);
    cleanup();
    mount(undefined);
    expect(screen.queryByTestId("changes-review-all")).toBeNull();
  });

  it("groups files by directory, marks subagent edits, hides reads behind a toggle", async () => {
    mount(SID);
    const dirs = await screen.findAllByTestId("changes-dir");
    expect(dirs.map((d) => d.getAttribute("data-dir"))).toEqual(["docs", "src"]);
    expect(screen.getAllByTestId("changes-subagent")).toHaveLength(1);
    expect(screen.queryByText("r.ts")).toBeNull();
    fireEvent.click(screen.getByTestId("changes-toggle-reads"));
    expect(screen.getByText("r.ts")).toBeTruthy();
    expect(screen.getByTestId("changes-toggle-reads").textContent).toBe("Hide read files");
  });

  it("shows commits with sha, unresolved chip and the matched tier", async () => {
    mount(SID);
    const rows = await screen.findAllByTestId("changes-commit");
    expect(rows).toHaveLength(2);
    expect(rows[0].querySelector("code")?.textContent).toBe("abcdef0");
    expect(rows[0].querySelector('[data-testid="changes-unresolved"]')).toBeNull();
    await waitFor(() => expect(rows[0].querySelector('[data-testid="changes-tier"]')?.getAttribute("data-tier")).toBe("trailer"));
    expect(rows[1].querySelector('[data-testid="changes-unresolved"]')?.textContent).toBe("unresolved");
    expect(rows[1].querySelector('[data-testid="changes-tier"]')).toBeNull();
  });

  it("caps commits at 20 with Show all", async () => {
    world.commits = Array.from({ length: 25 }, (_, i) => ({ kind: "commit", sha: `${String(i).padStart(7, "0")}abc`, subject: `c${i}`, resolved: true, trailers: [] }));
    mount(SID);
    expect(await screen.findAllByTestId("changes-commit")).toHaveLength(20);
    fireEvent.click(screen.getByTestId("changes-show-all"));
    expect(screen.getAllByTestId("changes-commit")).toHaveLength(25);
  });

  it("verdict parity: the checks DOM is the session page's ChecksSection", async () => {
    mount(SID);
    const phrase = await screen.findByTestId("session-checks-phrase");
    const direct = render(<ChecksSection row={world.detail as never} detail={world.detail as never} />);
    const ref = direct.container.querySelector('[data-testid="session-checks-phrase"]');
    expect(ref?.textContent).toBe("Verified: tests passed after the last edit");
    expect(phrase.textContent).toBe(ref?.textContent);
    const tab = within(screen.getByTestId("changes-checks")).getByTestId("session-checks");
    expect(tab.textContent).toBe(direct.container.querySelector('[data-testid="session-checks"]')?.textContent);
  });

  it("doors exist only with a code_url; without it plain text and no code-lane request", async () => {
    mount(SID);
    const commitDoor = await screen.findByTestId("changes-commit-door");
    expect(commitDoor.getAttribute("href")).toBe(`${CODE}/r/demo/~commit/abcdef0123456789`);
    expect(commitDoor.getAttribute("target")).toBe("_blank");
    expect(commitDoor.getAttribute("rel")).toContain("noreferrer");
    expect(screen.getAllByTestId("changes-file-door")[0].getAttribute("href")).toContain(`${CODE}/search?q=`);
    cleanup();

    world.codeUrl = null;
    world.fetched = [];
    mount(SID);
    await screen.findAllByTestId("changes-commit");
    expect(screen.queryAllByTestId("changes-file-door")).toHaveLength(0);
    expect(screen.queryAllByTestId("changes-commit-door")).toHaveLength(0);
    expect(world.fetched.some((u) => u.includes("/api/session-card"))).toBe(false);
  });

  it("an invisible code-lane item gets no commit door", async () => {
    (world.lane as typeof LANE).commits.items[0] = { ...LANE.commits.items[0], visible: false } as never;
    mount(SID);
    await screen.findAllByTestId("changes-commit");
    await waitFor(() => expect(world.fetched.some((u) => u.includes("/api/session-card"))).toBe(true));
    expect(screen.queryAllByTestId("changes-commit-door")).toHaveLength(0);
  });

  it("session-page doors and the in-corpus artifact link", async () => {
    mount(SID);
    const doors = await screen.findAllByTestId("changes-page-door");
    expect(doors.length).toBeGreaterThanOrEqual(2);
    expect(doors[0].getAttribute("href")).toBe(`/sessions/${SID}`);
    expect(screen.getByTestId("changes-file-artifact").getAttribute("href")).toBe("/a/mem/docs/n.md");
  });

  it("live-only session: not-captured state, no sections, detail never fetched", async () => {
    world.card = { schema: "kb-session-card/1", session_id: SID, capture_pending: true, summary: { available: false } };
    mount(SID);
    expect(await screen.findByText("Not captured yet")).toBeTruthy();
    expect(screen.getByText("Updates after the next capture.")).toBeTruthy();
    expect(screen.queryByTestId("changes-files")).toBeNull();
    expect(screen.queryByTestId("changes-commits")).toBeNull();
    expect(screen.queryByTestId("changes-checks")).toBeNull();
    expect(world.fetched.some((u) => u.endsWith(`/api/sessions/${SID}/files`))).toBe(false);
  });

  it("no bound session: what was written in the folder stands in its place", async () => {
    world.recent = { truncated: false, entries: [{ name: "a.md", path: "docs/a.md", bytes: 3, mtime_unix: NOW - 60 }] };
    mount(undefined);
    expect(screen.getByText("Written in this folder")).toBeTruthy();
    expect(await screen.findByRole("button", { name: "Open a.md" })).toBeTruthy();
    expect(screen.queryByText("No session linked yet")).toBeNull();
    expect(world.fetched.filter((u) => u.includes("/api/sessions"))).toHaveLength(0);
  });

  it("under the files of the session: a closed fold with what else was written, and not what stands above it", async () => {
    world.recent = { truncated: false, entries: [
      { name: "a.ts", path: "src/a.ts", bytes: 3, mtime_unix: NOW - 60 },
      { name: "pulled.ts", path: "src/pulled.ts", bytes: 3, mtime_unix: NOW - 60 },
    ] };
    mount(SID, "t1", "/w");
    const fold = await screen.findByTestId("changes-written");
    expect(fold.textContent).toBe("Also written here (1)");
    fireEvent.click(within(fold).getByText("Also written here (1)"));
    expect(await within(fold).findByText("By time only: other programs too.")).toBeTruthy();
    expect(within(fold).getAllByTestId("changes-written-row").map((r) => r.textContent)).toEqual([expect.stringContaining("pulled.ts")]);
  });

  it("an edited file of the folder has Open; one that was only read, or outside it, has none", async () => {
    world.files = [...FILES, { path: "/other/b.ts", basename: "b.ts", action: "edit", in_corpus: false, via_subagent: false }];
    mount(SID, "t1", "/w");
    await screen.findAllByTestId("changes-dir");
    expect(screen.getAllByTestId("changes-file-open").map((b) => b.getAttribute("aria-label")).sort()).toEqual(["Open <script>x.md", "Open a.ts"]);
    expect(screen.getByTestId("changes-file-artifact").textContent).toBe("Open in kb");
  });

  it("card error shows Retry which refetches", async () => {
    world.card = 500;
    mount(SID);
    expect(await screen.findByText("Could not load the changes")).toBeTruthy();
    world.card = { schema: "kb-session-card/1", session_id: SID };
    fireEvent.click(screen.getByText("Retry"));
    expect((await screen.findAllByTestId("changes-dir")).length).toBeGreaterThan(0);
  });

  it("captured but empty shows No changes recorded", async () => {
    world.files = [];
    world.commits = [];
    world.detail = detailBase({ evidence: undefined, checks: [] });
    mount(SID);
    expect(await screen.findByText("No changes recorded")).toBeTruthy();
  });

  it("HTML in a path or subject stays text", async () => {
    const { container } = mount(SID);
    await screen.findAllByTestId("changes-commit");
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("script")).toBeNull();
    expect(screen.getAllByTestId("changes-commit")[0].textContent).toContain("<img src=x onerror=alert(1)> fix");
    expect(screen.getByText("<script>x.md")).toBeTruthy();
  });

  it("freshness caption comes from the capture time", async () => {
    mount(SID);
    expect((await screen.findByTestId("changes-fresh")).textContent).toBe("As of last capture, 5m ago");
    expect(screen.getByText(/Live capture may be off/)).toBeTruthy();
  });

  it("the existing bridge key shapes refetch the tab and show a new commit", async () => {
    mount(SID);
    await screen.findAllByTestId("changes-commit");
    world.commits = [...COMMITS, { kind: "commit", sha: "5555555bbbb", subject: "brand new", resolved: true, trailers: [] }];
    await qc.invalidateQueries({ queryKey: ["sessions", "card", SID] });
    await qc.invalidateQueries({ queryKey: ["session", SID] });
    await waitFor(() => expect(screen.getAllByTestId("changes-commit")).toHaveLength(3));
    expect(screen.getByText("brand new")).toBeTruthy();
  });
  describe("CHGDIFF per-file diff", () => {
    const diffCalls = () => world.diffReqs.length;

    it("collapsed: edited rows carry a closed toggle, reads none, and nothing is fetched", async () => {
      mount(SID);
      const toggles = await screen.findAllByTestId("changes-diff-toggle");
      expect(toggles).toHaveLength(2);
      for (const t of toggles) {
        expect(t.getAttribute("aria-expanded")).toBe("false");
        expect(t.getAttribute("aria-controls")).toMatch(/^kb-chgdiff-/);
        expect(t.tagName).toBe("BUTTON");
      }
      fireEvent.click(screen.getByTestId("changes-toggle-reads"));
      // The read row is plain text: still two toggles, three rows.
      expect(screen.getAllByTestId("changes-file")).toHaveLength(3);
      expect(screen.getAllByTestId("changes-diff-toggle")).toHaveLength(2);
      expect(screen.queryByTestId("changes-diff")).toBeNull();
      expect(diffCalls()).toBe(0);
    });

    it("each toggle carries a chevron that is rotated only while expanded", async () => {
      mount(SID);
      const [first, second] = await screen.findAllByTestId("changes-diff-toggle");
      const chev = (b: HTMLElement) => b.querySelector("svg.kb-chgrail__chev");
      expect(chev(first)).toBeTruthy();
      expect(chev(first)?.getAttribute("aria-hidden")).toBe("true");
      expect(chev(first)?.classList.contains("kb-chgrail__chev--open")).toBe(false);
      fireEvent.click(first);
      await screen.findByTestId("changes-diff");
      expect(first.getAttribute("aria-expanded")).toBe("true");
      expect(chev(first)?.classList.contains("kb-chgrail__chev--open")).toBe(true);
      expect(chev(second)?.classList.contains("kb-chgrail__chev--open")).toBe(false);
      fireEvent.click(first);
      expect(chev(first)?.classList.contains("kb-chgrail__chev--open")).toBe(false);
    });

    it("expands on activation, sends the intent header, classes lines, collapses on the second activation", async () => {
      mount(SID);
      const [first] = await screen.findAllByTestId("changes-diff-toggle");
      fireEvent.click(first);
      const body = await screen.findByTestId("changes-diff");
      expect(first.getAttribute("aria-expanded")).toBe("true");
      expect(first.getAttribute("aria-controls")).toBe(body.id);
      await waitFor(() => expect(body.getAttribute("data-state")).toBe("diff"));
      expect(diffCalls()).toBe(1);
      const req = world.diffReqs[0];
      expect(req.url).toContain("/api/terms/t1/diff?path=");
      expect(req.url).toContain(encodeURIComponent("docs/<script>x.md"));
      expect(req.headers["X-Kb-Intent"]).toBe("terminal");
      const kinds = Array.from(body.querySelectorAll("[data-kind]")).map((n) => n.getAttribute("data-kind"));
      expect(kinds).toEqual(["meta", "meta", "meta", "meta", "hunk", "ctx", "del", "add", "del"]);
      expect(screen.getByTestId("changes-diff-stats").textContent).toBe("+1 -2");
      // XSS: the hostile text is a text node, never an element.
      expect(body.querySelector("img")).toBeNull();
      expect(body.textContent).toContain("<img src=x onerror=alert(1)>");
      fireEvent.click(first);
      expect(screen.queryByTestId("changes-diff")).toBeNull();
      expect(first.getAttribute("aria-expanded")).toBe("false");
    });

    it("keeps one file open at a time", async () => {
      mount(SID);
      const toggles = await screen.findAllByTestId("changes-diff-toggle");
      fireEvent.click(toggles[0]);
      await screen.findByTestId("changes-diff");
      fireEvent.click(toggles[1]);
      await waitFor(() => expect(screen.getAllByTestId("changes-diff")).toHaveLength(1));
      expect(toggles[0].getAttribute("aria-expanded")).toBe("false");
      expect(toggles[1].getAttribute("aria-expanded")).toBe("true");
    });

    it("Refresh refetches; collapsing issues no further request", async () => {
      mount(SID);
      const [first] = await screen.findAllByTestId("changes-diff-toggle");
      fireEvent.click(first);
      await waitFor(() => expect(screen.getByTestId("changes-diff").getAttribute("data-state")).toBe("diff"));
      fireEvent.click(screen.getByTestId("changes-diff-refresh"));
      await waitFor(() => expect(diffCalls()).toBe(2));
      fireEvent.click(first);
      await new Promise((r) => setTimeout(r, 20));
      expect(diffCalls()).toBe(2);
    });

    it("the query is on demand, short-lived and unpolled", () => {
      const open = fileDiffOptions("t1", "src/a.ts", true);
      expect(open.queryKey).toEqual(["term", "diff", "t1", "src/a.ts"]);
      expect(open.staleTime).toBe(10_000);
      expect(open.gcTime).toBe(30_000);
      expect(open.retry).toBe(false);
      expect(open.enabled).toBe(true);
      expect(open.refetchInterval).toBeUndefined();
      expect(fileDiffOptions("t1", "src/a.ts", false).enabled).toBe(false);
      expect(fileDiffOptions("", "src/a.ts", true).enabled).toBe(false);
      // From a list, a file that was written again is another entry, and the text of one never gets old.
      const of = (stamp: string) => fileDiffOptions("t1", "src/a.ts", true, { base: "head", stamp });
      expect(of("1").queryKey).not.toEqual(of("2").queryKey);
      expect(of("1").staleTime).toBe(Infinity);
    });

    it("no terminal: a designed card and no request", async () => {
      mount(SID, "");
      const [first] = await screen.findAllByTestId("changes-diff-toggle");
      fireEvent.click(first);
      expect(await screen.findByText("No terminal")).toBeTruthy();
      expect(diffCalls()).toBe(0);
    });

    it("a refusal and an outage get their own cards with Retry", async () => {
      world.diff = { status: 403, body: { type: "urn:kb:errors:terminal-outside-root", detail: "outside" } };
      mount(SID);
      const [first] = await screen.findAllByTestId("changes-diff-toggle");
      fireEvent.click(first);
      expect(await screen.findByText("Outside the working directory")).toBeTruthy();
      world.diff = { status: 200, body: { state: "clean", bytes: 0, truncated: false } };
      fireEvent.click(screen.getByText("Retry"));
      expect(await screen.findByText("No changes")).toBeTruthy();
    });
  });
});

describe("the place that is shown", () => {
  const MAIN = "00000000000000aa";
  const COPY = "00000000000000bb";
  const copyRow = (id: string, name: string, over: object = {}) => ({ id, name, folder: `/w/${name}`, main: false, own: false, branch: name, committed_at: NOW - 3600, ...over });
  const main = copyRow(MAIN, "garden", { main: true, own: true, branch: "main" });
  const place = (over: object = {}) => ({ folder: "/w/garden", name: "garden", main: true, branch: "main", commits: 0, default_branch: true, ...over });
  const listed = (at: object, ...files: string[]) => ({
    state: "listed",
    base_label: "abc1234",
    files: files.map((path) => ({ path, status: "modified", added: 1, removed: 1, binary: false, stamp: "1" })),
    more: 0,
    unnamed: 0,
    truncated: false,
    place: at,
  });
  const line = (): string => screen.getByTestId("changes-place-line").textContent ?? "";
  const choose = (name: string): void => {
    fireEvent.click(screen.getByTestId("copy-choice-open"));
    fireEvent.click(screen.getAllByTestId("copy-choice-item").find((b) => b.textContent?.includes(name))!);
  };
  beforeEach(() => {
    chooseCopy("t1", null);
    world.copies = { state: "listed", copies: [main, copyRow(COPY, "login-page")], more: 0 };
    world.changes = (u) =>
      u.searchParams.get("copy") !== COPY
        ? { status: 200, body: listed(place()) }
        : { status: 200, body: listed(place({ folder: "/w/login-page", name: "login-page", main: false, branch: "login-page", commits: 3, default_branch: false }), ...(u.searchParams.get("base") === "branch" ? ["a.ts", "b.ts", "c.ts"] : ["a.ts", "b.ts"])) };
  });

  it("without another copy the tab is as it was, and the folder is not read", async () => {
    world.copies = { state: "listed", copies: [main], more: 0 };
    mount(SID);
    await screen.findByTestId("changes-files");
    expect(screen.queryByTestId("changes-place")).toBeNull();
    expect(world.changesReqs).toEqual([]);
  });

  it("opens on the session's own folder, and says where else the work may be when nothing was done there", async () => {
    mount(SID);
    await waitFor(() => expect(line()).toBe("No changes here. The work may be in a copy."));
    expect(screen.getByTestId("copy-choice-open").textContent).toBe("Changes in: main folder");
    expect(world.changesReqs).toEqual(["?base=head"]);
    expect(await screen.findByTestId("changes-files")).toBeTruthy();
  });

  it("another copy shows its branch and its files from git, and nothing of the session", async () => {
    mount(SID);
    await screen.findByTestId("changes-files");
    choose("login-page");
    await waitFor(() => expect(line()).toBe("Branch login-page: 3 commits, 2 files not committed."));
    await waitFor(() => expect(screen.getAllByTestId("place-file")).toHaveLength(3));
    expect(screen.queryByTestId("changes-files")).toBeNull();
    fireEvent.click(within(screen.getAllByTestId("place-file")[2]).getByRole("button"));
    await screen.findByTestId("changes-diff-lines");
    expect(world.diffReqs.map((r) => r.url)).toEqual([expect.stringContaining(`/diff?path=c.ts&base=branch&copy=${COPY}`)]);
    // Another tab of the panel and back.
    cleanup();
    mount(SID);
    await waitFor(() => expect(line()).toContain("Branch login-page"));
    choose("main folder");
    await waitFor(() => expect(line()).toContain("No changes here."));
  });

  it("a copy that cannot be read is never one without changes", async () => {
    mount(SID);
    await screen.findByTestId("changes-files");
    world.changes = () => ({ status: 502, body: { title: "timed out" } });
    choose("login-page");
    await waitFor(() => expect(line()).toBe("This copy cannot be read now"));
    expect(screen.queryByTestId("place-files")).toBeNull();
  });

  describe("a copy that kb made", () => {
    const written = vi.fn();
    let end = (): void => {};
    const at = (over: object = {}) => {
      world.copies = { state: "listed", copies: [copyRow(COPY, "login-page", { own: true }), copyRow(MAIN, "garden", { main: true, branch: "main" })], more: 0 };
      const own = place({ folder: "/w/login-page", name: "login-page", main: false, branch: "login-page", commits: 3, default_branch: false, ...over });
      world.changes = () => ({ status: 200, body: listed(own) });
    };
    beforeEach(() => {
      written.mockReset();
      end = composeHere("t1", { insert: written, send: written, openTerminal: () => {}, refuses: () => null, attached: () => {} });
    });
    afterEach(() => end());

    it.each([
      [{ remote: true, main_branch: "main" }, "Ask for a pull request", /open a pull request for the work on the branch login-page.*Do not merge it/],
      [{ remote: false, main_branch: "main" }, "Ask to bring it into main", /stop and tell me if it has changes that are not committed.*another session works there.*Do not push/],
    ])("has one button that writes the request and sends nothing: %o", async (own_copy, label, text) => {
      at({ own_copy });
      mount(SID);
      const button = await screen.findByTestId("changes-way-out");
      expect(button.textContent).toBe(label);
      fireEvent.click(button);
      await waitFor(() => expect(screen.getByTestId("changes-way-out-note").textContent).toContain("not sent"));
      expect(written.mock.calls).toEqual([[expect.stringMatching(text)]]);
    });

    it("has none with nothing to bring, for a copy made by hand, and for another copy that is looked at", async () => {
      at({ own_copy: { remote: true }, commits: 0 });
      mount(SID);
      await waitFor(() => expect(line()).toContain("No changes here."));
      expect(screen.queryByTestId("changes-way-out")).toBeNull();
      cleanup();
      at();
      mount(SID);
      await waitFor(() => expect(line()).toContain("3 commits"));
      expect(screen.queryByTestId("changes-way-out")).toBeNull();
      cleanup();
      at({ own_copy: { remote: true } });
      mount(SID);
      await screen.findByTestId("changes-way-out");
      choose("main folder");
      await waitFor(() => expect(screen.queryByTestId("changes-way-out")).toBeNull());
    });
  });

  it("a list of copies that failed is not known, not empty", async () => {
    world.copies = { state: "later", copies: [] };
    mount(SID);
    expect(await screen.findByTestId("changes-copies-unknown")).toBeTruthy();
  });

  describe("the door to kb-code", () => {
    const ahead = (over: object = {}) => place({ folder: "/w/login-page", name: "login-page", main: false, branch: "login-page", commits: 3, default_branch: false, compare_with: "main", ...over });
    const door = (): HTMLElement | null => screen.queryByTestId("changes-code-door");
    beforeEach(() => {
      world.codeRepos = { "/w/garden": "garden" };
    });
    const showCopy = async (at: object, ...files: string[]): Promise<void> => {
      world.changes = (u) => ({ status: 200, body: u.searchParams.get("copy") === COPY ? listed(at, ...files) : listed(place()) });
      mount(SID);
      await screen.findByTestId("changes-files");
      await waitFor(() => expect(line()).toContain("No changes here."));
      await waitFor(() => expect(qc.getQueryData(["kbs"])).toBeDefined());
      expect(door(), "the main branch has nothing to compare").toBeNull();
      choose("login-page");
      await waitFor(() => expect(line()).not.toContain("Reading"));
    };

    it("opens the comparison of the copy's branch with main, under the main folder's name", async () => {
      await showCopy(ahead());
      expect(line()).toBe("Branch login-page: 3 commits, everything is committed.");
      expect(door()?.getAttribute("href")).toBe(`${CODE}/r/garden/~compare?from=main&to=login-page&dots=3`);
      expect(door()?.textContent).toBe("Open in kb-code");
      expect(screen.queryByText(/not the files that are not committed/)).toBeNull();
      expect(world.fetched.some((u) => u.startsWith(CODE) && u.includes("compare"))).toBe(false);
    });

    it("says that files not committed are not there", async () => {
      await showCopy(ahead(), "a.ts");
      expect(door()).not.toBeNull();
      expect(screen.getByText("kb-code shows the commits, not the files that are not committed.")).toBeTruthy();
    });

    it.each<[string, object]>([
      ["the branch has no commit of its own", { commits: 0, compare_with: undefined }],
      ["the number of commits is not known", { commits: null, compare_with: undefined }],
      ["the copy is on no branch", { branch: null }],
      ["the runner does not say what to compare with", { compare_with: undefined }],
    ])("is not there when %s", async (_, over) => {
      await showCopy(ahead(over), "a.ts");
      expect(door()).toBeNull();
    });

    it("is not there when no corpus declares the main folder", async () => {
      world.codeRepos = { "/w": "all", "/w/garden-2": "other" };
      await showCopy(ahead());
      expect(door()).toBeNull();
    });

    it("a project without other copies has it too, on a branch with commits", async () => {
      const own = copyRow(MAIN, "garden", { main: true, own: true, branch: "fix/a" });
      world.copies = { state: "listed", copies: [own], more: 0 };
      world.changes = () => ({ status: 200, body: listed(place({ branch: "fix/a", commits: 1, default_branch: false, compare_with: "origin/main" })) });
      mount(SID);
      await waitFor(() => expect(door()?.getAttribute("href")).toBe(`${CODE}/r/garden/~compare?from=origin%2Fmain&to=fix%2Fa&dots=3`));
      expect(screen.queryByTestId("changes-place")).toBeNull();
    });
  });

  it("Review all opens the copy that is shown", async () => {
    const openReview = vi.fn<(id: string, copy?: string) => void>();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", openReview }}>
          <ChangesRail />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    await screen.findByTestId("changes-place");
    choose("login-page");
    fireEvent.click(screen.getByTestId("changes-review-all"));
    expect(openReview.mock.calls).toEqual([["t1", COPY]]);
  });
});
