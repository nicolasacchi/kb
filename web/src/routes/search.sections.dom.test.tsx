// @vitest-environment jsdom
// A search in all corpora on screen: documents first, the memories together,
// and the keyboard opening exactly the row it points at.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import type { SearchHit } from "../api/client";
import type { CorpusRow } from "../lib/corpora";

const h = vi.hoisted(() => ({
  hits: [] as unknown[],
  kbs: undefined as unknown,
  recordSearch: vi.fn(),
}));
vi.mock("../hooks/useSearchResults", () => ({
  useSearchResults: () => ({ hits: h.hits, pending: false, error: null, ms: 1, cacheHit: false, retry: () => {} }),
}));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: h.kbs, isPending: h.kbs === undefined }) }));
vi.mock("../hooks/useReadingProgress", () => ({ useReadingProgress: () => new Map() }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../hooks/useScrollRestoration", () => ({ useScrollRestoration: () => {} }));
vi.mock("../api/history", () => ({ recordSearch: h.recordSearch }));
vi.mock("../components/search/SearchRail", () => ({ default: () => null }));
vi.mock("../components/search/SearchSavedBar", () => ({ default: () => null }));
vi.mock("../components/search/SearchViewBar", () => ({ default: () => null }));
vi.mock("../components/search/ZeroHitRecovery", () => ({ default: () => null }));
vi.mock("../components/search/RecentMisses", () => ({ default: () => null }));
vi.mock("../components/search/SearchResultCard", () => ({
  default: ({ hit, kb }: { hit: { id: string }; kb: string }) => (
    <a className="kb-search-card__link" href="#x" data-testid="card">{`${kb}:${hit.id}`}</a>
  ),
}));

import SearchRoute from "./search";

const hit = (kb: string, id: string) => ({ kb, id, title: id, source_relative: `${id}.html`, score: 1 }) as unknown as SearchHit;
const KBS: CorpusRow[] = [
  { name: "memory-alpha", kind: "memory", memory_scope: "project" },
  { name: "memory-beta", kind: "memory", memory_scope: "project" },
  { name: "notes", kind: "documents" },
  { name: "sessions", kind: "sessions" },
];

function Where() {
  return <output data-testid="where">{useLocation().pathname}</output>;
}
const tree = (url: string) => (
  <MemoryRouter initialEntries={[url]}>
    <SearchRoute />
    <Where />
  </MemoryRouter>
);
const ALL = "/search?q=tabs&scope=all";
const titles = () => Array.from(document.querySelectorAll(".kb-search-group__name")).map((e) => e.textContent);
const cards = () => screen.getAllByTestId("card").map((e) => e.textContent);
const key = (k: string) => fireEvent.keyDown(document.body, { key: k });

beforeEach(() => {
  h.kbs = KBS;
  h.hits = [hit("notes", "same"), hit("memory-alpha", "same"), hit("notes", "n2"), hit("memory-beta", "m2")];
  h.recordSearch.mockClear();
  Element.prototype.scrollIntoView = () => {};
});
afterEach(() => {
  cleanup();
  delete (Element.prototype as Partial<Element>).scrollIntoView;
});

describe("a search in all corpora", () => {
  it("shows the documents first and the memories in one section", () => {
    render(tree(ALL));
    expect(titles()).toEqual(["notes", "Memories"]);
    expect(cards()).toEqual(["notes:same", "notes:n2", "memory-alpha:same", "memory-beta:m2"]);
  });

  it("the keyboard opens the row it points at, in that row's own corpus", () => {
    render(tree(ALL));
    (document.activeElement as HTMLElement).blur();
    for (let i = 0; i < 3; i++) key("j");
    expect(document.querySelector('[data-kb-cursor="true"]')?.textContent).toBe("memory-alpha:same");
    key("Enter");
    expect(h.recordSearch).toHaveBeenCalledWith("memory-alpha", "tabs");
    expect(screen.getByTestId("where").textContent).toBe("/a/memory-alpha/same.html");
  });

  it("does not move rows the reader is already in when the kb list arrives", () => {
    h.kbs = undefined;
    h.hits = [hit("memory-alpha", "m1"), hit("memory-alpha", "m2"), hit("notes", "n1")];
    const view = render(tree(ALL));
    (document.activeElement as HTMLElement).blur();
    expect(titles()).toEqual(["memory-alpha", "notes"]);
    key("j");
    h.kbs = KBS;
    view.rerender(tree(ALL));
    expect(titles()).toEqual(["memory-alpha", "notes"]);
    // The next answer is split.
    h.hits = [hit("memory-alpha", "m1"), hit("notes", "n1")];
    view.rerender(tree(ALL));
    expect(titles()).toEqual(["notes", "Memories"]);
  });
});

describe("the way on to memories and sessions", () => {
  const links = () =>
    Array.from(screen.queryByTestId("search-elsewhere")?.querySelectorAll("a") ?? []).map((a) => a.getAttribute("href"));

  it("is offered under the results and when there are none, with the words", () => {
    h.hits = [hit("notes", "n1")];
    render(tree("/search?q=two%20words&kb=notes"));
    expect(links()).toEqual(["/memory?q=two%20words", "/sessions?q=two%20words"]);
    cleanup();
    h.hits = [];
    render(tree("/search?q=two%20words&kb=notes"));
    expect(screen.getByText("No matches")).toBeTruthy();
    expect(links()).toEqual(["/memory?q=two%20words", "/sessions?q=two%20words"]);
  });

  it("leaves out Memory when its hits are on the page, and a page this install has nothing for", () => {
    render(tree(ALL));
    expect(links()).toEqual(["/sessions?q=tabs"]);
    cleanup();
    h.kbs = KBS.filter((k) => k.kind === "documents");
    render(tree("/search?q=tabs&kb=notes"));
    expect(screen.queryByTestId("search-elsewhere")).toBeNull();
  });

  it("is not there without a query", () => {
    render(tree("/search?kb=notes"));
    expect(screen.queryByTestId("search-elsewhere")).toBeNull();
  });
});
