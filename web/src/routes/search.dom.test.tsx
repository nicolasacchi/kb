// @vitest-environment jsdom
// The page Search on screen: the corpus you are in first, then the rest in groups of its own, in one fixed order and
// without moving what is there; what did not answer is named; the keyboard opens the row it points at.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation, useNavigate, type NavigateFunction } from "react-router-dom";
import type { SearchHit } from "../api/client";
import type { RecollectSessionOut } from "../api/generated/RecollectSessionOut";
import type { UseSearchArgs } from "../hooks/useSearchResults";
import type { Part, WideArgs } from "../hooks/useWideSearch";
import type { CorpusRow } from "../lib/corpora";

type Here = { hits: SearchHit[]; pending: boolean; error: string | null };
const h = vi.hoisted(() => ({
  here: {} as unknown,
  wide: {} as Record<string, unknown>,
  kbs: undefined as unknown,
  phone: false,
  askedHere: [] as unknown[],
  askedWide: [] as unknown[],
  recordSearch: vi.fn(),
  retry: vi.fn(),
}));
vi.mock("../hooks/useSearchResults", () => ({
  useSearchResults: (a: unknown) => {
    h.askedHere.push(a);
    return { ms: 1, cacheHit: false, retry: h.retry, ...(h.here as object) };
  },
}));
vi.mock("../hooks/useWideSearch", () => ({
  WIDE_LIMIT: 50,
  useWideSearch: (a: WideArgs) => {
    h.askedWide.push(a);
    const off = { state: "off", rows: [], missing: [], retry: () => {} };
    return {
      documents: a.documents ? h.wide.documents : off,
      conversations: a.conversations ? h.wide.conversations : off,
      memories: a.memories ? h.wide.memories : off,
    };
  },
}));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: h.kbs, isPending: h.kbs === undefined }) }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => h.phone }));
vi.mock("../hooks/useScrollRestoration", () => ({ useScrollRestoration: () => {} }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => null }));
vi.mock("../api/history", () => ({ recordSearch: h.recordSearch }));
vi.mock("../components/search/SearchStart", () => ({ default: () => null }));
vi.mock("../components/search/ZeroHitRecovery", () => ({ default: () => <p>ideas</p> }));
vi.mock("../components/search/SearchFilter", () => ({ default: () => <p>the filters</p> }));

import { forgetLastViews, returnTarget } from "../lib/lastGalleryUrl";
import SearchRoute from "./search";

const hit = (kb: string, id: string, more: object = {}) =>
  ({ kb, id, title: id, source_relative: `${id}.html`, score: 1, tags: [], ...more }) as unknown as SearchHit;
const many = (kb: string, n: number) => Array.from({ length: n }, (_, i) => hit(kb, `${kb}-${i + 1}`));
const talk = (id: string) =>
  ({ session_id: id, kb: "sessions", display_name: `Talk ${id}`, started_at: 1, harness: "omp", project: "kb" }) as unknown as RecollectSessionOut;
const done = <T,>(rows: T[], missing: string[] = []): Part<T> => ({ state: "done", rows, missing, retry: h.retry });
const part = (state: "waiting" | "failed"): Part<never> => ({ state, rows: [], missing: [], retry: h.retry });

const KBS: CorpusRow[] = [
  { name: "books", kind: "documents" },
  { name: "memory-alpha", kind: "memory", memory_scope: "project" },
  { name: "notes", kind: "documents" },
  { name: "sessions", kind: "sessions" },
];

let go: NavigateFunction;
function Where() {
  go = useNavigate();
  const loc = useLocation();
  return <output data-testid="where">{loc.pathname + loc.search}</output>;
}
let client: QueryClient;
const tree = (url: string) => (
  <QueryClientProvider client={client}>
    <MemoryRouter initialEntries={[url]}>
      <SearchRoute />
      <Where />
    </MemoryRouter>
  </QueryClientProvider>
);
const NOTES = "/search?q=tabs&kb=notes";
const titles = () => Array.from(document.querySelectorAll(".kb-search-group__name")).map((e) => e.textContent);
const rows = () => Array.from(document.querySelectorAll(".kb-search-card__link")).map((e) => e.textContent);
const group = (id: string) => document.querySelector<HTMLElement>(`[data-part="${id}"]`)!;
const key = (k: string) => fireEvent.keyDown(document.body, { key: k });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const where = () => screen.getByTestId("where").textContent ?? "";
const lastWide = () => h.askedWide.at(-1) as WideArgs;
const lastHere = () => h.askedHere.at(-1) as UseSearchArgs;

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  h.kbs = KBS;
  h.phone = false;
  h.here = { hits: [hit("notes", "n1"), hit("notes", "n2")], pending: false, error: null } satisfies Here;
  h.wide = {
    documents: done([hit("books", "b1")]),
    conversations: done([talk("s1")]),
    memories: done([hit("memory-alpha", "m1")]),
  };
  h.askedHere = [];
  h.askedWide = [];
  h.recordSearch.mockClear();
  h.retry.mockClear();
  Element.prototype.scrollIntoView = () => {};
});
afterEach(() => {
  cleanup();
  delete (Element.prototype as Partial<Element>).scrollIntoView;
});

describe("the groups", () => {
  it("are the corpus you are in, the others, conversations and memories, in this order", () => {
    render(tree(NOTES));
    expect(titles()).toEqual(["In notes", "In other corpora", "Conversations", "Memories"]);
    expect(rows()).toEqual(["n1", "n2", "b1", "Talk s1", "m1"]);
  });

  it("the corpus you are in is asked by itself, and not again in the wide search", () => {
    render(tree(NOTES));
    expect(lastHere()).toMatchObject({ scope: "one", kb: "notes", q: "tabs" });
    expect(lastWide()).toMatchObject({ except: "notes", documents: true, conversations: true, memories: true });
  });

  it("without a corpus in the address, it is the one the header names", () => {
    h.here = { hits: [hit("books", "b9")], pending: false, error: null };
    render(tree("/search?q=tabs"));
    expect(titles()[0]).toBe("In books");
    expect(lastWide().except).toBe("books");
  });

  it("a search in every corpus has one group of documents", () => {
    h.wide.documents = done([hit("books", "b1"), hit("notes", "n1")]);
    render(tree("/search?q=tabs&scope=all"));
    expect(titles()).toEqual(["Documents", "Conversations", "Memories"]);
    expect(lastHere().kb).toBeUndefined();
    expect(lastWide().except).toBeUndefined();
  });

  it("nothing is asked before it is known what each corpus holds", () => {
    h.kbs = undefined;
    render(tree(NOTES));
    expect(lastHere().kb).toBeUndefined();
    expect(lastWide()).toMatchObject({ documents: false, conversations: false, memories: false });
    expect(titles()).toEqual([]);
  });
});

describe("while the rest is on its way", () => {
  it("what is shown is only what nothing can still be put above", () => {
    h.wide.documents = part("waiting");
    const view = render(tree(NOTES));
    // The conversations are here already, and wait for the group above them.
    expect(titles()).toEqual(["In notes"]);
    expect(screen.getByText("Looking in the other places")).toBeTruthy();
    const before = rows();
    h.wide.documents = done([hit("books", "b1")]);
    view.rerender(tree(NOTES));
    expect(rows().slice(0, before.length)).toEqual(before);
    expect(titles()).toEqual(["In notes", "In other corpora", "Conversations", "Memories"]);
    expect(screen.queryByText("Looking in the other places")).toBeNull();
  });

  it("rows of the words before do not get the new groups under them", () => {
    h.here = { hits: [hit("notes", "old")], pending: true, error: null };
    render(tree(NOTES));
    expect(titles()).toEqual(["In notes"]);
  });

  it("'Show more' keeps every group where it is", () => {
    h.here = { hits: many("notes", 50), pending: false, error: null };
    h.wide.documents = done([hit("books", "b1")]);
    render(tree(`${NOTES}&kind=documents`));
    h.here = { hits: many("notes", 50), pending: true, error: null };
    press("Show more");
    expect(where()).toContain("limit=100");
    expect(titles()).toEqual(["In notes", "In other corpora"]);
  });

  it("rows of the corpus before are not shown under the name of the new one", () => {
    render(tree(NOTES));
    expect(rows()).toContain("n1");
    h.here = { hits: [hit("notes", "n1")], pending: true, error: null };
    act(() => void go("/search?q=tabs&kb=books"));
    expect(rows()).toEqual([]);
    h.here = { hits: [hit("books", "b7")], pending: false, error: null };
    act(() => void go("/search?q=tabs&kb=books&kind=documents"));
    expect(titles()[0]).toBe("In books");
    expect(rows()[0]).toBe("b7");
  });

  it("the other corpora have their own way to more, when the first group has all of its own", () => {
    h.wide.documents = done(many("books", 50));
    render(tree(`${NOTES}&kind=documents`));
    fireEvent.click(within(group("elsewhere")).getByRole("button", { name: "Show more" }));
    expect(where()).toContain("limit=100");
    expect(lastWide().filters.limit).toBe(100);
  });

  it("nothing found here is said, and is not 'No matches' while others are asked", () => {
    h.here = { hits: [], pending: false, error: null };
    h.wide.documents = part("waiting");
    render(tree(NOTES));
    expect(screen.getByText("Nothing in notes with these words.")).toBeTruthy();
    expect(screen.queryByText("No matches")).toBeNull();
  });
});

describe("what did not answer", () => {
  it("a corpus that is late is named, and can be asked again", () => {
    h.wide.documents = done([hit("books", "b1")], ["archive", "slow-one"]);
    render(tree(NOTES));
    const box = within(group("elsewhere"));
    expect(box.getByRole("status").textContent).toContain("No answer from: archive, slow-one.");
    fireEvent.click(box.getByRole("button", { name: "Try again" }));
    expect(h.retry).toHaveBeenCalledTimes(1);
  });

  it("a part that failed says so, and the others are shown", () => {
    h.wide.conversations = part("failed");
    render(tree(NOTES));
    expect(within(group("conversations")).getByRole("status").textContent).toContain("The search in conversations did not answer.");
    expect(titles()).toEqual(["In notes", "In other corpora", "Conversations", "Memories"]);
  });

  it("without the corpus you are in, the rest still answers", () => {
    h.here = { hits: [], pending: false, error: "Internal Server Error" };
    render(tree(NOTES));
    expect(screen.getByText("notes did not answer")).toBeTruthy();
    expect(titles()).toEqual(["In other corpora", "Conversations", "Memories"]);
  });

  it("a corpus without a model offers the exact words", () => {
    h.here = { hits: [], pending: false, error: "Bad Request: kb 'notes' has no embedding_model configured" };
    render(tree(`${NOTES}&mode=semantic`));
    press("Search the exact words");
    expect(where()).toContain("mode=keyword");
  });

  it("no matches, with ideas, only when everything answered and holds nothing", () => {
    h.here = { hits: [], pending: false, error: null };
    h.wide = { documents: done([]), conversations: done([]), memories: part("failed") };
    const view = render(tree(NOTES));
    expect(screen.queryByText("No matches")).toBeNull();
    h.wide.memories = done([]);
    view.rerender(tree(NOTES));
    expect(screen.getByText("No matches")).toBeTruthy();
    expect(screen.getByText("ideas")).toBeTruthy();
  });
});

describe("the kinds", () => {
  it("All shows a few of each, and the way to the rest presses the chip", () => {
    h.here = { hits: many("notes", 9), pending: false, error: null };
    h.wide = {
      documents: done(many("books", 6)),
      conversations: done(["1", "2", "3", "4"].map(talk)),
      memories: done(many("memory-alpha", 4)),
    };
    render(tree(NOTES));
    expect(["here", "elsewhere", "conversations", "memories"].map((id) => group(id).querySelectorAll('[role="listitem"]').length)).toEqual([8, 5, 3, 3]);
    press("More conversations");
    expect(where()).toContain("kind=conversations");
    expect(titles()).toEqual(["Conversations"]);
    expect(rows()).toHaveLength(4);
    expect(screen.getByRole("button", { name: "Conversations" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("link", { name: "Look on the page Sessions" }).getAttribute("href")).toBe("/sessions?q=tabs");
  });

  it("one kind asks for that kind alone", () => {
    render(tree(`${NOTES}&kind=memories`));
    expect(lastHere().kb).toBeUndefined();
    expect(lastWide()).toMatchObject({ documents: false, conversations: false, memories: true });
    expect(screen.queryByRole("button", { name: /^Filter/ })).toBeNull();
  });

  it("an install with documents alone has no chips and asks for nothing else", () => {
    h.kbs = [{ name: "notes", kind: "documents" }];
    render(tree(NOTES));
    expect(screen.queryByRole("button", { name: "All" })).toBeNull();
    expect(lastWide()).toMatchObject({ documents: false, conversations: false, memories: false });
    expect(titles()).toEqual(["In notes"]);
  });

  it("an old address of the session transcripts shows the conversations, and lets go of its category", () => {
    render(tree(`${NOTES}&category=memory-session`));
    expect(titles()).toEqual(["Conversations"]);
    press("All");
    expect(where()).not.toContain("category");
    expect(titles()).toHaveLength(4);
  });

  it("a memory that was forgotten is not shown", () => {
    h.wide.memories = done([hit("memory-alpha", "gone", { kb_status: "forgotten" }), hit("memory-alpha", "m1")]);
    render(tree(`${NOTES}&kind=memories`));
    expect(rows()).toEqual(["m1"]);
  });
});

describe("filters", () => {
  it("are for documents: the others are not asked, and the page says it", () => {
    render(tree(`${NOTES}&tags=pm`));
    expect(lastWide()).toMatchObject({ documents: true, conversations: false, memories: false, filters: { tags: ["pm"] } });
    expect(screen.getByText("With a filter, only documents are shown.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Filter, 1 in force" })).toBeTruthy();
    press("Remove filter: Tag: pm");
    expect(where()).not.toContain("tags");
  });

  it("a folder is of one corpus: no other is asked", () => {
    render(tree(`${NOTES}&folder=plans`));
    expect(lastWide().documents).toBe(false);
    expect(titles()).toEqual(["In notes"]);
  });

  it("stay behind one button", () => {
    render(tree(NOTES));
    expect(screen.queryByText("the filters")).toBeNull();
    press("Filter");
    expect(within(screen.getByRole("dialog", { name: "Filter" })).getByText("the filters")).toBeTruthy();
  });

  it("an order that is not the usual one is named beside them", () => {
    render(tree(`${NOTES}&sort=title`));
    press("Clear filter");
    expect(where()).not.toContain("sort");
    cleanup();
    render(tree(`${NOTES}&sort=title&dir=desc`));
    expect(screen.getByRole("button", { name: "Remove filter: Order: Title, the other way round" })).toBeTruthy();
  });
});

describe("Enter", () => {
  it("says that the words are final, so the wide search need not wait", () => {
    render(tree(NOTES));
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "tabs again" } });
    press("Search");
    expect(where()).toContain("q=tabs+again");
    expect(lastWide()).toMatchObject({ q: "tabs again", entered: "tabs again" });
  });
});

describe("the keyboard", () => {
  it("opens the row it points at, in that row's own corpus", () => {
    render(tree(NOTES));
    (document.activeElement as HTMLElement).blur();
    for (let i = 0; i < 5; i++) key("j");
    expect(document.querySelector('[data-kb-cursor="true"] .kb-search-card__link')?.textContent).toBe("m1");
    key("Enter");
    expect(h.recordSearch).toHaveBeenCalledWith("notes", "tabs"); // where it was looked for, so that the page offers it again there
    expect(where()).toBe("/a/memory-alpha/m1.html");
  });

  it("goes on a conversation's page for a conversation", () => {
    render(tree(NOTES));
    (document.activeElement as HTMLElement).blur();
    for (let i = 0; i < 4; i++) key("j");
    key("Enter");
    expect(h.recordSearch).toHaveBeenCalledWith("notes", "tabs");
    expect(where()).toMatch(/^\/sessions\/s1/);
  });

  it("stays on its row when a group arrives", () => {
    h.wide.documents = part("waiting");
    const view = render(tree(NOTES));
    (document.activeElement as HTMLElement).blur();
    key("j");
    key("j");
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    h.wide.documents = done([hit("books", "b1")]);
    act(() => view.rerender(tree(NOTES)));
    expect(scrolled).not.toHaveBeenCalled();
    expect(document.querySelector('[data-kb-cursor="true"] .kb-search-card__link')?.textContent).toBe("n2");
  });

  it("the rows are one tab stop", () => {
    render(tree(NOTES));
    const links = Array.from(document.querySelectorAll(".kb-search-card__link"));
    expect(links.filter((l) => l.getAttribute("tabindex") !== "-1")).toHaveLength(1);
  });
});

describe("the way back to the results", () => {
  beforeEach(forgetLastViews);
  const back = (kb: string, id: string) => returnTarget(kb, id).to;

  it("is their exact address, for every document they show and no other", () => {
    render(tree(NOTES));
    for (const [kb, id] of [["notes", "n2"], ["books", "b1"], ["memory-alpha", "m1"]]) expect(back(kb, id)).toBe(NOTES);
    expect(back("notes", "b1")).toBe("/?kb=notes");
  });

  it("is known as soon as the first group is here", () => {
    h.wide.documents = part("waiting");
    render(tree(NOTES));
    expect(back("notes", "n1")).toBe(NOTES);
  });

  it("a search with no results is no place to go back to", () => {
    h.here = { hits: [], pending: false, error: null };
    h.wide = { documents: done([]), conversations: done([]), memories: done([]) };
    render(tree(NOTES));
    expect(back("notes", "n2")).toBe("/?kb=notes");
  });
});
