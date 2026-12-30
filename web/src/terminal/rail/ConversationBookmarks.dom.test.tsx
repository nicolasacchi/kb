// @vitest-environment jsdom
// CONV2 — the compact two-row header and the browser-local bookmarks of the Conversation tab.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
vi.mock("../clipboard", () => ({ tryWriteClipboardText: vi.fn(async () => true) }));
const detailMock = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useSessionHead", () => ({ useSessionHead: detailMock }));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirmOptional: () => vi.fn(async () => true) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: [{ id: "t1", pane_dead: false }], isLoading: false, isError: false }) }));

import { ConversationRail } from "./ConversationRail";
import { TermRailContext, type TermRailContextValue } from "./context";
import { BM_KEY_PREFIX, MAX_BOOKMARKS_PER_SESSION, resetBookmarksForTests } from "./convBookmarks";
import { mkRows, serverWindow } from "./convServer.testkit";
import { clearDrafts } from "../drafts";

const NOW = 1_700_000_000;
const SID = "sid-1";
const KEY = `${BM_KEY_PREFIX}${SID}`;
const tid = (i: number): string => `t-${i.toString(16).padStart(12, "0")}`;

function serverFetch(all: ReturnType<typeof mkRows>) {
  const gen = `${NOW - 300}-${all.length}`;
  const f = vi.fn(async (url: string) => {
    const u = new URL(url, "http://x");
    const from = u.searchParams.get("conv_from");
    const limit = Number(u.searchParams.get("conv_limit") ?? "100");
    const w = serverWindow(all, gen, { from: from === null ? undefined : Number(from), limit });
    return { ok: true, status: 200, json: async () => ({ kb: "demo", conversation: { schema: "conversation/1", unchanged: false, ...w } }) };
  });
  vi.stubGlobal("fetch", f);
  return f;
}

function mount(ctx: Partial<TermRailContextValue> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, ...ctx }}>
        <ConversationRail />
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
}

const star = (i: number): HTMLElement => screen.getAllByTestId("conv-bookmark")[i];
const rowTurns = (): string[] => screen.getAllByTestId("conv-row").map((r) => r.getAttribute("data-turn") ?? "");

beforeEach(() => {
  localStorage.clear();
  resetBookmarksForTests(undefined);
  detailMock.mockReturnValue({ detail: { source_relative: "sessions/x.html" } });
  vi.spyOn(Date, "now").mockReturnValue(NOW * 1000);
});
afterEach(() => {
  cleanup();
  clearDrafts();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  resetBookmarksForTests(undefined);
});

describe("CONV2 compact header", () => {
  it("is two rows above the list; the search field and the hint are not mounted until asked for", async () => {
    serverFetch(mkRows(3));
    const { container } = mount();
    await screen.findAllByTestId("conv-row");
    const bar = container.querySelector(".kb-convrail__bar") as HTMLElement;
    expect(bar.children.length).toBe(2);
    expect(bar.children[0].className).toContain("kb-convrail__row1");
    expect(bar.children[1].getAttribute("data-testid")).toBe("conv-pager");
    // Row 1 holds the filters, Mine only and the search toggle.
    expect(bar.children[0].querySelector('[data-testid="conv-filter-all"]')).not.toBeNull();
    expect(bar.children[0].querySelector('[data-testid="conv-filter-bookmarks"]')).not.toBeNull();
    expect(bar.children[0].querySelector('[data-testid="conv-filter-mine"]')).not.toBeNull();
    expect(bar.children[0].querySelector('[data-testid="conv-search-toggle"]')).not.toBeNull();
    // Row 2 holds the meta line (both spans) and the compact buttons.
    expect(bar.children[1].querySelector('[data-testid="conv-loaded"]')).not.toBeNull();
    expect(bar.children[1].querySelector('[data-testid="conv-fresh"]')).not.toBeNull();
    expect(bar.children[1].querySelector('[data-testid="conv-jump-first"]')).not.toBeNull();
    expect(bar.children[1].querySelector('[data-testid="conv-jump-latest"]')).not.toBeNull();
    expect(bar.children[1].querySelector('[data-testid="conv-order"]')).not.toBeNull();
    expect(screen.queryByTestId("conv-searchbar")).toBeNull();
    expect(screen.queryByTestId("conv-search")).toBeNull();
    expect(screen.queryByText(/Live capture may be off/)).toBeNull();
    expect(screen.getByTestId("conv-search-toggle").getAttribute("aria-expanded")).toBe("false");
  });

  it("DK-TERM-B desktop filter row: icon tabs in equal cells, Mine as a User icon, the names kept", async () => {
    serverFetch(mkRows(3));
    const { container } = mount();
    await screen.findAllByTestId("conv-row");
    const row1 = container.querySelector(".kb-convrail__row1") as HTMLElement;
    expect(row1.querySelectorAll(".kb-convrail__row1").length).toBe(0);
    const group = row1.querySelector('[role="radiogroup"]') as HTMLElement;
    expect(group.classList.contains("kb-convrail__filters--cells")).toBe(true);
    for (const [f, name] of [
      ["all", "All"],
      ["questions", "Questions"],
      ["answers", "Answers"],
    ] as const) {
      const tab = screen.getByTestId(`conv-filter-${f}`);
      expect(tab.getAttribute("role")).toBe("radio");
      expect(tab.classList.contains("kb-convrail__tab--cell")).toBe(true);
      expect(tab.querySelector("svg")).not.toBeNull();
      expect(tab.getAttribute("aria-label")).toBe(name);
      // The word stays in the DOM (shown only on the selected tab, by CSS).
      expect(tab.querySelector(".kb-convrail__tabname")?.textContent).toBe(name);
    }
    expect(screen.getByTestId("conv-filter-all").getAttribute("aria-checked")).toBe("true");
    const mine = screen.getByTestId("conv-filter-mine");
    expect(mine.textContent).toBe("");
    expect(mine.querySelector("svg")).not.toBeNull();
    expect(mine.getAttribute("aria-label")).toBe("Mine only");
    expect(mine.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(mine);
    expect(mine.getAttribute("aria-pressed")).toBe("true");
    // Opening search adds a row below; row 1 keeps its four tabs, Mine and the toggle.
    fireEvent.click(screen.getByTestId("conv-search-toggle"));
    expect(container.querySelectorAll(".kb-convrail__row1").length).toBe(1);
    expect(row1.querySelectorAll("button").length).toBe(row1.querySelectorAll('[role="radio"]').length + 2);
  });

  it("the compact buttons keep their full names in aria-label and title", async () => {
    serverFetch(mkRows(130));
    mount();
    await screen.findAllByTestId("conv-row");
    for (const [testid, name] of [
      ["conv-order", "Newest first"],
      ["conv-jump-first", "Jump to oldest"],
      ["conv-jump-latest", "Jump to latest"],
    ] as const) {
      const b = screen.getByTestId(testid);
      expect(b.getAttribute("aria-label")).toBe(name);
      expect(b.getAttribute("title")).toBeTruthy();
    }
  });

  it("the search toggle mounts the field with its count; closing it clears the query", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    const toggle = screen.getByTestId("conv-search-toggle");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("conv-search")).toBeTruthy();
    expect(screen.getByTestId("conv-search-prev")).toBeTruthy();
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "prompt 2" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    fireEvent.click(toggle);
    expect(screen.queryByTestId("conv-search")).toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    // The cleared query leaves no match marks behind.
    expect(screen.getAllByTestId("conv-row").every((r) => !r.hasAttribute("data-match"))).toBe(true);
  });

  it("the hint toggle shows and hides the unchanged live-capture text", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    const t = screen.getByTestId("conv-hint-toggle");
    expect(t.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(t);
    expect(t.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("Live capture may be off: new turns appear after the next capture.")).toBeTruthy();
    fireEvent.click(t);
    expect(screen.queryByText(/Live capture may be off/)).toBeNull();
  });

  it("progress, reset and page-note lines render only when present", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    for (const t of ["conv-progress", "conv-reset", "conv-page-note", "conv-stale", "conv-bm-cap", "conv-bm-missing"]) {
      expect(screen.queryByTestId(t)).toBeNull();
    }
  });
});

describe("CONV2 bookmarks", () => {
  it("a star toggles aria-pressed, stores only the turn id under the session key, and makes no request", async () => {
    const f = serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    const calls = f.mock.calls.length;
    expect(star(1).getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(star(1));
    expect(star(1).getAttribute("aria-pressed")).toBe("true");
    expect(JSON.parse(localStorage.getItem(KEY) as string)).toEqual([tid(2)]);
    expect(f.mock.calls.length).toBe(calls);
    fireEvent.click(star(1));
    expect(star(1).getAttribute("aria-pressed")).toBe("false");
    expect(localStorage.getItem(KEY)).toBeNull();
    expect(f.mock.calls.length).toBe(calls);
  });

  it("a presumed binding gets no star, no Bookmarks pill and no stored key", async () => {
    serverFetch(mkRows(3));
    mount({ presumed: true });
    await screen.findAllByTestId("conv-row");
    expect(screen.queryAllByTestId("conv-bookmark")).toHaveLength(0);
    expect(screen.queryByTestId("conv-filter-bookmarks")).toBeNull();
    expect(screen.queryByTestId("conv-bm-next")).toBeNull();
    expect(Object.keys(localStorage).filter((k) => k.startsWith("kb-term-conv-bookmarks"))).toEqual([]);
  });

  it("the Bookmarks filter composes with search and Mine only", async () => {
    serverFetch(mkRows(5));
    mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(star(0));
    fireEvent.click(star(2));
    fireEvent.click(star(4));
    expect(screen.getByTestId("conv-filter-bookmarks").getAttribute("aria-label")).toBe("Bookmarks (3)");
    fireEvent.click(screen.getByTestId("conv-filter-bookmarks"));
    expect(screen.getByTestId("conv-filter-bookmarks").getAttribute("aria-checked")).toBe("true");
    expect(rowTurns()).toEqual([tid(5), tid(3), tid(1)]);
    fireEvent.click(screen.getByTestId("conv-search-toggle"));
    // Search runs only inside the bookmarked rows: prompt 2 is not bookmarked.
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "prompt 2" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("0 matches");
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "prompt 3" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    // Mine only: answers are excluded from the text searched.
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "answer 3" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    fireEvent.click(screen.getByTestId("conv-filter-mine"));
    expect(screen.getByTestId("conv-search-count").textContent).toBe("0 matches");
    expect(rowTurns()).toEqual([tid(5), tid(3), tid(1)]);
  });

  it("next/previous step through the held bookmarked rows and wrap", async () => {
    serverFetch(mkRows(5));
    mount();
    await screen.findAllByTestId("conv-row");
    expect(screen.queryByTestId("conv-bm-next")).toBeNull();
    fireEvent.click(star(1));
    fireEvent.click(star(3));
    const cursor = (): string | undefined =>
      screen.getAllByTestId("conv-row").find((r) => r.getAttribute("data-bm-cursor") === "true")?.getAttribute("data-turn") ?? undefined;
    expect(cursor()).toBeUndefined();
    fireEvent.click(screen.getByTestId("conv-bm-next"));
    // Down the screen, where the newest is on top.
    expect(cursor()).toBe(tid(4));
    fireEvent.click(screen.getByTestId("conv-bm-next"));
    expect(cursor()).toBe(tid(2));
    fireEvent.click(screen.getByTestId("conv-bm-next"));
    expect(cursor()).toBe(tid(4));
    fireEvent.click(screen.getByTestId("conv-bm-prev"));
    expect(cursor()).toBe(tid(2));
    fireEvent.click(screen.getByTestId("conv-bm-prev"));
    expect(cursor()).toBe(tid(4));
  });

  it("a bookmarked turn that is not loaded is kept and offers Load all, bounded by the existing cap", async () => {
    // Turns 1..30 sit on the older page of a 130-turn session; only 31..130 are held first.
    localStorage.setItem(KEY, JSON.stringify([tid(5), tid(120), "t-ffffffffffff"]));
    serverFetch(mkRows(130));
    mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-filter-bookmarks"));
    expect(rowTurns()).toEqual([tid(120)]);
    expect(screen.getByTestId("conv-bm-missing").textContent).toContain("2 bookmarked turns not loaded");
    fireEvent.click(screen.getByTestId("conv-bm-load-all"));
    await waitFor(() => expect(screen.getByTestId("conv-loaded").textContent).toBe("130 of 130 turns loaded"));
    expect(rowTurns()).toEqual([tid(120), tid(5)]);
    // The id the session no longer has stays stored and is named, without a button.
    expect(screen.getByTestId("conv-bm-missing").textContent).toContain("1 bookmarked turn not loaded");
    expect(screen.queryByTestId("conv-bm-load-all")).toBeNull();
    expect(JSON.parse(localStorage.getItem(KEY) as string)).toEqual([tid(5), tid(120), "t-ffffffffffff"]);
  });

  it("bookmarks survive a remount (reload) of the rail", async () => {
    serverFetch(mkRows(3));
    const first = mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(star(0));
    first.unmount();
    resetBookmarksForTests(undefined);
    mount();
    await screen.findAllByTestId("conv-row");
    expect(star(0).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(screen.getByTestId("conv-filter-bookmarks"));
    expect(rowTurns()).toEqual([tid(3)]);
  });

  it("at the cap a further star is refused and the limit is said", async () => {
    const seeded = Array.from({ length: MAX_BOOKMARKS_PER_SESSION }, (_, i) => tid(1000 + i));
    localStorage.setItem(KEY, JSON.stringify(seeded));
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    expect(screen.getByTestId("conv-bm-cap").textContent).toContain("200");
    fireEvent.click(star(0));
    expect(star(0).getAttribute("aria-pressed")).toBe("false");
    expect(JSON.parse(localStorage.getItem(KEY) as string)).toEqual(seeded);
  });

  it("an empty Bookmarks filter says so and Show all returns to the list", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-filter-bookmarks"));
    expect(screen.queryAllByTestId("conv-row")).toHaveLength(0);
    expect(screen.getByText("No bookmarked turns")).toBeTruthy();
    fireEvent.click(screen.getByText("Show all"));
    expect(screen.getAllByTestId("conv-row")).toHaveLength(3);
  });

  it("the bookmark cursor marks its row and clears once that row is unbookmarked", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(star(1));
    fireEvent.click(screen.getByTestId("conv-bm-next"));
    const marked = (): string[] => screen.getAllByTestId("conv-row").filter((r) => r.getAttribute("data-bm-cursor") === "true").map((r) => r.getAttribute("data-turn") ?? "");
    expect(marked()).toEqual([tid(2)]);
    fireEvent.click(star(1));
    expect(marked()).toEqual([]);
  });

  it("a capture generation change resets paging but never prunes bookmarked ids", async () => {
    localStorage.setItem(KEY, JSON.stringify([tid(5), tid(120)]));
    const all = mkRows(130);
    let gen = `${NOW - 300}-130`;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        const u = new URL(url, "http://x");
        const from = u.searchParams.get("conv_from");
        const limit = Number(u.searchParams.get("conv_limit") ?? "100");
        const w = serverWindow(all, gen, { from: from === null ? undefined : Number(from), limit });
        return { ok: true, status: 200, json: async () => ({ kb: "demo", conversation: { schema: "conversation/1", unchanged: false, ...w } }) };
      }),
    );
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID }}>
          <ConversationRail />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getByTestId("conv-filter-bookmarks"));
    expect(screen.getByTestId("conv-bm-missing").textContent).toContain("1 bookmarked turn not loaded");
    gen = `${NOW - 100}-130`;
    await qc.invalidateQueries({ queryKey: ["sessions", "conversation"] });
    await waitFor(() => expect(screen.getAllByTestId("conv-row").length).toBeGreaterThan(0));
    expect(JSON.parse(localStorage.getItem(KEY) as string)).toEqual([tid(5), tid(120)]);
    expect(screen.getByTestId("conv-bm-missing").textContent).toContain("1 bookmarked turn not loaded");
    expect(rowTurns()).toEqual([tid(120)]);
  });
});
