// @vitest-environment jsdom
// The Library and the app shell read ONE kb list: the first load asks for it
// once, whichever of the two mounts first, and a later visit re-reads it so the
// artifact counts keep up with the corpus.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { useKbs } from "../hooks/useKbs";
import Gallery from "./gallery";

vi.mock("../api/sse", () => ({ sse: { subscribeEvent: () => () => {}, onResync: () => () => {} } }));
// The Library's body is not under test: the bar, the opening band and the grid
// are stand-ins, the grid one printing the rows it was handed.
vi.mock("../components/GalleryViewBar", () => ({ default: () => null }));
vi.mock("../components/FrontPage", () => ({ default: () => null }));
vi.mock("../components/VirtualGrid", () => ({
  default: ({ kb, docs }: { kb: string; docs: unknown[] }) => <div data-testid="grid">{`${kb}:${docs.length}`}</div>,
}));

const KBS = [{ name: "canon", path: "/srv/canon", doc_count: 1, project_slugs: [] }];
const PAGE = {
  docs: [
    {
      id: "a",
      title: "Doc a",
      path: "a.html",
      folder: "",
      source_relative: "a.html",
      word_count: 1,
      mtime_unix: 1,
    },
  ],
  total: 1,
  offset: 0,
  limit: 200,
  has_more: false,
};

let paths: string[] = [];
const kbReads = (): number => paths.filter((p) => p.endsWith("/api/kbs")).length;

function stubDaemon(kbsStatus = 200, docs: () => { body: unknown; status?: number } = () => ({ body: PAGE }), kbs: unknown[] = KBS): void {
  paths = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string | URL) => {
      const path = String(url).split("?")[0];
      paths.push(path);
      const json = (body: unknown, status = 200) =>
        new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
      if (path.endsWith("/api/kbs")) return json(kbsStatus === 200 ? kbs : {}, kbsStatus);
      if (path.endsWith("/docs")) {
        const { body, status } = docs();
        return json(body, status);
      }
      if (path.endsWith("/history")) return json({ entries: [] });
      return json({});
    }),
  );
}

/** What the app shell does with the list: reads it on every route. */
function Shell({ library }: { library: boolean }) {
  const { data } = useKbs();
  return (
    <>
      <span data-testid="shell">{data?.length ?? 0}</span>
      {library ? <Gallery /> : null}
    </>
  );
}

function client(): QueryClient {
  // The app's own default (api/queryClient.ts): nothing goes stale by itself.
  return new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
}
const tree = (qc: QueryClient, library: boolean, at = "/") => (
  <QueryClientProvider client={qc}>
    <MemoryRouter initialEntries={[at]}>
      <Shell library={library} />
    </MemoryRouter>
  </QueryClientProvider>
);

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the Library's kb list", () => {
  it("is requested once when the shell and the Library mount together", async () => {
    stubDaemon();
    render(tree(client(), true));
    expect((await screen.findByTestId("grid")).textContent).toBe("canon:1");
    expect(kbReads()).toBe(1);
  });

  it("is requested once when the Library's chunk arrives after the list did", async () => {
    stubDaemon();
    const qc = client();
    const { rerender } = render(tree(qc, false));
    await waitFor(() => expect(screen.getByTestId("shell").textContent).toBe("1"));
    rerender(tree(qc, true));
    expect((await screen.findByTestId("grid")).textContent).toBe("canon:1");
    expect(kbReads()).toBe(1);
  });

  it("is re-read, behind the list already shown, when the Library is opened again later", async () => {
    stubDaemon();
    const qc = client();
    qc.setQueryData(["kbs"], KBS, { updatedAt: Date.now() - 60_000 });
    render(tree(qc, true));
    expect(screen.getByTestId("shell").textContent).toBe("1");
    await waitFor(() => expect(kbReads()).toBe(1));
    expect((await screen.findByTestId("grid")).textContent).toBe("canon:1");
  });

  it("shows the failure when the list never arrives", async () => {
    stubDaemon(500);
    render(tree(client(), true));
    expect((await screen.findByRole("alert")).textContent).toContain("500");
  });
});

describe("the Library's default corpus", () => {
  it("is the first one that holds documents, and nothing is asked of the memories", async () => {
    stubDaemon(200, undefined, [
      { name: "memory", path: "/srv/memory", doc_count: 1, project_slugs: [], kind: "memory", memory_scope: "global" },
      { name: "notes", path: "/srv/notes", doc_count: 1, project_slugs: [], kind: "documents", memory_scope: null },
    ]);
    render(tree(client(), true));
    expect((await screen.findByTestId("grid")).textContent).toBe("notes:1");
    expect(paths.filter((p) => p.includes("/kb/memory/"))).toEqual([]);
  });

  it("an address that names a memory corpus is still honoured", async () => {
    stubDaemon(200, undefined, [
      { name: "memory", path: "/srv/memory", doc_count: 1, project_slugs: [], kind: "memory", memory_scope: "global" },
      { name: "notes", path: "/srv/notes", doc_count: 1, project_slugs: [], kind: "documents", memory_scope: null },
    ]);
    render(tree(client(), true, "/?kb=memory"));
    expect((await screen.findByTestId("grid")).textContent).toBe("memory:1");
  });
});

describe("what the Library says when it has no artifact to show", () => {
  const NONE = { ...PAGE, docs: [], total: 0 };

  it("a filter that matches nothing is 'No matches', with the way back to everything", async () => {
    stubDaemon(200, () => ({ body: NONE }));
    render(tree(client(), true, "/?kb=canon&folder=nowhere"));
    expect(await screen.findByText("No matches")).toBeTruthy();
    expect(screen.queryByText("No artifacts yet")).toBeNull();
    expect(screen.getByRole("link", { name: "Show everything" }).getAttribute("href")).toBe("/?kb=canon");
  });

  it("an empty knowledge base says so", async () => {
    stubDaemon(200, () => ({ body: NONE }));
    render(tree(client(), true, "/?kb=canon"));
    expect(await screen.findByText("No artifacts yet")).toBeTruthy();
    expect(screen.queryByText("No matches")).toBeNull();
  });

  it("a failed read is a failure, not an empty shelf, and can be tried again", async () => {
    let down = true;
    stubDaemon(200, () => (down ? { body: {}, status: 500 } : { body: PAGE }));
    render(tree(client(), true, "/?kb=canon"));
    const retry = await screen.findByRole("button", { name: "Try again" });
    expect(screen.queryByText("No artifacts yet")).toBeNull();
    down = false;
    fireEvent.click(retry);
    expect((await screen.findByTestId("grid")).textContent).toBe("canon:1");
  });
});
