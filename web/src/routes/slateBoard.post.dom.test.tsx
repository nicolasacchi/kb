// @vitest-environment jsdom
// `/slates/<board>?post=<n>`: the post is brought into view and marked once; a folded one is unfolded first; one
// the board does not draw gets one card on top; the back arrow returns to the results that sent the reader.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Link, MemoryRouter, Route, Routes, useLocation } from "react-router-dom";

const h = vi.hoisted(() => ({
  phone: false,
  board: vi.fn(),
  one: vi.fn(),
}));
vi.mock("../api/slates", async (orig) => ({
  ...(await orig<typeof import("../api/slates")>()),
  fetchSlateBoard: h.board,
  fetchSlatePostDetail: h.one,
}));
vi.mock("../api/client", async (orig) => ({
  ...(await orig<typeof import("../api/client")>()),
  fetchIdentity: async () => null,
}));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => h.phone }));
vi.mock("../hooks/useActiveKb", () => ({ useActiveKb: () => null }));
vi.mock("../hooks/useCodeUrlForKb", () => ({ useCodeUrlForKb: () => null }));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => false }));
vi.mock("../components/slate/SlateComposer", () => ({ default: () => null }));
vi.mock("../components/slate/HistoryDrawer", () => ({ default: () => null }));

import { SlateApiError } from "../api/slates";
import { useScrollRestoration } from "../hooks/useScrollRestoration";
import { whyNotShown } from "../components/slate/PostCard";
import type { Post } from "../api/generated/Post";
import SlateBoardRoute from "./slateBoard";

const card = (seq: number) => ({
  seq,
  id: `e_${seq}`,
  kind: "found",
  line: `line ${seq}`,
  who: { origin: "agent", harness: "claude-code", session_short: "ab", tag: "claude/ab" },
  age_secs: 10,
  tier: "whole",
  marks: 0,
  pinned: false,
  contested: false,
  body: null,
  marks_by: [],
  has_sketch: false,
});
const board = (seqs: number[], folded = 0) => ({
  slug: "garden",
  head_seq: 99,
  topics: [],
  sections: { now: [], warn: [], hand: [], ask: [], take: [], tried: [], found_idea: seqs.map(card) },
  folded_found_idea: folded,
  folded_now: 0,
  folded_ask: 0,
  folded_hand: 0,
});
const post = (seq: number, more: object = {}) => ({
  seq,
  id: `e_${seq}`,
  at: 1,
  kind: "found",
  line: `raw ${seq}`,
  prov: { harness: "omp", origin: "agent" },
  ...more,
});
const detail = (seq: number, thread: object[] = []) => ({ slug: "garden", post: post(seq), refs: [], thread });

/** The elements brought into view, by id. */
let shown: string[] = [];

beforeEach(() => {
  shown = [];
  h.phone = false;
  h.board.mockReset();
  h.one.mockReset();
  h.board.mockResolvedValue(board([7, 8]));
  sessionStorage.clear();
  Element.prototype.scrollIntoView = function (this: Element) {
    shown.push(this.id);
  };
});
afterEach(() => {
  cleanup();
  delete (Element.prototype as Partial<Element>).scrollIntoView;
});

function Where() {
  const loc = useLocation();
  return <output data-testid="where">{loc.pathname + loc.search}</output>;
}

const RESULTS = "/search?q=backup&kind=boards";
function Results({ to }: { to: string }) {
  const loc = useLocation();
  useScrollRestoration(loc.pathname + loc.search);
  return (
    <Link to={to} state={{ from: loc.pathname + loc.search }}>
      open
    </Link>
  );
}

/** The reader follows the same link again, on the open board. */
function Again() {
  return <Link to="/slates/garden?post=8">again</Link>;
}

function mount(url: string, to = "/slates/garden?post=7") {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[url]}>
        <main id="main">
          <div className="view">
            <Routes>
              <Route path="/search" element={<Results to={to} />} />
              <Route path="/slates/:slug" element={<SlateBoardRoute />} />
            </Routes>
          </div>
        </main>
        <Where />
        <Again />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  const view = document.querySelector<HTMLElement>("#main > .view")!;
  let top = 0;
  Object.defineProperty(view, "scrollTop", { configurable: true, get: () => top, set: (y: number) => void (top = y) });
  Object.defineProperty(view, "scrollHeight", { configurable: true, get: () => 5000 });
  return Object.assign(view, { client });
}
const where = () => screen.getByTestId("where").textContent;
const el = (seq: number) => document.getElementById(`slate-post-${seq}`)!;
const frames = () => new Promise((r) => setTimeout(r, 60));

describe("a board opened at a post", () => {
  it("brings an open post into view and marks it, once", async () => {
    mount("/slates/garden?post=8");
    await waitFor(() => expect(el(8)?.classList.contains("is-focused")).toBe(true));
    expect(el(8).classList.contains("is-flashing")).toBe(true);
    expect(el(7).classList.contains("is-focused")).toBe(false);
    await frames();
    expect(shown).toEqual(["slate-post-8"]);
    expect(document.getElementById("slate-asked")).toBeNull();
    expect(h.one).not.toHaveBeenCalled();
  });

  it("unfolds a folded post first", async () => {
    h.board.mockImplementation(async (_slug: string, o: { all?: boolean }) =>
      o.all ? board([3, 7], 0) : board([7], 1),
    );
    mount("/slates/garden?post=3");
    await waitFor(() => expect(shown).toContain("slate-post-3"));
    expect(where()).toBe("/slates/garden?post=3&older=1");
    expect(el(3).classList.contains("is-focused")).toBe(true);
    expect(h.one).not.toHaveBeenCalled();
  });

  it("puts a dropped post in one card and leaves the folded ones folded", async () => {
    h.board.mockImplementation(async () => board([7], 2));
    h.one.mockResolvedValue(detail(5, [post(6, { kind: "drop", re: 5 })]));
    mount("/slates/garden?post=5");
    await waitFor(() => expect(shown).toEqual(["slate-asked"]));
    const asked = document.getElementById("slate-asked")!;
    expect(asked.textContent).toContain("raw 5");
    expect(asked.textContent).toContain("Dropped.");
    expect(where()).toBe("/slates/garden?post=5");
    expect(h.one).toHaveBeenCalledWith("garden", 5, expect.anything());
  });

  it.each([false, true])("goes from an edited post to the newer one, opening its part (phone: %s)", async (phone) => {
    h.phone = phone;
    h.one.mockResolvedValue(detail(5, [post(8, { supersedes: 5 })]));
    mount("/slates/garden?post=5");
    const go = await screen.findByRole("button", { name: "Show post #8" });
    if (phone) {
      const part = document.querySelector<HTMLButtonElement>(".slate-col__accbtn")!;
      fireEvent.click(part);
      expect(part.getAttribute("aria-expanded")).toBe("false");
    }
    fireEvent.click(go);
    await waitFor(() => expect(shown).toContain("slate-post-8"));
    expect(where()).toBe("/slates/garden?post=8");
    expect(el(8).closest("[hidden]")).toBeNull();
    expect(document.getElementById("slate-asked")).toBeNull();
  });

  it("unfolds the carried copy an old number names", async () => {
    h.board.mockImplementation(async (_slug: string, o: { all?: boolean }) =>
      o.all ? board([4, 7]) : board([7], 1),
    );
    h.one.mockResolvedValue(detail(4));
    mount("/slates/garden?post=2");
    await waitFor(() => expect(shown).toContain("slate-post-4"));
    expect(where()).toBe("/slates/garden?post=2&older=1");
    expect(document.getElementById("slate-asked")).toBeNull();
  });

  it("puts no card on top when the post leaves the board while it is read", async () => {
    const client = mount("/slates/garden?post=8").client;
    await waitFor(() => expect(shown).toContain("slate-post-8"));
    // The page writes down that it has shown the post a moment after it did.
    await frames();
    h.board.mockResolvedValue(board([7]));
    h.one.mockResolvedValue(detail(8, [post(9, { kind: "drop", re: 8 })]));
    await act(() => client.invalidateQueries({ queryKey: ["slate", "garden"] }));
    await waitFor(() => expect(el(8)).toBeNull());
    await frames();
    expect(document.getElementById("slate-asked")).toBeNull();
    expect(h.one).not.toHaveBeenCalled();
    // Asked for again, it is answered, and the answer stays.
    fireEvent.click(screen.getByText("again"));
    expect(await screen.findByText("Dropped.")).toBeTruthy();
    await frames();
    expect(screen.queryByText("Dropped.")).not.toBeNull();
  });

  it("says that the older posts could not be read", async () => {
    h.board.mockImplementation(async (_slug: string, o: { all?: boolean }) => {
      if (o.all) throw new SlateApiError("boom", 500);
      return board([7], 1);
    });
    h.one.mockResolvedValue(detail(3));
    mount("/slates/garden?post=3");
    expect(await screen.findByText(/older posts could not be read/)).toBeTruthy();
    expect(screen.getByText("raw 3")).toBeTruthy();
  });

  it("says that it is looking while the post is read", async () => {
    h.one.mockReturnValue(new Promise(() => {}));
    mount("/slates/garden?post=5");
    expect(await screen.findByText("Looking for post 5")).toBeTruthy();
  });

  it.each([
    ["an earlier status line", { kind: "now" }, [], null, /newer one took its place/, undefined],
    ["a hand that was taken up", { kind: "hand" }, [post(6, { kind: "take", re: 5 })], null, /post #6/, 6],
    ["a take that ran out", { kind: "take" }, [], null, /No longer being worked on/, undefined],
    ["another topic", { topic: "roses" }, [], "beans", /only the topic “beans”/, undefined],
  ] as const)("names the reason for %s", (_what, more, thread, topic, words, next) => {
    const why = whyNotShown(post(5, more) as Post, thread as unknown as Post[], topic);
    expect(why.words).toMatch(words);
    expect(why.next).toBe(next);
  });

  it("says when there is no such post, and offers no retry for it", async () => {
    h.one.mockRejectedValue(new SlateApiError("bad-target", 404));
    mount("/slates/garden?post=500");
    expect(await screen.findByText(/No post #500 on this board now/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
  });

  it("names a post that could not be read and reads it again on request", async () => {
    h.one.mockRejectedValueOnce(new SlateApiError("boom", 500)).mockResolvedValue(detail(5));
    mount("/slates/garden?post=5");
    expect(await screen.findByText("Post #5 could not be read.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("raw 5")).toBeTruthy();
  });

  it.each(["abc", "0", "-4"])("asks for nothing on %s", async (raw) => {
    mount(`/slates/garden?post=${raw}`);
    await screen.findByText("line 7");
    await frames();
    expect(shown).toEqual([]);
    expect(h.one).not.toHaveBeenCalled();
    expect(document.getElementById("slate-asked")).toBeNull();
  });

  it.each([false, true])("returns to the same results and place (phone: %s)", async (phone) => {
    h.phone = phone;
    sessionStorage.setItem(`kb:scroll:${RESULTS}`, "640");
    const view = mount(RESULTS);
    await waitFor(() => expect(view.scrollTop).toBe(640));
    fireEvent.scroll(view);
    fireEvent.click(screen.getByText("open"));
    await waitFor(() => expect(shown).toContain("slate-post-7"));
    view.scrollTop = 0;
    fireEvent.click(screen.getByRole("link", { name: "Back to search results" }));
    expect(where()).toBe(RESULTS);
    await waitFor(() => expect(view.scrollTop).toBe(640));
  });

  it("keeps the way back after a rewrite of the address", async () => {
    h.board.mockImplementation(async (_slug: string, o: { all?: boolean }) =>
      o.all ? board([3, 7]) : board([7], 1),
    );
    mount(RESULTS, "/slates/garden?post=3");
    fireEvent.click(screen.getByText("open"));
    await waitFor(() => expect(shown).toContain("slate-post-3"));
    expect(screen.getByRole("link", { name: "Back to search results" }).getAttribute("href")).toBe(RESULTS);
  });

  it("a board is called board in the title of the tab, and one that is not there is said so", async () => {
    h.board.mockRejectedValue(new SlateApiError("Not Found: slate-unknown: no slate", 404, { code: "slate-unknown" } as never));
    mount("/slates/garden");
    expect((await screen.findByRole("alert")).textContent).toContain("There is no board named garden.");
    expect(document.title).toMatch(/^garden · board\b/);
    expect(document.body.textContent).not.toMatch(/slate(?!s\/garden)/i);
  });

  it("leads to all boards when nobody named where it came from", async () => {
    mount("/slates/garden?post=7");
    expect((await screen.findByRole("link", { name: "Boards" })).getAttribute("href")).toBe("/slates");
  });

  it("does not pull a new arrival to a place kept from an earlier visit", async () => {
    sessionStorage.setItem("kb:scroll:/slates/garden?post=7", "900");
    const view = mount("/slates/garden?post=7");
    await waitFor(() => expect(shown).toContain("slate-post-7"));
    await frames();
    expect(view.scrollTop).toBe(0);
  });

  it("still remembers the scroll place of the plain board", async () => {
    sessionStorage.setItem("kb:scroll:/slates/garden", "300");
    const view = mount("/slates/garden");
    await waitFor(() => expect(view.scrollTop).toBe(300));
    expect(shown).toEqual([]);
  });
});
