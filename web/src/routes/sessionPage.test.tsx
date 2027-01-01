// @vitest-environment jsdom
//
// A4 — the /sessions/:sid page against fixture cards. Each behaviour must fail without the change it pins.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { mkWay } from "../lib/sessionWays.testutil";
import ConfirmProvider from "../components/ConfirmProvider";
import { setMoveIn } from "../api/terms";
import SessionPage, { ChildrenSection, pageState } from "./sessionPage";
import type { LiveLane, SessionDetail } from "../api/sessions";
import { forgetProjectHere, setProjectHere } from "../lib/projectHere";

// HUBHOST: the Continue door reads the caller's identity (terminal_admitted),
// not the card, so the identity is a per-test knob.
const idm = vi.hoisted(() => ({ admitted: true }));
vi.mock("../hooks/useArtifactHost", async (orig) => {
  const real = await orig<typeof import("../hooks/useArtifactHost")>();
  return {
    ...real,
    useIdentity: () => ({ ...(real.useIdentity() ?? {}), terminal_admitted: idm.admitted }) as ReturnType<typeof real.useIdentity>,
  };
});
const SID = "abcdef0123456789";

const DETAIL = {
  id: "d1",
  kb: "demo",
  artifact_id: "art-1",
  session_id: SID,
  started_at: 1_700_000_000,
  ended_at: 1_700_003_600,
  duration_ms: 3_600_000,
  message_count: 12,
  memory_count: 2,
  source_relative: "transcript.html",
  display_name: "Build the widget",
  harness: "claude",
  checks: [],
  unnamed_edits: [],
  unnamed_edits_total: 0,
  memory_ids: [],
  evidence: {
    verdict: "verified",
    phrase: "cargo test passed after the last edit",
    deciding: undefined,
  },
} as unknown as SessionDetail;

function fullCard(overrides: Record<string, unknown> = {}) {
  return {
    schema: "kb-session-card/1",
    session_id: SID,
    kb: "demo",
    artifact_id: "art-1",
    text: "summary text",
    summary: {
      available: true,
      display_name: "Build the widget",
      harness: "claude",
      substance: "routine",
      active_secs: 3600,
      started_at: 1_700_000_000,
      ended_at: 1_700_003_600,
      segment_chain: [SID, "second-part"],
      child_total: 2,
      resume: "omp -r ROOT-SID",
    },
    outcome: {
      available: true,
      last_assistant_text: "Shipped the widget.",
      verdict: "verified",
      checks: [],
      not_committed: {
        files: ["src/main.ts"],
        commits_considered: 2,
        commits_total: 2,
        capped: true,
        unresolved_commits: 0,
        caption: "checked the newest 2 of 2 commits; files may be committed earlier",
      },
    },
    files: {
      available: true,
      files: [
        { path: "src/main.ts", action: "write", via_subagent: false },
        { path: "src/lib.ts", action: "edit", via_subagent: false },
        { path: "README.md", action: "read", via_subagent: false },
      ],
      total: 3,
      read: 1,
      edited: 2,
      wrote: 1,
    },
    decisions: {
      available: true,
      decisions: [{ kind: "plan_approval", prompt: "Ship it?", answer: "yes" }],
      total: 1,
    },
    commits: {
      available: true,
      commits: [{ kind: "commit", sha: "abc1234", subject: "feat: widget", resolved: true }],
      total: 1,
    },
    research: { available: true, kind_counts: {}, items: [], total: 0 },
    comments: {
      available: true,
      open_count: 1,
      raised_count: 1,
      open: [
        {
          comment_id: "c1",
          kb: "demo",
          artifact_id: "a1",
          author: "operator",
          body: "look at this",
          file_label: "src/main.ts",
          created_at: 1_700_000_000,
          status: "open",
          touched: true,
        },
      ],
      raised: [],
    },
    readings: {
      available: true,
      items: [
        {
          kb: "demo",
          artifact_id: "a1",
          title: "Doc",
          source_relative: "doc.html",
          opened_at: 1_700_000_000,
          read_pct: 50,
        },
      ],
      total: 1,
    },
    memory: {
      available: true,
      produced: ["mem-1"],
      produced_total: 1,
      recalled: [{ kb: "demo", id: "mem-9", title: "Past fix", used: true, pos: 3 }],
    },
    live: { available: false, reason: "not live" },
    slate: {
      available: true,
      slug: "kb",
      head_seq: 42,
      posts: [{ seq: 42, id: "p1", at: 1_700_000_000, kind: "found", line: "found the bug" }],
      total: 1,
    },
    children: {
      available: true,
      total: 2,
      items: [
        {
          session_id: "child-1",
          display_name: "Child one",
          started_at: 1_700_000_010,
          ended_at: 1_700_000_100,
          harness: "claude",
          files_edited_count: 5,
          tool_calls: 7,
        },
      ],
      next_after: "1700000010:child-1",
    },
    terminal: {
      available: false,
      reason: "terminal disabled",
      admitted: false,
    },
    ...overrides,
  };
}

function mockFetch(opts: {
  card: unknown;
  cardStatus?: number;
  childrenPage?: (url: string) => unknown;
  withCode?: boolean;
  detail?: unknown;
}) {
  return vi.fn(async (url: unknown) => {
    const u = String(url);
    if (u.endsWith("/card")) {
      const status = opts.cardStatus ?? 200;
      return {
        ok: status === 200,
        status,
        statusText: status === 200 ? "OK" : "Not Found",
        json: async () => opts.card,
      } as Response;
    }
    if (u.includes("/children")) {
      return {
        ok: true,
        status: 200,
        statusText: "OK",
        json: async () =>
          opts.childrenPage?.(u) ?? {
            session_id: SID,
            total: 0,
            items: [],
            next_after: null,
          },
      } as Response;
    }
    if (u.endsWith(`/api/sessions/${SID}`)) {
      return {
        ok: true,
        status: 200,
        statusText: "OK",
        json: async () => opts.detail ?? DETAIL,
      } as Response;
    }
    if (u.includes("/api/kbs")) {
      return {
        ok: true,
        status: 200,
        statusText: "OK",
        json: async () =>
          opts.withCode
            ? [{ name: "demo", code_url: "https://code.example.test" }]
            : [],
      } as Response;
    }
    if (u.includes("/api/session-card")) {
      return new Response(
        JSON.stringify({
          schema: "kbc-session-card/1",
          sid: "root-0001",
          now_unix: 1_700_000_000,
          commits: {
            available: true,
            total: 0,
            shown: 0,
            truncated: false,
            items: [],
          },
          reviews: { available: true, total: 0, shown: 0, items: [] },
          findings: {
            available: true,
            total: 0,
            by_severity: { blocker: 0, concern: 0, ok: 0 },
            basis: "author",
          },
          presence: { available: true, files: 0, newest_age_secs: 0 },
        }),
        {
          status: 200,
          headers: { "Content-Type": "application/json" },
        },
      );
    }
    return {
      ok: false,
      status: 404,
      statusText: "Not Found",
      json: async () => ({}),
    } as Response;
  });
}

function Reader() {
  const at = useLocation();
  return <output data-testid="reader">{at.pathname + at.search}</output>;
}

function renderPage(hash = "") {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[`/sessions/${SID}${hash}`]}>
        <ConfirmProvider>
          <Routes>
            <Route path="/sessions/:sid" element={<SessionPage />} />
            <Route path="/a/:kb/*" element={<Reader />} />
            <Route path="/terminals" element={<Reader />} />
          </Routes>
        </ConfirmProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

afterEach(cleanup);

describe("SessionPage", () => {
  it("an address that names a turn opens the transcript at that turn", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage("#t-0a1b2c3d4e5f");
    expect((await screen.findByTestId("reader")).textContent).toBe("/a/demo/transcript.html?turn=t-0a1b2c3d4e5f");
  });
  it("renders every section in the spec-3 order", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    const { container } = renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-sec-outcome")).toBeTruthy(),
    );
    // Every heading but Images is there from the first render: a late one would move those below it under a
    // finger. Images is known only after a read of the transcript, so it comes last.
    await screen.findByTestId("session-sec-images");
    const ids = [...container.querySelectorAll('[data-testid^="session-sec-"]')].map(
      (el) => el.getAttribute("data-testid"),
    );
    expect(ids).toEqual([
      "session-sec-outcome",
      "session-sec-transcript",
      "session-sec-children",
      "session-sec-files",
      "session-sec-decisions",
      "session-sec-commits",
      "session-sec-similar",
      "session-sec-memory",
      "session-sec-slate",
      "session-sec-comments",
      "session-sec-segments",
      "session-sec-images",
    ]);
    // Nothing is empty here, so nothing is listed as missing.
    expect(screen.queryByTestId("session-nothing-recorded")).toBeNull();
  });

  it("renders the outcome as Markdown, once, and links a cut one to the whole answer", async () => {
    const card = fullCard();
    card.outcome.last_assistant_text = "Done with `a.rs`.\n\n**Still open:**\n- the second **part…";
    vi.stubGlobal("fetch", mockFetch({ card }));
    const { container } = renderPage();
    const outcome = await screen.findByTestId("session-page-outcome-text");
    expect(outcome.querySelector("strong")!.textContent).toBe("Still open:");
    expect(outcome.querySelector("li")!.textContent).toBe("the second part…");
    expect(container.textContent).not.toContain("**");
    expect(container.textContent!.split("Still open:")).toHaveLength(2);
    const whole = await screen.findByTestId("session-whole-answer");
    expect(whole.getAttribute("href")).toBe("/a/demo/transcript.html?turn=end");
  });

  it("offers no link to the whole answer when the outcome is whole", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    await screen.findByTestId("session-checks");
    expect(screen.queryByTestId("session-whole-answer")).toBeNull();
  });

  it("lists the corpus documents as links, before the files", async () => {
    const card = fullCard();
    Object.assign(card.files, {
      documents: [
        { kb: "docs", source_relative: "plans/a b.html", title: "The plan", action: "write" },
        { kb: "notes", source_relative: "todo.md", title: "", action: "edit" },
      ],
      documents_total: 23,
    });
    vi.stubGlobal("fetch", mockFetch({ card }));
    renderPage();
    const sec = await screen.findByTestId("session-sec-documents");
    expect(sec.querySelector("h2")!.textContent).toBe("Documents · 23");
    const links = [...sec.querySelectorAll("a")];
    expect(links.map((a) => [a.textContent, a.getAttribute("href")])).toEqual([
      ["The plan", "/a/docs/plans/a%20b.html"],
      ["todo.md", "/a/notes/todo.md"],
    ]);
    expect(sec.textContent).toContain("showing 2 of 23");
    const files = screen.getByTestId("session-sec-files");
    expect(sec.compareDocumentPosition(files) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(files.querySelector("a")).toBeNull();
  });

  it("lists what the session left in its folder under Documents, and no number of documents it does not have", async () => {
    const card = fullCard();
    Object.assign(card.files, { left: [{ path: "docs/plan.md", at: 1_700_000_000 }], left_total: 1 });
    vi.stubGlobal("fetch", mockFetch({ card }));
    renderPage();
    const sec = await screen.findByTestId("session-sec-documents");
    expect(sec.querySelector("h2")!.textContent).toBe("Documents");
    expect(within(sec).getByRole("heading", { level: 3, name: "Left in the folder" })).toBeTruthy();
    expect(within(sec).getByText("docs/plan.md")).toBeTruthy();
  });

  it("has no Documents section when the session touched none", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    await screen.findByTestId("session-sec-files");
    expect(screen.queryByTestId("session-sec-documents")).toBeNull();
  });

  it("says when not every file was checked for open comments", async () => {
    const card = fullCard();
    Object.assign(card.comments, {
      open: [],
      open_count: 0,
      raised_count: 0,
      caption: "open comments: checked 200 of 640 touched files",
    });
    vi.stubGlobal("fetch", mockFetch({ card }));
    renderPage();
    expect((await screen.findByTestId("session-sec-comments")).textContent).toContain("checked 200 of 640");
  });

  it("is not a second main landmark, and each section is a heading below the title", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    const { container } = renderPage();
    await screen.findByTestId("session-sec-outcome");
    expect(container.querySelector("main")).toBeNull();
    expect(screen.getByRole("heading", { level: 2, name: "Outcome" })).toBeTruthy();
  });

  it("a link to a section scrolls to it once the page is here", async () => {
    const had = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
    const targets: string[] = [];
    Element.prototype.scrollIntoView = function (this: Element) {
      targets.push(this.id);
    };
    try {
      vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
      renderPage("#sec-children");
      await screen.findByTestId("session-sec-children");
      await waitFor(() => expect(targets).toEqual(["sec-children"]));
    } finally {
      if (had) Object.defineProperty(Element.prototype, "scrollIntoView", had);
      else delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });

  it("DK-SESS-A: on a desktop the sections sit in a main column, and the request it started from in a side card", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard(), detail: { ...DETAIL, first_user_prompt: "please make me a widget" } }));
    const { container } = renderPage();
    const asked = await screen.findByTestId("session-page-asked");
    const cols = container.querySelector(".kb-sp__cols") as HTMLElement;
    const main = cols.querySelector(".kb-sp__main") as HTMLElement;
    const side = screen.getByTestId("session-side-card");
    expect(side.parentElement).toBe(cols);
    expect(side.contains(asked)).toBe(true);
    // Every section (and its #sec- id) is in the main column.
    for (const id of ["outcome", "files", "commits"]) {
      expect(main.querySelector(`[data-testid="session-sec-${id}"]`), id).not.toBeNull();
      expect(main.querySelector(`#sec-${id}`), id).not.toBeNull();
    }
    // The head: back, title, the one quiet line.
    const head = container.querySelector(".kb-sp__head") as HTMLElement;
    expect(head.querySelector('[data-testid="session-back"]')).not.toBeNull();
    expect(head.querySelector("h1")).not.toBeNull();
    expect(head.querySelector('[data-testid="session-facts"]')).not.toBeNull();
  });

  it("an unavailable files lane shows its reason while outcome still renders", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: fullCard({
          files: {
            available: false,
            reason: "denied for this fixture",
            files: [],
            total: 0,
            read: 0,
            edited: 0,
            wrote: 0,
          },
        }),
      }),
    );
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-sec-files")).toBeTruthy(),
    );
    expect(screen.getByTestId("session-sec-files").textContent).toContain(
      "denied for this fixture",
    );
    expect(screen.getByTestId("session-page-outcome-text").textContent).toBe(
      "Shipped the widget.",
    );
  });

  it("load more fetches the next children page by cursor and appends in order", async () => {
    const fetchFn = mockFetch({
      card: fullCard(),
      childrenPage: () => ({
        session_id: SID,
        total: 2,
        items: [
          {
            session_id: "child-2",
            display_name: "Child two",
            started_at: 1_700_000_200,
            ended_at: 1_700_000_300,
            harness: "claude",
            files_edited_count: 1,
            tool_calls: 2,
          },
        ],
        next_after: null,
      }),
    });
    vi.stubGlobal("fetch", fetchFn);
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-children-total")).toBeTruthy(),
    );
    expect(screen.getByTestId("session-children-total").textContent).toBe("2 total");
    // The rows come from the children query, which resolves after mount;
    // `session-children-total` renders immediately from the card lane.
    await screen.findByText("Child one");
    screen.getByTestId("session-children-more").click();
    await waitFor(() => expect(screen.getByText("Child two")).toBeTruthy());
    const childrenUrl = fetchFn.mock.calls
      .map((c) => String(c[0]))
      .find((u) => u.includes("/children"));
    expect(childrenUrl).toBeTruthy();
    const after = new URL(childrenUrl!, "http://x").searchParams.get("after");
    expect(after).toBe("1700000010:child-1");
  });

  it("keeps the parent files count as its own — never summed with a child", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-files-total")).toBeTruthy(),
    );
    expect(screen.getByTestId("session-files-total").textContent).toContain("3 files");
    // The child row comes from the children query, which resolves after
    // mount; the files total renders immediately from the card lane.
    const childRow = await screen.findByTestId("session-child-row");
    expect(childRow.textContent).toContain("5 edited");
    expect(screen.getByTestId("session-files-total").textContent).not.toContain("8");
  });

  it("copies the server's resume string verbatim, and draws neither it nor the id on the page", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    const { container } = renderPage();
    const more = await screen.findByTestId("session-more");
    expect(container.textContent).not.toContain("omp -r ROOT-SID");
    expect(container.textContent).not.toContain(SID);
    fireEvent.click(more);
    fireEvent.click(await screen.findByTestId("session-copy-resume"));
    expect(writeText).toHaveBeenLastCalledWith("omp -r ROOT-SID");
    fireEvent.click(more);
    fireEvent.click(await screen.findByTestId("session-copy-id"));
    expect(writeText).toHaveBeenLastCalledWith(SID);
  });

  it("copies the command with its folder when the server names one, and draws the folder nowhere", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const card = fullCard();
    const line = "cd '/work/my dir' && claude -r ROOT-SID";
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: { ...card, summary: { ...card.summary, resume: "claude -r ROOT-SID", resume_in_folder: line } },
      }),
    );
    renderPage();
    fireEvent.click(await screen.findByTestId("session-more"));
    const row = await screen.findByTestId("session-copy-resume");
    expect(document.body.textContent).not.toContain("/work/my dir");
    expect(row.textContent).toContain("Copy resume command");
    fireEvent.click(row);
    expect(writeText).toHaveBeenLastCalledWith(line);
  });

  it("a 404 card renders a StateCard with the server's reason", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: { title: "Not Found", detail: "session missing" },
        cardStatus: 404,
      }),
    );
    const { container } = renderPage();
    // The loading StateCard matches `.kb-statecard` immediately, so wait
    // for the degraded card's title, which only renders once the failed
    // card fetch has rejected (retry is disabled on this client).
    await waitFor(() =>
      expect(container.textContent).toContain("Could not load session"),
    );
    expect(container.textContent).toContain("Not Found: session missing");
  });
  it("hides the segments section when the chain has fewer than two entries", async () => {
    for (const chain of [[], [SID]]) {
      cleanup();
      const card = fullCard();
      card.summary.segment_chain = chain;
      vi.stubGlobal("fetch", mockFetch({ card }));
      renderPage();
      await waitFor(() =>
        expect(screen.getByTestId("session-page")).toBeTruthy(),
      );
      expect(screen.queryByTestId("session-sec-segments")).toBeNull();
    }
  });

  it("offers no terminal while the lane is available but unadmitted", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({ card: fullCard({ terminal: { available: true, admitted: false } }) }),
    );
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-page")).toBeTruthy(),
    );
    expect(screen.queryByTestId("session-term-root-link")).toBeNull();
    expect(screen.getByTestId("session-page").textContent).not.toContain("Open terminal");
  });

  it("uses icons — not unicode glyphs — for the back and transcript links", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    const { container } = renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-page")).toBeTruthy(),
    );
    const back = screen.getByTestId("session-back");
    expect(back.querySelector("svg")).toBeTruthy();
    expect(container.textContent).not.toContain("←");
    expect(container.textContent).not.toContain("→");
  });

  it("a session in a terminal has ONE filled button, Open terminal, and no terminal section", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: fullCard({
          terminal: { available: true, admitted: true, term_id: "abc123", state: "working" },
        }),
      }),
    );
    const { container } = renderPage();
    const go = await screen.findByTestId("continue-in-terminal");
    expect(go.textContent).toBe("Open terminal");
    expect(go.getAttribute("href")).toBe("/terminals/abc123");
    expect(container.querySelectorAll(".kb-sp__go")).toHaveLength(1);
    expect(screen.queryByTestId("session-sec-terminal")).toBeNull();
    expect(screen.queryByTestId("session-sec-resume")).toBeNull();
  });

  it("a subagent whose parent runs in a terminal keeps the link to the parent session", async () => {
    const base = fullCard();
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: fullCard({
          summary: { ...base.summary, root_session_id: "root-0001" },
          terminal: { available: true, admitted: true, term_id: "abc123", state: "working", via: "root" },
        }),
      }),
    );
    renderPage();
    const link = await screen.findByTestId("session-term-root-link");
    expect(link.textContent).toBe("Terminal in parent session");
    expect(link.getAttribute("href")).toBe("/sessions/root-0001");
    expect(screen.getByTestId("session-facts").contains(link)).toBe(true);
  });

  it("the quiet line names the project, the tool, the start and the end", async () => {
    const base = fullCard();
    vi.stubGlobal("fetch", mockFetch({ card: fullCard({ summary: { ...base.summary, project_slug: "widgets" } }) }));
    renderPage();
    const line = (await screen.findByTestId("session-facts")).textContent!;
    expect(line).toMatch(/^widgets · .*Claude Code · started .+ · ended .+$/);
  });

  it("FXA4: capped-scan caption renders verbatim when the file list is empty", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: fullCard({
          outcome: {
            available: true,
            last_assistant_text: "Shipped.",
            verdict: "verified",
            checks: [],
            not_committed: {
              files: [],
              commits_considered: 20,
              commits_total: 25,
              capped: true,
              unresolved_commits: 0,
              caption: "checked the newest 20 of 25 commits",
            },
          },
        }),
      }),
    );
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-sec-outcome")).toBeTruthy(),
    );
    expect(screen.getByTestId("session-page-notcommitted-caption").textContent).toBe(
      "checked the newest 20 of 25 commits",
    );
  });

  it("FXA4: a children load-more failure shows an error caption, not silence", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        const u = String(url);
        if (u.endsWith("/card")) {
          return { ok: true, status: 200, statusText: "OK", json: async () => fullCard() } as Response;
        }
        if (u.includes("/children")) {
          return {
            ok: false,
            status: 500,
            statusText: "Internal Server Error",
            json: async () => ({ title: "Boom", detail: "children down" }),
          } as Response;
        }
        if (u.endsWith(`/api/sessions/${SID}`)) {
          return { ok: true, status: 200, statusText: "OK", json: async () => DETAIL } as Response;
        }
        return { ok: false, status: 404, statusText: "Not Found", json: async () => ({}) } as Response;
      }),
    );
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-children-total")).toBeTruthy(),
    );
    await screen.findByText("Child one");
    screen.getByTestId("session-children-more").click();
    await waitFor(() =>
      expect(screen.getByTestId("session-children-error")).toBeTruthy(),
    );
    expect(screen.getByTestId("session-children-error").textContent).toContain(
      "Boom: children down",
    );
  });

  it("FXA4: load-more sends limit=50 alongside the after cursor", async () => {
    const fetchFn = mockFetch({
      card: fullCard(),
      childrenPage: () => ({
        session_id: SID,
        total: 2,
        items: [
          {
            session_id: "child-2",
            display_name: "Child two",
            started_at: 1_700_000_200,
            ended_at: 1_700_000_300,
            harness: "claude",
            files_edited_count: 1,
            tool_calls: 2,
          },
        ],
        next_after: null,
      }),
    });
    vi.stubGlobal("fetch", fetchFn);
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-children-total")).toBeTruthy(),
    );
    await screen.findByText("Child one");
    screen.getByTestId("session-children-more").click();
    await waitFor(() => expect(screen.getByText("Child two")).toBeTruthy());
    const childrenUrl = fetchFn.mock.calls
      .map((c) => String(c[0]))
      .find((u) => u.includes("/children"));
    const params = new URL(childrenUrl!, "http://x").searchParams;
    expect(params.get("after")).toBe("1700000010:child-1");
    expect(params.get("limit")).toBe("50");
  });

  it("FXA4: a lane change after page 2 resets pagination (no stale cursor)", async () => {
    // Direct ChildrenSection test: load page 2, then swap the lane object
    // (as a bridge-invalidated card refetch does) and assert page 0 re-seeds
    // with the new first page instead of keeping the stale cursor.
    const lane1 = fullCard().children as {
      available: boolean; total: number;
      items: { session_id: string; display_name: string; started_at: number; ended_at: number; harness: string; files_edited_count: number; tool_calls: number }[];
      next_after: string;
    };
    const lane2 = {
      available: true,
      total: 3,
      items: [{
        session_id: "child-9",
        display_name: "Child nine",
        started_at: 1_700_000_900,
        ended_at: 1_700_001_000,
        harness: "claude",
        files_edited_count: 1,
        tool_calls: 1,
      }],
      next_after: undefined as string | undefined,
    };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        const u = String(url);
        if (u.includes("/children")) {
          return {
            ok: true, status: 200, statusText: "OK",
            json: async () => ({
              session_id: SID, total: 2,
              items: [{
                session_id: "child-2", display_name: "Child two",
                started_at: 1_700_000_200, ended_at: 1_700_000_300,
                harness: "claude", files_edited_count: 1, tool_calls: 2,
              }],
              next_after: null,
            }),
          } as Response;
        }
        return { ok: false, status: 404, statusText: "Not Found", json: async () => ({}) } as Response;
      }),
    );
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const { rerender } = render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[`/sessions/${SID}`]}>
          <Routes>
            <Route path="/sessions/:sid" element={<ChildrenSection sid={SID} lane={lane1} open />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await screen.findByText("Child one");
    screen.getByTestId("session-children-more").click();
    await waitFor(() => expect(screen.getByText("Child two")).toBeTruthy());
    // Lane changes: the generation in the query key must reset pagination.
    rerender(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[`/sessions/${SID}`]}>
          <Routes>
            <Route path="/sessions/:sid" element={<ChildrenSection sid={SID} lane={lane2 as never} open />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.getByText("Child nine")).toBeTruthy());
    expect(screen.queryByText("Child two")).toBeNull();
  });

  it("what a session has none of is named in one line, not drawn as empty sections", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: fullCard({
          commits: { available: true, commits: [], total: 0 },
          children: { available: true, total: 0, items: [] },
        }),
      }),
    );
    renderPage();
    expect((await screen.findByTestId("session-nothing-recorded")).textContent).toBe(
      "Nothing recorded for: subagents, commits.",
    );
    expect(screen.queryByTestId("session-sec-commits")).toBeNull();
    expect(screen.queryByTestId("session-sec-children")).toBeNull();
    expect(screen.getByTestId("session-sec-files")).toBeTruthy();
  });

  it("the board of the project is called Board, there or not", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    expect((await screen.findByTestId("session-sec-slate")).querySelector("summary")!.textContent).toContain("Board");
    cleanup();
    vi.stubGlobal("fetch", mockFetch({ card: fullCard({ slate: { available: false, reason: "no slate", posts: [], total: 0 } }) }));
    renderPage();
    expect((await screen.findByTestId("session-sec-slate")).textContent).toContain("no board");
    cleanup();
    vi.stubGlobal("fetch", mockFetch({ card: fullCard({ slate: { available: true, posts: [], total: 0 } }) }));
    renderPage();
    expect((await screen.findByTestId("session-nothing-recorded")).textContent).toBe("Nothing recorded for: board.");
  });

  it("Research is a closed section with its number, and the live lane has none", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: fullCard({ research: { available: true, items: [{ kind: "web", query: "how rows are kept", turn_index: 3 }], total: 4 } }),
      }),
    );
    renderPage();
    const sec = await screen.findByTestId("session-sec-research");
    expect(sec.id).toBe("sec-research");
    expect((sec as HTMLDetailsElement).open).toBe(false);
    expect(sec.querySelector("summary")!.textContent).toContain("Research · 4");
    expect(within(sec).getByTestId("session-research").textContent).toContain("how rows are kept");
    expect(sec.textContent).toContain("showing 1 of 4");
    expect(screen.queryByTestId("session-sec-live")).toBeNull();
  });

  it("KNOW2: Similar sessions is closed, asks nothing until it is opened, and leaves the session itself out", async () => {
    const page = mockFetch({ card: fullCard(), detail: { ...DETAIL, first_user_prompt: "why is the lock slow", project: "webshop" } });
    const asked: string[] = [];
    const row = (session_id: string, more: object = {}) => ({ session_id, kb: "sessions", display_name: `run ${session_id}`, age_days: 4, stale: false, committed: false, ...more });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        const u = String(url);
        if (!u.includes("/api/sessions/recollect")) return page(url);
        asked.push(u);
        return { ok: true, status: 200, statusText: "OK", json: async () => ({ ms: 1, sessions: [row(SID), row("other-1", { committed: true, summary: "the lock was <b>held</b>", helper_session_id: "h1", helper_name: "explore" })] }) } as Response;
      }),
    );
    renderPage();
    const sec = (await screen.findByTestId("session-sec-similar")) as HTMLDetailsElement;
    expect(sec.open).toBe(false);
    await screen.findByTestId("session-page-asked");
    expect(asked).toEqual([]);
    sec.open = true;
    fireEvent(sec, new Event("toggle"));
    const list = await screen.findByTestId("session-similar");
    expect(within(list).getAllByRole("link").map((a) => a.getAttribute("href"))).toEqual(["/sessions/other-1"]);
    expect(list.textContent).toContain("4 days ago, committed");
    expect(list.textContent).toContain("Found in a sub-agent of it: explore");
    expect(list.textContent).toContain("the lock was <b>held</b>");
    const q = new URL(asked[0], "http://kb.test").searchParams;
    expect([q.get("q"), q.get("project")]).toEqual(["why is the lock slow", "webshop"]);
  });

  it("FXA4: a failed detail fetch still shows the replay link plus an unavailable caption", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        const u = String(url);
        if (u.endsWith("/card")) {
          return { ok: true, status: 200, statusText: "OK", json: async () => fullCard() } as Response;
        }
        // Detail endpoint fails (500 -> fetchSession returns null).
        if (u.endsWith(`/api/sessions/${SID}`)) {
          return {
            ok: false,
            status: 500,
            statusText: "Internal Server Error",
            json: async () => ({}),
          } as Response;
        }
        if (u.includes("/children")) {
          return {
            ok: true, status: 200, statusText: "OK",
            json: async () => ({ session_id: SID, total: 0, items: [], next_after: null }),
          } as Response;
        }
        return { ok: false, status: 404, statusText: "Not Found", json: async () => ({}) } as Response;
      }),
    );
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-sec-transcript")).toBeTruthy(),
    );
    expect(screen.getByTestId("session-transcript-replay")).toBeTruthy();
    await waitFor(() =>
      expect(screen.getByTestId("session-transcript-unavailable")).toBeTruthy(),
    );
    expect(screen.queryByTestId("session-transcript-reader")).toBeNull();
  });

  it("FXA4: non-JSON 500 card surfaces the status line as the StateCard reason", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        const u = String(url);
        if (u.endsWith("/card")) {
          return {
            ok: false,
            status: 500,
            statusText: "Internal Server Error",
            json: async (): Promise<never> => {
              throw new SyntaxError("Unexpected token <");
            },
          } as unknown as Response;
        }
        return { ok: false, status: 404, statusText: "Not Found", json: async () => ({}) } as Response;
      }),
    );
    const { container } = renderPage();
    await waitFor(() =>
      expect(container.textContent).toContain("Could not load session"),
    );
    expect(container.textContent).toContain("500 Internal Server Error");
  });

  it("FXA4: invalid-JSON success card surfaces an error StateCard (no crash)", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        const u = String(url);
        if (u.endsWith("/card")) {
          return {
            ok: true,
            status: 200,
            statusText: "OK",
            json: async (): Promise<never> => {
              throw new SyntaxError("Unexpected token <");
            },
          } as unknown as Response;
        }
        return { ok: false, status: 404, statusText: "Not Found", json: async () => ({}) } as Response;
      }),
    );
    const { container } = renderPage();
    await waitFor(() =>
      expect(container.textContent).toContain("Could not load session"),
    );
  });

  it("passes the root sid (not the child or parent) to the code lane", async () => {
    // A5 contract: for a subagent child the SPA passes the ROOT sid
    // (kb-code does no root resolution; trailer attribution stamps the
    // MAIN sid). A mutant passing the raw page sid, or `treeTarget`'s
    // parent fallback, queries the wrong session and the commits lane
    // is empty on every child page.
    const baseCard = fullCard();
    const summary = {
      ...baseCard.summary,
      root_session_id: "root-0001",
      parent_session_id: "parent-0001",
    };
    const fetchFn = mockFetch({ card: fullCard({ summary }), withCode: true });
    vi.stubGlobal("fetch", fetchFn);
    renderPage();
    await waitFor(() =>
      expect(screen.getByTestId("session-page")).toBeTruthy(),
    );
    // Wait until the code-lane query fires, then inspect its URL.
    await waitFor(() =>
      expect(
        fetchFn.mock.calls
          .map((c) => String(c[0]))
          .some((u) => u.includes("/api/session-card")),
      ).toBe(true),
    );
    const codeLaneUrls = fetchFn.mock.calls
      .map((c) => String(c[0]))
      .filter((u) => u.includes("/api/session-card"));
    expect(codeLaneUrls.length).toBeGreaterThan(0);
    expect(codeLaneUrls[0]).toContain("sid=root-0001");
    expect(codeLaneUrls[0]).not.toContain(`sid=${SID}`);
    expect(codeLaneUrls[0]).not.toContain("parent-0001");
  });
});

// FUWEBOPEN — a session known only to the live registry (no capture yet).
function liveOnlyCard(overrides: Record<string, unknown> = {}) {
  const none = { available: false, reason: "no capture yet" };
  return {
    schema: "kb-session-card/1",
    session_id: SID,
    kb: "",
    artifact_id: "",
    capture_pending: true,
    text: "session text",
    summary: {
      available: true,
      display_name: "demo",
      harness: "claude",
      project_slug: "demo",
      active_secs: 0,
      started_at: 0,
      ended_at: 0,
      segment_chain: [],
      child_total: 0,
      resume: `claude -r ${SID}`,
    },
    outcome: { ...none, verdict: "not_extracted", checks: [], not_committed: null },
    files: { ...none, files: [], total: 0, read: 0, edited: 0, wrote: 0 },
    decisions: { ...none, decisions: [], total: 0 },
    commits: { ...none, commits: [], total: 0 },
    research: none,
    comments: none,
    readings: none,
    memory: none,
    live: { available: true, state: "waiting", holder: "human", since_secs: 12, blocked: false },
    slate: none,
    children: { ...none, total: 0, items: [] },
    terminal: {
      available: true,
      admitted: true,
      term_id: "abc123",
      harness: "claude",
      state: "waiting",
    },
    ...overrides,
  };
}

function renderLiveOnly(entry = `/sessions/${SID}`) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const utils = render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[entry]}>
        <Routes>
          <Route path="/sessions/:sid" element={<SessionPage />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { qc, ...utils };
}

describe("SessionPage — live-only card (FUWEBOPEN)", () => {
  it("says that the agent no longer saves the session", async () => {
    const live = {
      available: true,
      state: "waiting",
      holder: "human",
      since_secs: 12,
      blocked: false,
      save: { state: "behind", since: 1_800_000_000, copy: false },
    };
    vi.stubGlobal("fetch", mockFetch({ card: liveOnlyCard({ live }) }));
    renderLiveOnly();
    await waitFor(() => expect(screen.getByTestId("session-unsaved")).toBeTruthy());
    expect(screen.getByTestId("session-unsaved").textContent).toContain("kb has no copy");
  });

  it("renders the head, the pending caption, and nothing capture-backed", async () => {
    const f = mockFetch({ card: liveOnlyCard() });
    vi.stubGlobal("fetch", f);
    const { container, qc } = renderLiveOnly();
    await waitFor(() => expect(screen.getByTestId("session-capture-pending")).toBeTruthy());
    expect(screen.getByTestId("session-live-state").textContent).toContain("idle");
    expect(screen.getByTestId("continue-in-terminal").textContent).toBe("Open terminal");
    expect(screen.queryByTestId("session-unsaved")).toBeNull();
    const ids = [...container.querySelectorAll('[data-testid^="session-sec-"]')].map((el) =>
      el.getAttribute("data-testid"),
    );
    expect(ids).toEqual([]);
    // Once the card says live-only the detail bundle (which would only 404
    // for a session with no capture) is held off: a bridge invalidation of
    // the ["session"] prefix (session.state / slate.updated) refetches
    // nothing. (The very first paint may still fire it in parallel with the
    // card, as for every session, before the card has said what it is.)
    f.mockClear();
    await qc.invalidateQueries({ queryKey: ["session"] });
    const urls = f.mock.calls.map((c) => String(c[0]));
    expect(urls.some((u) => u.endsWith(`/api/sessions/${SID}`))).toBe(false);
  });

  it("a live-only card with no terminal of kb goes on in the launcher", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({
        card: liveOnlyCard({
          terminal: { available: false, reason: "not running in kb-term", admitted: true },
        }),
      }),
    );
    renderLiveOnly();
    await waitFor(() => expect(screen.getByTestId("session-capture-pending")).toBeTruthy());
    expect(screen.getByTestId("continue-in-terminal").textContent).toBe("Go on");
  });

  it("leaves the live-only view by itself when the card query is invalidated and a capture exists", async () => {
    let current: unknown = liveOnlyCard();
    const inner = mockFetch({ card: null });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        if (String(url).endsWith("/card")) {
          return {
            ok: true,
            status: 200,
            statusText: "OK",
            json: async () => current,
          } as Response;
        }
        return inner(url);
      }),
    );
    const { qc } = renderLiveOnly();
    await waitFor(() => expect(screen.getByTestId("session-capture-pending")).toBeTruthy());
    expect(screen.queryByTestId("session-sec-outcome")).toBeNull();
    // The first capture lands; the bridge's session.captured handler
    // invalidates exactly this key (pinned in queryClient.test.ts).
    current = fullCard();
    await qc.invalidateQueries({ queryKey: ["sessions", "card", SID] });
    await waitFor(() => expect(screen.getByTestId("session-sec-outcome")).toBeTruthy());
    expect(screen.queryByTestId("session-capture-pending")).toBeNull();
  });

  describe("#sec-terminal", () => {
    // jsdom has no scrollIntoView: remember what the prototype carried (usually
    // nothing) and put it back, so the stub never leaks into later tests.
    const hadScroll = Object.prototype.hasOwnProperty.call(Element.prototype, "scrollIntoView");
    const origScroll = Element.prototype.scrollIntoView;
    afterEach(() => {
      vi.unstubAllGlobals();
      if (hadScroll) Element.prototype.scrollIntoView = origScroll;
      else delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    });

    function mobile() {
      vi.stubGlobal("matchMedia", (q: string) => ({
        matches: true,
        media: q,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
      }));
    }

    it.each([
      ["before the first capture", liveOnlyCard()],
      ["after it", fullCard({ terminal: { available: true, admitted: true, term_id: "abc123" } })],
    ])("an old link to it opens the page at its head, %s", async (_when, card) => {
      mobile();
      const scroll = vi.fn();
      Element.prototype.scrollIntoView = scroll;
      vi.stubGlobal("fetch", mockFetch({ card }));
      renderLiveOnly(`/sessions/${SID}#sec-terminal`);
      expect((await screen.findByTestId("continue-in-terminal")).getAttribute("href")).toBe("/terminals/abc123");
      expect(screen.queryByTestId("session-sec-terminal")).toBeNull();
      expect(scroll).not.toHaveBeenCalled();
    });
  });
});

// WAYS - the page's one filled button, and the other tool behind "...".
describe("SessionPage: go on with the session", () => {
  const withCwd = { ...(DETAIL as object), cwd: "/srv/w" };
  // The detail query (the cwd source) has been asked AND its answer rendered: a
  // fetch-call condition plus a few macrotask hops, no fixed-duration sleep.
  async function detailSettled(f: ReturnType<typeof mockFetch>) {
    await waitFor(() =>
      expect(f.mock.calls.some((c) => String(c[0]).endsWith(`/api/sessions/${SID}`))).toBe(true),
    );
    for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
  }
  beforeEach(() => {
    idm.admitted = true;
  });
  const admitted = (extra: Record<string, unknown> = {}) => ({
    available: false,
    reason: "no live terminal",
    admitted: true,
    ...extra,
  });

  it("is Go on, one link to the launcher, for an admitted caller and no live terminal", async () => {
    vi.stubGlobal(
      "fetch",
      mockFetch({ card: fullCard({ terminal: admitted() }), detail: withCwd }),
    );
    renderPage();
    const door = await screen.findByTestId("continue-in-terminal");
    expect(door.textContent).toBe("Go on");
    expect(door.getAttribute("href")).toBe(`/terminals?launch=1&resume=${SID}`);
    expect(document.querySelectorAll(".kb-sp__go")).toHaveLength(1);
  });

  it("a later part whose first part has no capture opens the terminal the session runs in", async () => {
    const base = fullCard();
    const page = mockFetch({
      card: fullCard({ summary: { ...base.summary, segment_chain: [] }, terminal: admitted() }),
      detail: { ...withCwd, segment_of: "raw-session" },
    });
    const terms = { terms: [{ id: "t4", session_id: "raw-session" }] };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) =>
        String(url).endsWith("/api/terms")
          ? new Response(JSON.stringify(terms), { status: 200, headers: { "Content-Type": "application/json" } })
          : page(url),
      ),
    );
    renderPage();
    await waitFor(() => expect(screen.getByTestId("continue-in-terminal").getAttribute("href")).toBe("/terminals/t4"));
  });

  // ELSEWHERE
  it.each([
    ["outside", "Running outside kb. Go on with it where it runs."],
    ["inside", "Running inside one of your terminals."],
  ])("a session that runs %s has a line in place of the button, and the second copy behind ...", async (place, words) => {
    const page = mockFetch({ card: fullCard({ terminal: admitted() }), detail: withCwd });
    const live = { session_id: SID, harness: "claude", state: "working", source: "hook", place, since_unix: 1, blocked: false };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) =>
        String(url).includes("live-status") ? new Response(JSON.stringify({ sessions: [live] }), { status: 200 }) : page(url),
      ),
    );
    renderPage();
    expect((await screen.findByTestId("running-elsewhere")).textContent).toBe(words);
    expect(screen.queryByTestId("continue-in-terminal")).toBeNull();
    fireEvent.click(screen.getByTestId("session-more"));
    const anyway = await screen.findByTestId("session-go-anyway");
    expect(anyway.textContent).toBe("Go on here anyway");
    expect(document.getElementById(anyway.getAttribute("aria-describedby")!)!.textContent).toBe(
      "Two copies of one session could then work at the same time.",
    );
    // The one door that says it is meant: every other start of it is refused.
    fireEvent.click(anyway);
    expect((await screen.findByTestId("reader")).textContent).toBe(`/terminals?launch=1&resume=${SID}&anyway=1`);
  });

  it.each(["claude", "omp"])("a %s session outside kb can be moved here where the machine has it on", async (harness) => {
    const base = fullCard({ terminal: admitted() });
    const page = mockFetch({ card: { ...base, summary: { ...base.summary, harness } }, detail: withCwd });
    const live = { session_id: SID, harness, state: "waiting", source: "hook", place: "outside", since_unix: 1, blocked: false };
    const answer = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "Content-Type": "application/json" } });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        const u = String(url);
        if (u.includes("live-status")) return answer({ sessions: [live] });
        if (u.endsWith("/api/terms")) return answer({ terms: [], move_in: true });
        if (u.includes(`/api/terms/move/${SID}`)) return answer({ state: "ready", seen: "m1" });
        return page(url);
      }),
    );
    try {
      renderPage();
      expect((await screen.findByTestId("move-here")).textContent).toBe("Move here");
      expect(screen.queryByTestId("running-elsewhere")).toBeNull();
      // The second copy stays where it was.
      fireEvent.click(screen.getByTestId("session-more"));
      await screen.findByTestId("session-go-anyway");
    } finally {
      setMoveIn(false);
    }
  });

  it.each(["claude", "omp"])("a %s session that was silent for two days and still runs does not read as ended", async (harness) => {
    const base = fullCard({ terminal: admitted() });
    const page = mockFetch({
      card: { ...base, summary: { ...base.summary, harness }, live: { available: true, state: "presumed_ended", since_secs: 172800 } },
      detail: withCwd,
    });
    const live = { session_id: SID, harness, state: "presumed_ended", source: "capture", place: "outside", since_unix: 1, blocked: false };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) =>
        String(url).includes("live-status") ? new Response(JSON.stringify({ sessions: [live] }), { status: 200 }) : page(url),
      ),
    );
    renderPage();
    await screen.findByTestId("running-elsewhere");
    expect(screen.queryByTestId("continue-in-terminal")).toBeNull();
    expect(screen.getByTestId("session-live-state").textContent).toContain("idle");
    expect(screen.getByTestId("session-facts").textContent).not.toContain("ended");
  });

  it("Go on here anyway is offered only then", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard({ terminal: admitted() }), detail: withCwd }));
    renderPage();
    await screen.findByTestId("continue-in-terminal");
    fireEvent.click(screen.getByTestId("session-more"));
    await screen.findByTestId("session-copy-id");
    expect(screen.queryByTestId("session-go-anyway")).toBeNull();
    expect(screen.queryByTestId("running-elsewhere")).toBeNull();
  });

  it("has no button and no error for a caller without terminals", async () => {
    idm.admitted = false;
    const f = mockFetch({
      card: fullCard({ terminal: { available: false, reason: "terminal disabled", admitted: false } }),
      detail: withCwd,
    });
    vi.stubGlobal("fetch", f);
    renderPage();
    await screen.findByTestId("session-page");
    await detailSettled(f);
    expect(screen.queryByTestId("continue-in-terminal")).toBeNull();
  });

  it.each([
    ["claude", "Continue in omp"],
    ["omp", "Continue in Claude Code"],
  ])("a %s session: the other tool is behind ... and opens its window", async (harness, label) => {
    const had = Object.getOwnPropertyDescriptor(HTMLDialogElement.prototype, "showModal");
    HTMLDialogElement.prototype.showModal = function showModal() {
      this.setAttribute("open", "");
    };
    try {
      const base = fullCard();
      vi.stubGlobal(
        "fetch",
        mockFetch({ card: fullCard({ summary: { ...base.summary, harness }, terminal: admitted() }), detail: withCwd }),
      );
      renderPage();
      const more = await screen.findByTestId("session-more");
      expect(screen.queryByText(label)).toBeNull();
      fireEvent.click(more);
      fireEvent.click(await screen.findByTestId("session-continue-in-other"));
      const dialog = await screen.findByTestId("session-handoff-dialog");
      expect(dialog.querySelector("h2")!.textContent).toBe(label);
      // The session itself goes on the same way in both tools.
      expect(screen.getByTestId("continue-in-terminal").textContent).toBe("Go on");
    } finally {
      if (had) Object.defineProperty(HTMLDialogElement.prototype, "showModal", had);
      else delete (HTMLDialogElement.prototype as { showModal?: unknown }).showModal;
    }
  });

  it("the file to resume elsewhere is behind ...", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard({ terminal: admitted() }) }));
    renderPage();
    fireEvent.click(await screen.findByTestId("session-more"));
    expect((await screen.findByTestId("session-download-bundle")).textContent).toContain("Download to resume elsewhere");
  });

  it("offers it when the session has no recorded cwd: the launcher asks for one", async () => {
    const f = mockFetch({ card: fullCard({ terminal: admitted() }) });
    vi.stubGlobal("fetch", f);
    renderPage();
    await screen.findByTestId("session-page");
    await detailSettled(f);
    expect(screen.getByTestId("continue-in-terminal")).toBeTruthy();
  });
});

// PH2-SES-A - the phone page: ONE title bar, lineage + replay + transcript behind More, Outcome open by default.
describe("SessionPage - phone", () => {
  beforeEach(() => {
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: true,
      media: q,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
    }));
  });
  afterEach(() => vi.unstubAllGlobals());

  const lineageCard = () => {
    const base = fullCard();
    return fullCard({
      summary: {
        ...(base.summary as Record<string, unknown>),
        root_session_id: "root-0001",
        continued_from: { session_id: "s-first", harness: "omp" },
        continued_in: [{ session_id: "next-0001", harness: "claude" }],
        origin: mkWay({ kind: "handover", harness: "omp", by: "unknown" }),
        ways: [mkWay({ session_id: "next-0001", title: "Way 2" }), mkWay({ session_id: "aside-0001", title: "A question", kind: "question" })],
      },
    });
  };

  it("draws one title bar [back][title][mark][More] and no desktop back paragraph", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    const { container } = renderPage();
    const bar = await screen.findByTestId("session-titlebar");
    expect(bar.querySelectorAll("h1").length).toBe(1);
    expect(container.querySelectorAll("h1").length).toBe(1);
    const back = screen.getByTestId("session-back");
    expect(bar.contains(back)).toBe(true);
    expect(back.getAttribute("aria-label")).toBe("back");
    expect(bar.querySelector('[role="img"]')).not.toBeNull();
    // The resume command is behind More; the one filled button stands directly below the bar.
    expect(screen.queryByTestId("session-copy-resume")).toBeNull();
    expect(bar.nextElementSibling).toBe(screen.getByTestId("continue-in-terminal"));
    expect(screen.getByTestId("session-more").getAttribute("aria-label")).toBe("More");
    expect(container.querySelector(".kb-sp__back")).toBeNull();
  });

  it("Outcome is open by default; Files and the other sections stay closed; the Transcript section is gone", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    const outcome = (await screen.findByTestId("session-sec-outcome")) as HTMLDetailsElement;
    expect(outcome.open).toBe(true);
    expect((screen.getByTestId("session-sec-files") as HTMLDetailsElement).open).toBe(false);
    expect(screen.queryByTestId("session-sec-transcript")).toBeNull();
  });

  it("More lists the lineage, replay and transcript links", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: lineageCard() }));
    renderPage();
    fireEvent.click(await screen.findByTestId("session-more"));
    const tree = await screen.findByTestId("session-tree-link");
    expect(tree.getAttribute("href")).toBe("/sessions/root-0001");
    // One row for each other session, a side question is none; the old lines are gone.
    const ways = screen.getAllByTestId("session-way");
    expect(ways.map((w) => w.getAttribute("href"))).toEqual(["/sessions/s-first", "/sessions/next-0001"]);
    expect(ways[1].textContent).toContain("another way, from message 12");
    expect(screen.queryByTestId("session-continued-from")).toBeNull();
    expect(screen.queryByTestId("session-continued-in")).toBeNull();
    expect(screen.getByTestId("session-transcript-replay").getAttribute("href")).toContain(`/replay/demo/${SID}`);
    await waitFor(() => expect(screen.getByTestId("session-transcript-reader")).toBeTruthy());
  });
});

describe("pageState", () => {
  const word = (live: Partial<LiveLane>) => pageState({ available: true, ...live } as LiveLane).word;
  it("speaks the words of the Terminals page, and the ended words first", () => {
    expect(word({ state: "waiting" })).toBe("idle");
    expect(word({ state: "working" })).toBe("working");
    expect(word({ state: "finished", blocked: true })).toBe("finished");
    expect(word({ state: "presumed_ended", blocked: true })).toBe("presumed ended");
    expect(pageState({ available: false } as LiveLane)).toEqual({ mark: "ended", word: "ended" });
  });
  it("one that a program holds has not ended, however long it says nothing", () => {
    for (const live of [{ available: false }, { available: true, state: "finished" }, { available: true, state: "presumed_ended" }]) {
      expect(pageState(live as LiveLane, true)).toEqual({ mark: "idle", word: "idle" });
    }
    expect(pageState({ available: true, state: "working" } as LiveLane, true).word).toBe("working");
  });
});

describe("SessionPage - the ways", () => {
  it("one block names what belongs together, in the place of continued from and in", async () => {
    const base = fullCard();
    const summary = {
      ...(base.summary as Record<string, unknown>),
      continued_from: { session_id: "s-first", harness: "claude" },
      origin: mkWay({ by: "unknown" }),
      ways: [mkWay({ session_id: "next-0001", title: "Way 3", left_at: { n: 20 } })],
      way_count: 3,
      shared: { session_id: "s-first", title: "Reader fonts", answers: 87 },
      changed_in_both: ["a.css"],
    };
    vi.stubGlobal("fetch", mockFetch({ card: fullCard({ summary }) }));
    renderPage();
    const block = await screen.findByTestId("session-sec-ways");
    expect(block.querySelector("h2")?.textContent).toBe("Ways");
    expect(screen.getByTestId("ways-this").textContent).toBe('This one: another way, from message 12 of "Reader fonts".');
    expect(screen.getAllByTestId("ways-item").map((i) => i.textContent)).toEqual(["Reader fontswhere it came from", "Way 3another way, from message 20"]);
    expect(screen.getByTestId("ways-both").querySelector("summary")?.textContent).toBe("1 file changed in both ways");
    expect(screen.queryByTestId("session-continued-from")).toBeNull();
    expect(screen.queryByTestId("session-way")).toBeNull();
  });

  it("a session that stands alone has no such block", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    await screen.findByTestId("session-sec-outcome");
    expect(screen.queryByTestId("session-sec-ways")).toBeNull();
  });
});

describe("SessionPage - desktop", () => {
  it("keeps the back paragraph, the Transcript section and an open Outcome", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    const { container } = renderPage();
    await screen.findByTestId("session-sec-transcript");
    expect(container.querySelector(".kb-sp__back")).not.toBeNull();
    expect(screen.queryByTestId("session-titlebar")).toBeNull();
    expect((screen.getByTestId("session-sec-outcome") as HTMLDetailsElement).open).toBe(true);
  });
});

describe("Rename", () => {
  function withName(base: ReturnType<typeof mockFetch>, start: string | null, refuse = false) {
    let name = start;
    const put: string[] = [];
    const f = vi.fn(async (url: string, init?: RequestInit) => {
      const u = String(url);
      if (!u.endsWith(`/api/sessions/${SID}/name`)) return base(url as never);
      if (init?.method === "PUT") {
        put.push(String(init.body));
        if (refuse) return new Response(JSON.stringify({ title: "Bad Request", detail: "Choose other words." }), { status: 400 });
        name = (JSON.parse(String(init.body)) as { name: string }).name || null;
      }
      return new Response(JSON.stringify({ session_id: SID, name }), { status: 200 });
    });
    return { f, put };
  }
  const openIt = async (): Promise<HTMLInputElement> => {
    fireEvent.click(await screen.findByTestId("session-more"));
    fireEvent.click(await screen.findByTestId("session-rename-open"));
    await screen.findByTestId("session-rename-body");
    return screen.getByLabelText("Name of the session") as HTMLInputElement;
  };

  it.each([
    ["captured", {}],
    ["live", { capture_pending: true }],
  ])("is behind ... of a %s session and gives it a name", async (_what, over) => {
    const { f, put } = withName(mockFetch({ card: fullCard(over) }), null);
    vi.stubGlobal("fetch", f);
    renderPage();
    const input = await openIt();
    // It has an automatic name: nothing to take back, and that name is not put in the field as if it were given.
    expect(input.value).toBe("");
    expect(screen.queryByTestId("session-name-back")).toBeNull();
    fireEvent.change(input, { target: { value: "x".repeat(41) } });
    expect(screen.getByRole("alert").textContent).toBe("Use at most 40 characters.");
    fireEvent.change(input, { target: { value: "Garden plan" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(screen.queryByTestId("session-rename-body")).toBeNull());
    expect(put).toEqual(['{"name":"Garden plan"}']);
  });

  it("takes the given name back with one press, and the page reads its names again", async () => {
    const base = mockFetch({ card: fullCard() });
    const { f, put } = withName(base, "Garden plan");
    vi.stubGlobal("fetch", f);
    renderPage();
    const input = await openIt();
    fireEvent.click(await screen.findByTestId("session-name-back"));
    expect(input.value).toBe("Garden plan");
    const cards = () => base.mock.calls.filter(([u]) => String(u).endsWith("/card")).length;
    const before = cards();
    await waitFor(() => expect(screen.queryByTestId("session-rename-body")).toBeNull());
    expect(put).toEqual(['{"name":""}']);
    await waitFor(() => expect(cards()).toBeGreaterThan(before));
  });

  it("says it when the name it has could not be read, and still gives it one", async () => {
    const { f, put } = withName(mockFetch({ card: fullCard() }), null);
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) =>
      String(url).endsWith("/name") && init?.method !== "PUT" ? new Response("{}", { status: 404 }) : f(url, init)));
    renderPage();
    const input = await openIt();
    await screen.findByTestId("session-name-unread", undefined, { timeout: 4000 });
    fireEvent.change(input, { target: { value: "Garden plan" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(put).toEqual(['{"name":"Garden plan"}']));
  });

  it("stays open and says why when the name was not kept", async () => {
    const { f } = withName(mockFetch({ card: fullCard() }), null, true);
    vi.stubGlobal("fetch", f);
    renderPage();
    const input = await openIt();
    fireEvent.change(input, { target: { value: "Garden plan" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect((await screen.findByTestId("session-rename-error")).textContent).toBe("Not renamed. Choose other words.");
    expect(input.value).toBe("Garden plan");
  });
});

describe("the group of a session", () => {
  const groups = [
    { id: "g1", name: "Corpora", created_unix: 1, used_unix: 1, kept: true, heading: true },
    { id: "g2", name: "Reader fonts", created_unix: 1, used_unix: 1, kept: true, heading: true },
  ];
  function withGroups(base: ReturnType<typeof mockFetch>, moved: string[]) {
    let at = "g1";
    return vi.fn(async (url: string, init?: RequestInit) => {
      const u = String(url);
      if (init?.method === "POST" && u.endsWith("/api/groups/place")) {
        moved.push(String(init.body));
        at = "g2";
        return new Response(JSON.stringify({ rev: 2 }), { status: 200 });
      }
      if (u.includes("/api/groups")) {
        const of_session = { group: at, name: groups.find((g) => g.id === at)!.name, by: "you", at_unix: 1 };
        return new Response(JSON.stringify({ rev: 1, groups, of_session: u.includes("?session=") ? of_session : undefined }), { status: 200 });
      }
      return base(url as never);
    });
  }

  it.each([
    ["a captured", {}],
    ["a live", { capture_pending: true }],
  ])("is said beside the project of %s session, leads to the group, and can be changed", async (_what, over) => {
    idm.admitted = true;
    const moved: string[] = [];
    vi.stubGlobal("fetch", withGroups(mockFetch({ card: fullCard(over) }), moved));
    renderPage();
    const fact = await screen.findByTestId("session-group");
    expect(fact.textContent).toBe("group Corpora");
    expect(within(fact).getByRole("link").getAttribute("href")).toBe("/sessions?group=g1");
    fireEvent.click(screen.getByTestId("session-more"));
    fireEvent.click(await screen.findByTestId("session-move-group"));
    const choices = await screen.findAllByTestId("group-choice");
    fireEvent.click(choices.find((c) => c.dataset.group === "g2")!);
    await waitFor(() => expect(moved).toEqual([JSON.stringify({ session: SID, group: "g2" })]));
    await waitFor(() => expect(screen.getByTestId("session-group").textContent).toBe("group Reader fonts"));
  });

  it("is asked for before the card is there, so it does not push the line later", async () => {
    const all = withGroups(mockFetch({ card: fullCard() }), []);
    vi.stubGlobal("fetch", vi.fn((url: string, init?: RequestInit) => (String(url).endsWith("/card") ? new Promise<Response>(() => {}) : all(url, init))));
    renderPage();
    await waitFor(() => expect(all.mock.calls.map(([u]) => String(u))).toEqual(expect.arrayContaining([expect.stringMatching(/\/api\/groups$/), expect.stringMatching(/\/api\/groups\?session=/)])));
    expect(screen.queryByTestId("session-facts")).toBeNull();
  });

  it("is not drawn for a daemon without groups", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    await screen.findByTestId("session-facts");
    expect(screen.queryByTestId("session-group")).toBeNull();
    fireEvent.click(screen.getByTestId("session-more"));
    expect(screen.queryByTestId("session-move-group")).toBeNull();
  });
});

describe("the documents of the project", () => {
  afterEach(() => act(forgetProjectHere));

  it("are the last thing on the quiet line, and only when the project has some", async () => {
    vi.stubGlobal("fetch", mockFetch({ card: fullCard() }));
    renderPage();
    const line = await screen.findByTestId("session-facts");
    const before = line.textContent;
    expect(screen.queryByTestId("session-project-docs")).toBeNull();
    act(() =>
      setProjectHere({ place: `session:${SID}`, onPage: true, project: "demo", label: "demo", corpora: ["plans"], outside: [] }),
    );
    const link = screen.getByTestId("session-project-docs");
    expect(link.getAttribute("href")).toBe("/?kb=plans");
    expect(line.textContent).toBe(`${before} \u00b7 Documents of demo`);
  });
});
