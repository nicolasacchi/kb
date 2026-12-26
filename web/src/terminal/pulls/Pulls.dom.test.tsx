// @vitest-environment jsdom
// The row of a terminal names the pull requests its agent opened: kb knows which, kb-code how they stand.

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const kbs = vi.hoisted(() => ({ data: [] as { code_url: string | null }[] }));
vi.mock("../../hooks/useKbs", () => ({ useKbs: () => kbs }));

const confirm = vi.hoisted(() => vi.fn(async (_: { body: unknown }) => true));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => confirm, useConfirmOptional: () => confirm }));

import { mkLive, mkTerm } from "../hub/switchTestKit";
import { joinHub, type HubRow } from "../hub/termHub";
import { mergeText } from "./pullModel";
import { PullList, PullsProvider } from "./Pulls";

const row = (sid: string | null, name: string): HubRow =>
  joinHub([mkTerm(`t-${name}`, { session_id: sid })], [], { labels: { [`t-${name}`]: name }, pins: new Set() })[0];

const NOW = Date.parse("2026-12-25T12:00:00Z");
const opened = [
  { session: "s-1", pulls: [811, 812, 813, 814, 815].map((number) => ({ repo: "acme/shop", number })) },
  { session: "s-2", pulls: [{ repo: "acme/site", number: 4 }] },
];
const open = (number: number, repo = "acme/shop") => ({
  repo,
  number,
  code_repo: "shop",
  title: `Change ${number}`,
  state: "open",
  draft: false,
  updated_at: "2026-12-25T10:00:00Z",
  checks: { passed: 20, failed: 2, running: 0, failed_names: ["lint", "e2e"] },
});
let asked: string[] = [];
let posts: { path: string; body: unknown }[] = [];
/** By the start of its address: the answer, or a status. */
let answers: Record<string, unknown> = {};

const mount = () =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PullsProvider>
        <PullList row={row("s-1", "shop")} now={NOW} />
        <PullList row={row("s-2", "site")} now={NOW} />
        <PullList row={row("s-none", "other")} now={NOW} />
        <PullList row={row(null, "unlinked")} now={NOW} />
      </PullsProvider>
    </QueryClientProvider>,
  );
const texts = (): (string | null)[] => screen.getAllByTestId("pull").map((a) => a.textContent);

beforeEach(() => {
  asked = [];
  posts = [];
  kbs.data = [{ code_url: null }, { code_url: "https://code.example/" }, { code_url: "https://code.example" }];
  answers = {
    "/api/term-pulls": { sessions: opened },
    "https://code.example/api/pulls": { schema: "kbc-pulls/1", pulls: [811, 812, 814, 815].map((n) => open(n)), unread: [] },
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init?: RequestInit) => {
      if (init?.method === "POST") {
        posts.push({ path: input, body: JSON.parse(String(init.body)) });
        return new Response(JSON.stringify({ entered: true }), { headers: { "Content-Type": "application/json" } });
      }
      asked.push(input);
      const hit = Object.entries(answers).find(([start]) => input.startsWith(start))?.[1];
      if (typeof hit === "number" || hit === undefined) return new Response(null, { status: typeof hit === "number" ? hit : 404 });
      return new Response(JSON.stringify(hit), { headers: { "Content-Type": "application/json" } });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the pull requests of a terminal", () => {
  it("each is a link that says how its checks stand, and only a session that opened some has a list", async () => {
    mount();
    await waitFor(() => expect(texts()[0]).toContain("failed"));
    // One request for all of them, although two kbs name the same kb-code.
    expect(asked.filter((u) => u.startsWith("https://"))).toHaveLength(1);
    expect(decodeURIComponent(asked.at(-1)!)).toContain("prs=acme/shop/815,acme/site/4,acme/shop/814");
    const lists = screen.getAllByTestId("pulls");
    expect(lists.map((l) => l.getAttribute("aria-label"))).toEqual(["Pull requests of shop", "Pull requests of site"]);
    expect(texts()).toEqual([
      "#815Change 8152 of 22 checks failed",
      "#814Change 8142 of 22 checks failed",
      "#812Change 8122 of 22 checks failed",
      // Nothing is known of this one: the link is all there is to say.
      "#4",
    ]);
    expect(lists[0].textContent).toContain("and 1 more");
    const first = screen.getAllByTestId("pull")[0];
    expect(first.getAttribute("href")).toBe("https://github.com/acme/shop/pull/815");
    expect(first.getAttribute("title")).toBe("Failed: lint, e2e");
  });

  it("one whose checks run can be merged when they are green: its agent is told, and the daemon waits for it", async () => {
    const running = { ...open(815), checks: { passed: 3, failed: 0, running: 2, failed_names: [] } };
    answers["https://code.example/api/pulls"] = { schema: "kbc-pulls/1", pulls: [running, open(814), open(4, "acme/site")], unread: [] };
    mount();
    // The others have checks that failed.
    const button = await screen.findByTestId("pull-merge");
    expect(button.textContent).toBe("Merge when green");
    fireEvent.click(button);
    await waitFor(() => expect(posts).toHaveLength(2));
    const text = mergeText({ repo: "acme/shop", number: 815 });
    expect(confirm.mock.calls[0]?.[0].body).toBe(text);
    expect(posts[0]).toMatchObject({ path: "/api/terms/t-shop/paste", body: { text, enter: true, if_free: true } });
    expect(posts[1]).toEqual({ path: "/api/term-pulls/merge", body: { session: "s-1", repo: "acme/shop", number: 815 } });
  });

  it("one its agent was told to merge and does not can be asked for again", async () => {
    const green = { ...open(815), checks: { passed: 5, failed: 0, running: 0, failed_names: [] } };
    answers["https://code.example/api/pulls"] = { schema: "kbc-pulls/1", pulls: [green], unread: [] };
    answers["/api/term-pulls"] = { sessions: [{ session: "s-1", pulls: [{ repo: "acme/shop", number: 815, asked: true }] }] };
    const since = (secs: number) => mkLive("s-1", { state: "waiting", since_unix: NOW / 1000 - secs });
    const at = (secs: number) => joinHub([mkTerm("t-shop", { session_id: "s-1" })], [since(secs)], { labels: {}, pins: new Set() })[0];
    const page = (secs: number) => (
      <QueryClientProvider client={qc}>
        <PullsProvider>
          <PullList row={at(secs)} now={NOW} />
        </PullsProvider>
      </QueryClientProvider>
    );
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const { rerender } = render(page(30));
    expect(await screen.findByText("told to merge it")).toBeTruthy();
    expect(screen.queryByTestId("pull-merge")).toBeNull();
    rerender(page(600));
    fireEvent.click(await screen.findByTestId("pull-merge"));
    await waitFor(() => expect(posts.map((p) => p.path)).toEqual(["/api/terms/t-shop/paste", "/api/term-pulls/merge"]));
  });

  it("without a kb-code that answers, the newest one is still a link", async () => {
    answers["https://code.example/api/pulls"] = 502;
    mount();
    await waitFor(() => expect(texts()).toEqual(["#815", "#4"]));
  });

  it("a daemon that does not know the route has no such line", async () => {
    answers["/api/term-pulls"] = 404;
    mount();
    await waitFor(() => expect(asked).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 0));
    expect(screen.queryAllByTestId("pulls")).toEqual([]);
    expect(asked).toHaveLength(1);
  });
});
