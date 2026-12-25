// @vitest-environment jsdom
// The row of a terminal names the pull requests its agent opened: kb knows which, kb-code how they stand.

import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const kbs = vi.hoisted(() => ({ data: [] as { code_url: string | null }[] }));
vi.mock("../../hooks/useKbs", () => ({ useKbs: () => kbs }));

import { PullList, PullsProvider } from "./Pulls";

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
/** By the start of its address: the answer, or a status. */
let answers: Record<string, unknown> = {};

const mount = () =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PullsProvider>
        <PullList sid="s-1" name="shop" now={NOW} />
        <PullList sid="s-2" name="site" now={NOW} />
        <PullList sid="s-none" name="other" now={NOW} />
        <PullList sid={null} name="unlinked" now={NOW} />
      </PullsProvider>
    </QueryClientProvider>,
  );
const texts = (): (string | null)[] => screen.getAllByTestId("pull").map((a) => a.textContent);

beforeEach(() => {
  asked = [];
  kbs.data = [{ code_url: null }, { code_url: "https://code.example/" }, { code_url: "https://code.example" }];
  answers = {
    "/api/term-pulls": { sessions: opened },
    "https://code.example/api/pulls": { schema: "kbc-pulls/1", pulls: [811, 812, 814, 815].map((n) => open(n)), unread: [] },
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string) => {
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
