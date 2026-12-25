// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import FrontPage from "./FrontPage";
import {
  fetchDocsPage,
  fetchEchoes,
  fetchResurface,
  type DocSummary,
  type KbSummary,
} from "../api/client";
import { fetchInbox } from "../api/inbox";
import { fetchDesk } from "../api/desk";
import { fetchSlates } from "../api/slates";
import { censusRead, censusReset } from "../lib/census";

vi.mock("../api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/client")>();
  return { ...actual, fetchEchoes: vi.fn(), fetchResurface: vi.fn(), fetchDocsPage: vi.fn() };
});
vi.mock("../api/inbox", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/inbox")>();
  return { ...actual, fetchInbox: vi.fn() };
});
vi.mock("../api/desk", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/desk")>();
  return { ...actual, fetchDesk: vi.fn() };
});
vi.mock("../api/slates", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/slates")>();
  return { ...actual, fetchSlates: vi.fn(), fetchSlateBoard: vi.fn() };
});

const NOW_S = Math.floor(Date.now() / 1000);

function doc(id: string, extra: Partial<DocSummary> = {}): DocSummary {
  return {
    id,
    title: `Doc ${id}`,
    path: `${id}.html`,
    folder: "",
    source_relative: `${id}.html`,
    word_count: 500,
    mtime_unix: NOW_S - 3600,
    ...extra,
  };
}

const KBS = [{ name: "docs", doc_count: 2, memory_scope: null }] as unknown as KbSummary[];

function mount(rows: DocSummary[] = [doc("a"), doc("b", { summary: "dek of b" })]) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <FrontPage kb="docs" kbs={KBS} rows={rows} total={2} hasMore={false} loading={false} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  censusReset();
  vi.mocked(fetchEchoes).mockResolvedValue({ items: [], today: "", beliefs: [] });
  vi.mocked(fetchResurface).mockResolvedValue({
    items: [
      {
        id: "b",
        title: "Doc b",
        source_relative: "b.html",
        score: 2,
        comment_term: 1,
        read_term: 1,
        open_comments: 2,
        reasons: ["2 open comments · oldest 4d"],
      },
    ],
    now_unix: NOW_S,
  } as never);
  vi.mocked(fetchInbox).mockResolvedValue({ items: [], total_open: 0 });
  vi.mocked(fetchDesk).mockResolvedValue({ items: [], attention: 0 });
  vi.mocked(fetchSlates).mockResolvedValue([]);
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("FrontPage", () => {
  it("renders the masthead, the date, and an honest edition line", async () => {
    mount();
    expect(screen.getByRole("heading", { name: "docs" })).toBeTruthy();
    const edition = screen.getByTestId("frontpage-edition").textContent ?? "";
    expect(edition).toContain("2 artifacts");
    expect(edition).toContain("1,000 words");
    // First visit in this browser: it says so instead of inventing a count.
    expect(edition).toContain("no earlier visit on record here");
    expect(document.querySelector("time")?.textContent).toMatch(/\d{4}$/);
  });

  it("leads with the resurface item and its reason as the dateline", async () => {
    mount();
    const lead = await screen.findByTestId("frontpage-lead");
    await waitFor(() => expect(lead.textContent).toContain("2 open comments · oldest 4d"));
    expect(lead.textContent).toContain("Doc b");
    expect(lead.textContent).toContain("dek of b");
    fireEvent.click(lead.querySelector("a") as HTMLElement);
    expect(censusRead()["frontpage.lead.open"]).toBe(1);
    expect(censusRead()["frontpage.view"]).toBeGreaterThanOrEqual(1);
  });

  it("draws no story until every answer it is chosen from is in, so its lead never changes under the reader", async () => {
    let land: (v: never) => void = () => {};
    vi.mocked(fetchResurface).mockReturnValue(new Promise((res) => (land = res)) as never);
    mount();
    await waitFor(() => expect(vi.mocked(fetchInbox)).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 0));
    expect(screen.queryByTestId("frontpage-lead")).toBeNull();
    expect(screen.getByRole("status", { name: "Loading the front page" })).toBeTruthy();
    land({ items: [], now_unix: NOW_S } as never);
    expect(await screen.findByTestId("frontpage-lead")).toBeTruthy();
    expect(screen.queryByRole("status", { name: "Loading the front page" })).toBeNull();
  });

  it("a source that fails does not hold the story back", async () => {
    vi.mocked(fetchEchoes).mockRejectedValue(new Error("down"));
    mount();
    expect(await screen.findByTestId("frontpage-lead")).toBeTruthy();
  });

  it("collapses to the masthead line, remembers it per kb, and counts it", async () => {
    const first = mount();
    await screen.findByTestId("frontpage-lead");
    fireEvent.click(screen.getByTestId("frontpage-collapse"));
    expect(screen.queryByTestId("frontpage-lead")).toBeNull();
    expect(screen.getByRole("heading", { name: "docs" })).toBeTruthy();
    expect(localStorage.getItem("kb:frontpage:collapsed:docs")).toBe("1");
    expect(censusRead()["frontpage.collapse"]).toBe(1);
    first.unmount();

    mount();
    expect(screen.queryByTestId("frontpage-lead")).toBeNull();
    fireEvent.click(screen.getByTestId("frontpage-collapse"));
    expect(await screen.findByTestId("frontpage-lead")).toBeTruthy();
    expect(localStorage.getItem("kb:frontpage:collapsed:docs")).toBe("0");
  });

  it("shows open comments in the coverage rail with a link", async () => {
    vi.mocked(fetchInbox).mockResolvedValue({
      items: [
        {
          kb: "docs",
          artifact_id: "a",
          source_relative: "a.html",
          title: "Doc a",
          comment_id: "c1",
          excerpt: "please check this",
          author: "you",
          reply_count: 0,
          anchor: "file",
          stale: false,
          created_at: 1,
          updated_at: 2,
        },
      ],
      total_open: 1,
    });
    mount();
    const rail = await screen.findByLabelText("continuing coverage");
    await waitFor(() => expect(rail.textContent).toContain("1 open comment"));
    expect(rail.querySelector("a")?.getAttribute("href")).toContain("/a/docs/a.html");
  });

  it("fleet mode shows an artifact once even when a corpus returns it twice", async () => {
    const fleetKbs = [
      { name: "docs", doc_count: 3, memory_scope: null },
    ] as unknown as KbSummary[];
    const page = (docs: DocSummary[]) =>
      ({ docs, offset: 0, total: docs.length, has_more: false }) as never;
    const countLinks = async (rows: DocSummary[]) => {
      vi.mocked(fetchDocsPage).mockResolvedValue(page(rows));
      const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
      const view = render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <FrontPage kb={null} kbs={fleetKbs} rows={[]} total={0} hasMore={false} loading={false} />
          </MemoryRouter>
        </QueryClientProvider>,
      );
      await waitFor(() => expect(vi.mocked(fetchDocsPage)).toHaveBeenCalled());
      await waitFor(() =>
        expect(view.container.textContent).toContain("Doc a"),
      );
      const n = Array.from(view.container.querySelectorAll("a")).filter((a) =>
        (a.textContent ?? "").includes("Doc b"),
      ).length;
      view.unmount();
      return n;
    };
    const clean = await countLinks([doc("a", { word_count: 2000 }), doc("b", { mtime_unix: NOW_S - 99999 })]);
    const duplicated = await countLinks([
      doc("a", { word_count: 2000 }),
      doc("b", { mtime_unix: NOW_S - 99999 }),
      doc("b", { mtime_unix: NOW_S - 99999 }),
    ]);
    expect(clean).toBeGreaterThan(0);
    expect(duplicated).toBe(clean);
  });

  it("coverage rail shows questions for you, linked, only when > 0", async () => {
    const base = {
      head_seq: 1, generation: 1, updated_unix: NOW_S, closed: false, topics: [],
      counts: { now: 0, warn: 0, hand_unack: 0, ask_open: 1, take_live: 0, take_stale: 0, take_contested: 0, found: 0, idea: 0, tried: 0 },
    };
    vi.mocked(fetchSlates).mockResolvedValue([{ ...base, slug: "docs", ask_for_you: 2 }] as never);
    mount();
    const el = await screen.findByTestId("frontpage-foryou");
    expect(el.textContent).toContain("2 questions for you");
    expect(el.querySelector("a")?.getAttribute("href")).toBe("/slates/docs");
    cleanup();
    vi.mocked(fetchSlates).mockResolvedValue([{ ...base, slug: "docs", ask_for_you: 0 }] as never);
    mount();
    await screen.findByTestId("frontpage-lead");
    expect(screen.queryByTestId("frontpage-foryou")).toBeNull();
  });

  it("for-you rows ignore the kb scope and skip closed slates", async () => {
    const base = {
      head_seq: 1, generation: 1, updated_unix: NOW_S, closed: false, topics: [],
      counts: { now: 0, warn: 0, hand_unack: 0, ask_open: 1, take_live: 0, take_stale: 0, take_contested: 0, found: 0, idea: 0, tried: 0 },
    };
    vi.mocked(fetchSlates).mockResolvedValue([
      { ...base, slug: "other-project", ask_for_you: 1 },
      { ...base, slug: "shut", ask_for_you: 4, closed: true },
    ] as never);
    mount(); // kb="docs"
    const el = await screen.findByTestId("frontpage-foryou");
    expect(el.textContent).toContain("1 question for you");
    expect(el.querySelector('a[href="/slates/other-project"]')).toBeTruthy();
    expect(el.querySelector('a[href="/slates/shut"]')).toBeNull();
  });
});
