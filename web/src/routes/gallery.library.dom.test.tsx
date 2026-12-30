// @vitest-environment jsdom
// The Library as it opens: what was being read, then the documents by folder; one filled button, one field, and the
// filters behind a button.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import ConfirmProvider from "../components/ConfirmProvider";
import Gallery from "./gallery";

const m = vi.hoisted(() => ({ mobile: false }));
vi.mock("../api/sse", () => ({ sse: { subscribeEvent: () => () => {}, onResync: () => () => {} } }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => m.mobile }));
vi.mock("../components/FrontPage", () => ({ default: () => <div data-testid="front-page" /> }));

const doc = (id: string, folder: string, over: Record<string, unknown> = {}) => ({
  id,
  title: `Doc ${id}`,
  path: `/srv/${id}.html`,
  folder,
  source_relative: `${folder ? `${folder}/` : ""}${id}.html`,
  word_count: 1,
  mtime_unix: 1_700_000_000,
  ...over,
});
const DOCS = [
  doc("a", "plans"),
  doc("b", "home"),
  doc("c", "plans", { read_state: "in_progress", read_pct: 40, last_opened_unix: 1_700_000_100 }),
  doc("d", "plans"),
  doc("e", "plans"),
  doc("f", ""),
];
const KBS = [
  { name: "canon", path: "/srv/canon", doc_count: 6, project_slugs: [], kind: "documents", memory_scope: null },
  { name: "memory", path: "/srv/memory", doc_count: 1, project_slugs: [], kind: "memory", memory_scope: "global" },
];
const BEGUN = [
  { ...doc("c", "plans"), kb: "canon", read_state: "in_progress", read_pct: 40, last_opened_unix: 1_700_000_100 },
  { ...doc("m", ""), kb: "memory", read_state: "in_progress", read_pct: 10 },
];

let asked: URL[] = [];
let begun: unknown[] = BEGUN;
let searchAnswer: Promise<void> | null = null;
let kbsAnswer: Promise<void> | null = null;
let kbs: unknown[] = KBS;
let docs: unknown[] = DOCS;
beforeEach(() => {
  kbsAnswer = null;
  kbs = KBS;
  docs = DOCS;
  asked = [];
  begun = BEGUN;
  searchAnswer = null;
  m.mobile = false;
  localStorage.clear();
  sessionStorage.clear();
  // The one long list measures where it stands.
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL) => {
      const url = new URL(String(input), "http://localhost");
      asked.push(url);
      const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
      const path = url.pathname;
      if (path.endsWith("/api/kbs")) {
        await kbsAnswer;
        return json(kbs);
      }
      if (path.endsWith("/docs")) return json({ docs, total: docs.length, offset: 0, limit: 200, has_more: false });
      if (path.endsWith("/folders"))
        return json({
          folders: [
            { path: "home", count: 1, children: [] },
            { path: "plans", count: 4, children: [] },
          ],
        });
      if (path.endsWith("/api/search")) {
        await searchAnswer;
        return json({ hits: begun });
      }
      if (path.endsWith("/history")) return json({ entries: [] });
      if (path.endsWith("/tags")) return json([]);
      if (path.endsWith("/facets")) return json({ categories: [] });
      return json({});
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const Where = () => <output data-testid="where">{`${useLocation().pathname}${useLocation().search}`}</output>;
const mount = (url = "/?kb=canon") =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } })}>
      <MemoryRouter initialEntries={[url]}>
        <ConfirmProvider>
          <Gallery />
          <Where />
        </ConfirmProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
const where = () => screen.getByTestId("where").textContent;
const boxes = () => within(screen.getByTestId("library-groups")).getAllByRole("region").map((s) => s.getAttribute("aria-label"));

describe("the Library's opening page", () => {
  it("puts Continue reading first, then a box per folder, and no newspaper", async () => {
    mount();
    const list = await screen.findByTestId("library-groups");
    const begunBox = await screen.findByTestId("continue-reading");
    expect(begunBox.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(begunBox).getAllByRole("listitem")).toHaveLength(1);
    expect(within(begunBox).getByRole("link", { name: "Open Doc c" }).getAttribute("href")).toBe("/a/canon/plans/c.html");
    expect(begunBox.textContent).toContain("reading 40 %");
    expect(boxes()).toEqual(["plans", "home", "Not in a folder"]);
    expect(screen.queryByTestId("front-page")).toBeNull();
  });

  it("asks for what was begun in every corpus, the last opened first", async () => {
    mount();
    await screen.findByTestId("continue-reading");
    const q = asked.find((u) => u.pathname.endsWith("/api/search"))!.searchParams;
    expect([q.get("scope"), q.get("read"), q.get("sort")]).toEqual(["all", "in_progress", "opened"]);
  });

  it("a box shows three documents and the way to all of them", async () => {
    mount();
    const plans = within(await screen.findByTestId("library-groups")).getByRole("region", { name: "plans" });
    expect(within(plans).getAllByRole("listitem")).toHaveLength(3);
    expect(within(plans).getByRole("link", { name: "All 4 in this folder" }).getAttribute("href")).toBe("/?kb=canon&folder=plans");
  });

  it("has nothing for Continue reading when nothing was begun", async () => {
    begun = [];
    mount();
    await screen.findByTestId("library-groups");
    expect(screen.queryByTestId("continue-reading")).toBeNull();
  });

  it("does not let Continue reading push the documents down when it comes late", async () => {
    let answer = () => {};
    searchAnswer = new Promise((r) => (answer = r));
    const { container } = mount();
    await waitFor(() => expect(screen.getByText(/6 documents/)).toBeTruthy());
    expect(container.querySelector(".kb-loadrows")).toBeTruthy();
    expect(screen.queryByTestId("library-groups")).toBeNull();
    answer();
    await screen.findByTestId("library-groups");
    expect(screen.getByTestId("continue-reading")).toBeTruthy();
  });

  it("does not draw the documents and take them away again when the corpora are known last", async () => {
    let known = () => {};
    kbsAnswer = new Promise((r) => (known = r));
    const { container } = mount();
    await waitFor(() => expect(screen.getByText(/6 documents/)).toBeTruthy());
    expect(screen.queryByTestId("library-groups")).toBeNull();
    expect(container.querySelector(".kb-loadrows")).toBeTruthy();
    known();
    await screen.findByTestId("library-groups");
    expect(screen.getByTestId("continue-reading")).toBeTruthy();
  });

  it("an answer that comes after the documents stays away this time, and has its room the next", async () => {
    let answer = () => {};
    searchAnswer = new Promise((r) => (answer = r));
    mount();
    await screen.findByTestId("library-groups", {}, { timeout: 4000 });
    answer();
    await waitFor(() => expect(localStorage.getItem("kb:library:continue")).toBe("1"));
    expect(screen.queryByTestId("continue-reading")).toBeNull();
    cleanup();
    mount();
    expect(await screen.findByTestId("continue-reading")).toBeTruthy();
  });

  it("asks for the newest documents also when By folder was left on from the cards", async () => {
    mount("/?kb=canon&group=folder");
    await screen.findByTestId("library-groups");
    const reads = asked.filter((u) => u.pathname.endsWith("/docs"));
    expect(reads.length).toBeGreaterThan(0);
    for (const u of reads) expect(u.searchParams.get("group")).not.toBe("folder");
  });

  it("the loose documents that were opened up are still there on the way back", async () => {
    docs = [doc("p", "plans"), ...["1", "2", "3", "4", "5"].map((n) => doc(n, ""))];
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Show 2 more" }));
    const loose = () => within(screen.getByRole("region", { name: "Not in a folder" })).getAllByRole("listitem");
    expect(loose()).toHaveLength(5);
    cleanup();
    mount();
    await screen.findByTestId("library-groups");
    expect(loose()).toHaveLength(5);
  });

  it("without any corpus it says how to get one", async () => {
    kbs = [];
    mount("/");
    expect((await screen.findByRole("link", { name: "Add a knowledge base" })).getAttribute("href")).toBe("/settings#config");
  });

  it("keeps the room it had last time and shows the documents at once", async () => {
    localStorage.setItem("kb:library:continue", "2");
    searchAnswer = new Promise(() => {});
    mount();
    await screen.findByTestId("library-groups");
    const rows = screen.getByTestId("continue-reading").querySelector<HTMLElement>(".kb-lib__rows")!;
    expect(rows.style.minHeight).toBe("112px");
  });

  it("a filter or a folder turns it into one list, without Continue reading", async () => {
    mount("/?kb=canon&folder=plans");
    await screen.findByRole("list", { name: "4 documents in canon" });
    expect(screen.queryByTestId("continue-reading")).toBeNull();
    expect(screen.queryByTestId("library-groups")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "All folders" }));
    await screen.findByTestId("library-groups");
  });

  it("the newspaper is there when its view is asked for", async () => {
    mount("/?kb=canon&view=press");
    expect(await screen.findByTestId("front-page")).toBeTruthy();
    expect(screen.queryByTestId("library-groups")).toBeNull();
  });
});

describe("what can be done on the page", () => {
  it.each([false, true])("one filled button, Add, opens the capture sheet (phone: %s)", async (mobile) => {
    m.mobile = mobile;
    const opened = vi.fn();
    window.addEventListener("kb:capture.open", opened);
    const { container } = mount();
    await screen.findByTestId("library-groups");
    expect(container.querySelectorAll(".kb-lib__add")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(opened).toHaveBeenCalledTimes(1);
    window.removeEventListener("kb:capture.open", opened);
  });

  it("the field goes to the documents found, this corpus first", async () => {
    mount();
    fireEvent.change(await screen.findByRole("searchbox", { name: "Search documents" }), { target: { value: " backup plan " } });
    fireEvent.submit(screen.getByRole("search"));
    expect(where()).toBe("/search?kb=canon&q=backup+plan&kind=documents");
  });

  it.each([false, true])("one quiet link leads to Lists and notes (phone: %s)", async (mobile) => {
    m.mobile = mobile;
    mount();
    await screen.findByTestId("library-groups");
    if (mobile) fireEvent.click(screen.getByRole("button", { name: "More" }));
    const link = screen.getByRole("link", { name: "Lists and notes" });
    expect(link.getAttribute("href")).toBe("/lists?kb=canon");
    fireEvent.click(link);
    expect(where()).toBe("/lists?kb=canon");
  });

  it("the filters are behind one button, which says how many are in force", async () => {
    mount("/?kb=canon&read=read");
    await screen.findByRole("button", { name: "Filter, 1 in force" });
    expect(screen.queryByRole("group", { name: "filters" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Filter, 1 in force" }));
    const panel = screen.getByRole("dialog", { name: "Filter" });
    fireEvent.click(within(panel).getByRole("button", { name: "Last 7 days" }));
    expect(where()).toBe("/?kb=canon&read=read&since=7d");
    // Several choices in one go: it stays open, and Escape closes it.
    fireEvent.keyDown(screen.getByRole("dialog", { name: "Filter" }), { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Filter" })).toBeNull();
  });

  it("the arrow keys walk through the boxes as one list, and Enter opens", async () => {
    const { container } = mount();
    await screen.findByTestId("library-groups");
    for (let i = 0; i < 4; i += 1) fireEvent.keyDown(window, { key: "j" });
    await waitFor(() => expect(container.querySelector('[data-kb-cursor="true"]')?.textContent).toContain("Doc b"));
    fireEvent.keyDown(window, { key: "Enter" });
    expect(where()).toBe("/a/canon/home/b.html");
  });
});
