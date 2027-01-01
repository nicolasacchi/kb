// @vitest-environment jsdom
// The Memory page over a list of 320 memories that arrives 50 at a time: what is drawn, when the next page is asked for,
// and the way back to the row a reader left.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import Memory from "./memory";
import ConfirmProvider from "../components/ConfirmProvider";
import { fetchKbs, fetchMemoryList, type RecallHit } from "../api/client";
import { installMemStorage } from "../lib/memStorage.testutil";

vi.mock("../hooks/useIsMobile", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hooks/useIsMobile")>();
  return { ...actual, useIsMobile: () => false };
});
vi.mock("../api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/client")>();
  return {
    ...actual,
    fetchMemoryList: vi.fn(),
    fetchKbs: vi.fn(async () => []),
    fetchSetAsideMemories: vi.fn(async () => ({ memories: [], total: 0 })),
    fetchMemoryPolicy: vi.fn(async () => ({ policy: "balanced" as const, drop_threshold: 0.15 })),
    fetchMemoryTriage: vi.fn(async () => ({
      items: [],
      total: 0,
      scanned: 400,
      high_salience_threshold: 0.7,
      dormant_days: 60,
    })),
  };
});

const TOTAL = 320;
const ROW = 52;
const ALL: RecallHit[] = Array.from({ length: TOTAL }, (_, i) => ({
  id: `id-${i}`,
  kb: "mem",
  title: `Fact ${i}`,
  path: `/srv/mem/${i}.html`,
  source_relative: `${i}.html`,
  score: 0.5,
  salience: 0.5,
  pinned: false,
  global: true,
  linked_kbs: [],
  recall_count: 0,
  recall_used_count: 0,
  recall_weekly: [],
}));

/** The page as a list of all, one under the other. */
const LIST = "/memory?scope=global";
const newClient = () => new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
const page = (client = newClient(), at = LIST) =>
  render(
    <QueryClientProvider client={client}>
      <ConfirmProvider>
        <MemoryRouter initialEntries={[at]}>
          <main id="main">
            <section className="view">
              <Memory />
            </section>
          </main>
        </MemoryRouter>
      </ConfirmProvider>
    </QueryClientProvider>,
  );

// The page itself scrolls, as in the app shell.
const column = () => document.querySelector<HTMLElement>("#main > .view")!;
const scrollTo = (y: number) => {
  column().scrollTop = y;
  fireEvent.scroll(column());
};
const asked = () => vi.mocked(fetchMemoryList).mock.calls.map(([o]) => o.cursor);
/** `n` memories are here: as many pages were answered, and the button below offers the next one. */
const loaded = async (n: number) => {
  await waitFor(() => expect(asked()).toHaveLength(n / 50));
  await waitFor(() => expect(screen.getByTestId("memory-more-rows").textContent).toBe("Show more memories"));
};

beforeEach(() => {
  installMemStorage();
  vi.mocked(fetchMemoryList).mockReset();
  vi.mocked(fetchMemoryList).mockImplementation(async ({ cursor, limit }) => {
    const from = Number(cursor ?? 0);
    const next = from + limit;
    return {
      hits: ALL.slice(from, next),
      total: TOTAL,
      ms: 1,
      ...(next < TOTAL ? { next_cursor: String(next) } : {}),
    };
  });
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  // jsdom lays nothing out: the page is 800 px tall, each row 52, and the list moves up as it is scrolled.
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(800);
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(ROW);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return new DOMRect(0, this.classList.contains("kb-memlist") ? -column().scrollTop : 0, 0, 0);
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("Memory: page after page", () => {
  it("every page asks for the chosen project", async () => {
    vi.mocked(fetchKbs).mockResolvedValueOnce([
      { name: "memory-alpha", kind: "memory", memory_scope: "project" },
      { name: "memory-beta", kind: "memory", memory_scope: "project" },
    ] as never);
    page(newClient(), "/memory?scope=project&project=memory-beta");
    await loaded(50);
    scrollTo(32 * ROW);
    await loaded(100);
    const calls = vi.mocked(fetchMemoryList).mock.calls.map(([o]) => [o.scope, o.project, o.cursor]);
    expect(calls).toEqual([
      ["project", "memory-beta", null],
      ["project", "memory-beta", "50"],
    ]);
  });

  it("asks for the next page near the end and not before, and draws only the rows near the window", async () => {
    page();
    await loaded(50);
    expect(screen.queryByText("Fact 0")).not.toBeNull();
    expect(screen.queryByText("Fact 40")).toBeNull();

    scrollTo(12 * ROW);
    expect(asked()).toEqual([null]);
    expect(screen.queryByText("Fact 12")).not.toBeNull();
    expect(screen.queryByText("Fact 0")).toBeNull();

    scrollTo(32 * ROW);
    await loaded(100);
    expect(asked()).toEqual([null, "50"]);
    expect(screen.getAllByTestId("memory-item").length).toBeLessThan(30);
  });

  it("brings the reader back to the row, from the cache and also when the cache is gone", async () => {
    const client = newClient();
    const first = page(client);
    await loaded(50);
    scrollTo(32 * ROW);
    await loaded(100);
    scrollTo(82 * ROW);
    await loaded(150);
    const left = 110 * ROW + 40;
    scrollTo(left);
    expect(screen.queryByText("Fact 110")).not.toBeNull();
    first.unmount();
    expect(asked()).toHaveLength(3);

    const back = page(client);
    expect(column().scrollTop).toBe(left);
    fireEvent.scroll(column());
    expect(screen.queryByText("Fact 110")).not.toBeNull();
    expect(asked()).toHaveLength(3);
    back.unmount();

    // As many rows as were loaded before, and not one page more.
    vi.mocked(fetchMemoryList).mockClear();
    page();
    await waitFor(() => expect(column().scrollTop).toBe(left));
    await loaded(150);
    expect(asked()).toEqual([null, "50", "100"]);
  });

  it("another order is asked of the daemon and starts at the top", async () => {
    page();
    await loaded(50);
    scrollTo(10 * ROW);
    fireEvent.click(screen.getByTestId("memory-menu"));
    fireEvent.click(screen.getByTestId("memory-sort-strongest"));
    expect(column().scrollTop).toBe(0);
    await waitFor(() => expect(vi.mocked(fetchMemoryList).mock.lastCall?.[0]).toMatchObject({ sort: "strongest", cursor: null }));
  });

  it("a page that fails keeps the rows, is not asked for again by itself, and comes with the button", async () => {
    page();
    await loaded(50);
    vi.mocked(fetchMemoryList).mockRejectedValueOnce(new Error("network down"));
    scrollTo(32 * ROW);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("network down"));
    scrollTo(33 * ROW);
    expect(asked()).toEqual([null, "50"]);
    expect(screen.queryByText("Fact 33")).not.toBeNull();

    // The same page once more, because of the button, and then nothing by itself.
    fireEvent.click(screen.getByTestId("memory-more-rows"));
    await waitFor(() => expect(screen.getByTestId("memory-more-rows").textContent).toBe("Show more memories"));
    expect(asked()).toEqual([null, "50", "50"]);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("End takes the keyboard to the last loaded row, which was not drawn", async () => {
    page();
    await loaded(50);
    const top = screen.getByRole("link", { name: "Fact 0" });
    top.focus();
    fireEvent.keyDown(top, { key: "End" });
    expect(document.activeElement?.textContent).toBe("Fact 49");
    // Scrolled away, the row with the focus stays in the page.
    scrollTo(5 * ROW);
    expect(document.activeElement?.textContent).toBe("Fact 49");
  });
});
