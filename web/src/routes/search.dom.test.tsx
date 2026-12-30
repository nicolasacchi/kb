// @vitest-environment jsdom
// The page Search on screen: the corpus you are in first, then the rest in groups of its own, in one fixed order and
// without moving what is there; what did not answer is named; the keyboard opens the row it points at.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation, useNavigate, type NavigateFunction } from "react-router-dom";
import type { SearchHit } from "../api/client";
import type { FoundAbout } from "../api/generated/FoundAbout";
import type { FoundConversation } from "../api/generated/FoundConversation";
import type { FoundPost } from "../api/generated/FoundPost";
import type { UseSearchArgs } from "../hooks/useSearchResults";
import type { Part, Thing, WideArgs } from "../hooks/useWideSearch";
import type { CorpusRow } from "../lib/corpora";

type Here = { hits: SearchHit[]; pending: boolean; error: string | null };
const h = vi.hoisted(() => ({
  here: {} as unknown,
  wide: {} as Record<string, unknown>,
  kbs: undefined as unknown,
  phone: false,
  slates: [] as { slug: string; updated_unix: number }[],
  askedHere: [] as unknown[],
  askedWide: [] as unknown[],
  words: { waiting: false } as object,
  askedWords: [] as unknown[],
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
  FEW_LIMIT: 20,
  useWideSearch: (a: WideArgs) => {
    h.askedWide.push(a);
    const off = { state: "off", rows: [], near: [], more: false, missing: [], retry: () => {} };
    return {
      reference: a.reference ? h.wide.reference : off,
      documents: a.documents ? h.wide.documents : off,
      conversations: a.conversations ? h.wide.conversations : off,
      memories: a.memories ? h.wide.memories : off,
      boards: a.boards ? h.wide.boards : off,
    };
  },
}));
vi.mock("../hooks/useSearchWords", () => ({
  useSearchWords: (a: { on: boolean }) => {
    h.askedWords.push(a);
    return a.on ? h.words : { waiting: false };
  },
}));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: h.kbs, isPending: h.kbs === undefined }) }));
vi.mock("../hooks/useSlates", () => ({ useSlates: () => ({ slates: h.slates, loading: false, error: null }) }));
vi.mock("../api/found", () => ({ fetchTalkProjects: async () => [{ project: "kb", label: "kb" }] }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => h.phone }));
vi.mock("../hooks/useScrollRestoration", () => ({ useScrollRestoration: () => {} }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => null }));
vi.mock("../api/history", () => ({ recordSearch: h.recordSearch }));
vi.mock("../components/search/SearchStart", () => ({ default: () => null }));
vi.mock("../components/search/SearchFilter", () => ({ default: () => <p>the filters</p> }));

import { forgetLastViews, returnTarget } from "../lib/lastGalleryUrl";
import SearchRoute from "./search";

const hit = (kb: string, id: string, more: object = {}) =>
  ({ kb, id, title: id, source_relative: `${id}.html`, score: 1, tags: [], ...more }) as unknown as SearchHit;
const many = (kb: string, n: number) => Array.from({ length: n }, (_, i) => hit(kb, `${kb}-${i + 1}`));
const talk = (id: string) =>
  ({
    session_id: id,
    kb: "sessions",
    title: `Talk ${id}`,
    project: "kb",
    harness: "omp",
    at_unix: 1,
    ended_unix: 1,
    how: "phrase",
    lines: [
      { who: "you", turn: "t-000000000001", at_unix: 1, text: "how many tabs" },
      { who: "tool", turn: "t-000000000002", at_unix: 1, text: "nine tabs" },
    ],
  }) as unknown as FoundConversation;
const about = (id: string) =>
  ({ session_id: id, kb: "sessions", title: `About ${id}`, project: "kb", harness: "omp", at_unix: 1, text: "windows" }) as FoundAbout;
const post = (seq: number, more: object = {}) =>
  ({
    board: "garden",
    seq,
    kind: "found",
    state: "open",
    archived: false,
    open_at: seq,
    line: `Post ${seq}`,
    words: ["tabs"],
    who: { origin: "agent", harness: "omp" },
    at: 1,
    ...more,
  }) as unknown as FoundPost;
const done = <T, N = never>(rows: T[], missing: string[] = [], near: N[] = []): Part<T, N> => ({
  state: "done",
  rows,
  near,
  more: false,
  missing,
  retry: h.retry,
});
const part = (state: "waiting" | "failed"): Part<never> => ({ state, rows: [], near: [], more: false, missing: [], retry: h.retry });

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
  return (
    <>
      <output data-testid="where">{loc.pathname + loc.search}</output>
      <output data-testid="said">{JSON.stringify(loc.state)}</output>
    </>
  );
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
/** The groups, the late lines among them, as they stand on the page. */
const parts = () => Array.from(document.querySelectorAll<HTMLElement>("[data-part]")).map((e) => e.dataset.part);
const lastWide = () => h.askedWide.at(-1) as WideArgs;
const lastHere = () => h.askedHere.at(-1) as UseSearchArgs;

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  h.kbs = KBS;
  h.phone = false;
  h.slates = [];
  h.here = { hits: [hit("notes", "n1"), hit("notes", "n2")], pending: false, error: null } satisfies Here;
  h.wide = {
    documents: done([hit("books", "b1")]),
    conversations: done([talk("s1")]),
    memories: done([hit("memory-alpha", "m1")]),
    boards: done([post(7)]),
    reference: done([]),
  };
  h.askedHere = [];
  h.askedWide = [];
  h.askedWords = [];
  h.words = { waiting: false };
  h.recordSearch.mockClear();
  h.retry.mockClear();
  Element.prototype.scrollIntoView = () => {};
});
afterEach(() => {
  cleanup();
  delete (Element.prototype as Partial<Element>).scrollIntoView;
});

describe("the groups", () => {
  it("are the corpus you are in, conversations, the other corpora, memories and boards, in this order", () => {
    h.slates = [{ slug: "garden", updated_unix: 1 }];
    render(tree(NOTES));
    expect(titles()).toEqual(["In notes", "Conversations", "In other corpora", "Memories", "Boards"]);
    expect(rows()).toEqual(["n1", "n2", "Talk s1", "b1", "m1", "Post 7"]);
  });

  it("without a board there is no chip for boards, and none is asked", () => {
    render(tree(NOTES));
    expect(screen.queryByRole("button", { name: "Boards" })).toBeNull();
    expect(lastWide().boards).toBe(false);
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
    // The memories are here already, and wait for the group above them.
    expect(titles()).toEqual(["In notes", "Conversations"]);
    expect(screen.getByText("Looking in the other places")).toBeTruthy();
    const before = rows();
    h.wide.documents = done([hit("books", "b1")]);
    view.rerender(tree(NOTES));
    expect(rows().slice(0, before.length)).toEqual(before);
    expect(titles()).toEqual(["In notes", "Conversations", "In other corpora", "Memories"]);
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

  it("nothing found here is said, and is not said of everything while others are asked", () => {
    h.here = { hits: [], pending: false, error: null };
    h.wide.documents = part("waiting");
    render(tree(NOTES));
    expect(screen.getByText("Nothing in notes with these words.")).toBeTruthy();
    expect(screen.queryByText("Nothing with these words.")).toBeNull();
  });
});

describe("a group that is late", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  const wait = (ms: number) => act(() => void vi.advanceTimersByTime(ms));

  it("hides the groups under it for three seconds, not longer", () => {
    h.wide.documents = part("waiting");
    render(tree(NOTES));
    wait(2_900);
    expect(parts()).toEqual(["here", "conversations"]);
    wait(200);
    expect(parts()).toEqual(["here", "conversations", "elsewhere", "memories"]);
    expect(group("elsewhere").textContent).toContain("Other corpora: late.");
    expect(rows()).toEqual(["n1", "n2", "Talk s1", "m1"]);
    expect((screen.getByRole("button", { name: "Show Other corpora" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it.each([0, 3])("moves no row when it comes with %i rows", (n) => {
    h.wide.documents = part("waiting");
    const view = render(tree(NOTES));
    wait(3_100);
    const line = group("elsewhere");
    const drawn = rows();
    h.wide.documents = done(many("books", n));
    act(() => view.rerender(tree(NOTES)));
    // The same line in the same place, of a fixed height (styles/search.css), and the same rows around it.
    expect(group("elsewhere")).toBe(line);
    expect(line.className).toBe("kb-search__late");
    expect(parts()).toEqual(["here", "conversations", "elsewhere", "memories"]);
    expect(rows()).toEqual(drawn);
    if (n === 0) {
      expect(line.textContent).toBe("Other corpora: nothing with these words.");
      return;
    }
    press("Show Other corpora");
    expect(rows()).toEqual(["n1", "n2", "Talk s1", "books-1", "books-2", "books-3", "m1"]);
  });

  it("that fails is said on its line, with the way to ask again", () => {
    h.wide.documents = part("waiting");
    const view = render(tree(NOTES));
    wait(3_100);
    h.wide.documents = part("failed");
    act(() => view.rerender(tree(NOTES)));
    expect(within(group("elsewhere")).getByRole("status").textContent).toBe("Other corpora: no answer.");
    press("Try again");
    expect(h.retry).toHaveBeenCalledTimes(1);
  });

  it("the corpus you are in, too: its failure does not push the others down", () => {
    h.here = { hits: [], pending: true, error: null };
    const view = render(tree(NOTES));
    wait(3_100);
    expect(parts()).toEqual(["here", "conversations", "elsewhere", "memories"]);
    h.here = { hits: [], pending: false, error: "Internal Server Error" };
    act(() => view.rerender(tree(NOTES)));
    expect(parts()).toEqual(["here", "conversations", "elsewhere", "memories"]);
    expect(screen.queryByText("notes did not answer")).toBeNull();
    expect(group("here").textContent).toContain("notes: no answer.");
  });

  it("with rows nobody has seen is not called nothing", () => {
    h.here = { hits: [], pending: false, error: null };
    h.wide = { ...h.wide, conversations: done([]), documents: part("waiting"), memories: done([]) };
    const view = render(tree(NOTES));
    wait(3_100);
    h.wide.documents = done([hit("books", "b1")]);
    act(() => view.rerender(tree(NOTES)));
    expect(screen.queryByText(/^Nothing with these words/)).toBeNull();
    expect(screen.getByRole("button", { name: "Show Other corpora" })).toBeTruthy();
  });

  it("the last group is only waited for, as nothing stands under it", () => {
    h.wide.memories = part("waiting");
    render(tree(NOTES));
    wait(3_100);
    expect(parts()).toEqual(["here", "conversations", "elsewhere"]);
    expect(screen.getByText("Looking in the other places")).toBeTruthy();
  });

  it("is a line under one kind too, and another choice starts anew", () => {
    h.wide.documents = done(many("books", 1));
    h.here = { hits: [], pending: true, error: null };
    render(tree(`${NOTES}&kind=documents`));
    expect(rows()).toEqual([]);
    wait(3_100);
    expect(group("here").textContent).toContain("notes: late.");
    expect(rows()).toEqual(["books-1"]);
    act(() => void go(`${NOTES}&kind=documents&tags=pm`));
    expect(document.querySelector(".kb-search__late")).toBeNull();
    wait(3_100);
    expect(group("here").textContent).toContain("notes: late.");
  });

  it("the keyboard goes on at the first row that Show puts there", () => {
    h.wide.documents = part("waiting");
    const view = render(tree(NOTES));
    wait(3_100);
    h.wide.documents = done(many("books", 2));
    act(() => view.rerender(tree(NOTES)));
    press("Show Other corpora");
    expect(document.activeElement?.textContent).toBe("books-1");
  });

  it("asked again after its failure, the corpus you are in does not take the others away", () => {
    h.here = { hits: [], pending: false, error: "Internal Server Error" };
    h.retry.mockImplementationOnce(() => {
      h.here = { hits: [], pending: true, error: null };
    });
    render(tree(NOTES));
    const others = rows();
    expect(others).toEqual(["Talk s1", "b1", "m1"]);
    press("Try again");
    expect(h.retry).toHaveBeenCalledTimes(1);
    expect(group("here").textContent).toContain("notes: late.");
    expect(rows()).toEqual(others);
    wait(3_100);
    expect(rows()).toEqual(others);
  });

  it("without rows it says nothing only of what was read", () => {
    h.wide.conversations = part("waiting");
    const view = render(tree(NOTES));
    wait(3_100);
    h.wide.conversations = { ...done([]), more: true };
    act(() => view.rerender(tree(NOTES)));
    expect(group("conversations").textContent).toBe("Conversations: nothing in what was read.");
  });

  it("other words start anew", () => {
    h.wide.documents = part("waiting");
    render(tree(NOTES));
    wait(3_100);
    expect(document.querySelector(".kb-search__late")).not.toBeNull();
    act(() => void go("/search?q=other&kb=notes"));
    expect(document.querySelector(".kb-search__late")).toBeNull();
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
    expect(titles()).toEqual(["In notes", "Conversations", "In other corpora", "Memories"]);
  });

  it("without the corpus you are in, the rest still answers", () => {
    h.here = { hits: [], pending: false, error: "Internal Server Error" };
    render(tree(NOTES));
    expect(screen.getByText("notes did not answer")).toBeTruthy();
    expect(titles()).toEqual(["Conversations", "In other corpora", "Memories"]);
  });

  it("a corpus without a model offers the exact words", () => {
    h.here = { hits: [], pending: false, error: "Bad Request: kb 'notes' has no embedding_model configured" };
    render(tree(`${NOTES}&mode=semantic`));
    press("Search the exact words");
    expect(where()).toContain("mode=keyword");
  });

  it("nothing is said of everything only when all is here, and what did not answer is part of the sentence", () => {
    h.here = { hits: [], pending: false, error: null };
    h.wide = { documents: done([]), conversations: done([]), memories: part("waiting") };
    const view = render(tree(NOTES));
    expect(screen.queryByText(/^Nothing with these words/)).toBeNull();
    h.wide.memories = part("failed");
    act(() => view.rerender(tree(NOTES)));
    expect(screen.getByText("Nothing with these words in what answered.")).toBeTruthy();
    expect(screen.getByText(/The memories did not answer/)).toBeTruthy();
    h.wide.memories = done([]);
    act(() => view.rerender(tree(NOTES)));
    expect(screen.getByText("Nothing with these words.")).toBeTruthy();
  });

  it("conversations that were not read are said where nothing was found, and only there", () => {
    h.wide.conversations = { ...done([]), more: true };
    render(tree(NOTES));
    expect(screen.queryByText(/Not every conversation was read/)).toBeNull();
    cleanup();
    h.here = { hits: [], pending: false, error: null };
    h.wide = { ...h.wide, documents: done([]), memories: done([]) };
    render(tree(NOTES));
    expect(screen.getByText(/Not every conversation was read/)).toBeTruthy();
    cleanup();
    render(tree(`${NOTES}&kind=conversations`));
    expect(screen.getByText(/Not every conversation was read/)).toBeTruthy();
  });

  it("a list of memories that is cut says that there may be more", () => {
    h.wide.memories = done(many("memory-alpha", 20));
    render(tree(`${NOTES}&kind=memories`));
    expect(within(group("memories")).getByText(/There may be more/)).toBeTruthy();
    cleanup();
    h.wide.memories = done(many("memory-alpha", 19));
    render(tree(`${NOTES}&kind=memories`));
    expect(screen.queryByText(/There may be more/)).toBeNull();
  });

  it("a text that is too long for conversations is not asked there, and it is said without a way to try again", () => {
    render(tree(`/search?q=${"x".repeat(501)}&kb=notes`));
    expect(lastWide()).toMatchObject({ conversations: false, documents: true });
    const box = within(group("conversations"));
    expect(box.getByRole("status").textContent).toBe("This text is too long to be looked for here. Try a part of it.");
    expect(box.queryByRole("button")).toBeNull();
  });

  it("what is only near is behind one line, and the nearest word is proposed, never searched by itself", () => {
    h.words = { waiting: false, answer: { missing: ["rasberry"], near: { text: "raspberry", changed: [] }, each_found: false } };
    h.here = { hits: [hit("notes", "n9", { title: "The raspberry", by_meaning: true })], pending: false, error: null };
    h.wide = { documents: done([]), conversations: done([]), memories: done([]) };
    render(tree("/search?q=rasberry&kb=notes"));
    expect(rows()).toEqual([]);
    expect(where()).toContain("q=rasberry");
    press("Close matches");
    expect(rows()).toEqual(["The raspberry"]);
    press("Search “raspberry”?");
    expect(where()).toContain("q=raspberry");
  });

  it("the words are asked about only when little was found, and of the kinds that were searched", () => {
    const last = () => h.askedWords.at(-1) as { on: boolean; kinds: string[] };
    render(tree(NOTES));
    expect(last().on).toBe(false);
    cleanup();
    h.here = { hits: [], pending: false, error: null };
    h.wide = { ...h.wide, documents: done([hit("books", "b1")]), conversations: done([]), memories: done([]) };
    const view = render(tree(NOTES));
    expect(last()).toMatchObject({ on: true, kinds: ["documents", "conversations", "memories"] });
    // One that is still waited for can bring more.
    h.wide.memories = part("waiting");
    act(() => view.rerender(tree(NOTES)));
    expect(last().on).toBe(false);
    cleanup();
    render(tree(`${NOTES}&kind=conversations`));
    expect(last()).toMatchObject({ on: true, kinds: ["conversations"] });
    cleanup();
    render(tree("/search?q=3f2a9c01b7de&kb=notes&kind=conversations"));
    expect(last().on).toBe(false);
  });

  it("a folder is of one corpus, so only that corpus is asked about the words", () => {
    const last = () => h.askedWords.at(-1) as { on: boolean; kb?: string };
    h.here = { hits: [], pending: false, error: null };
    h.wide = { ...h.wide, documents: done([]) };
    render(tree("/search?q=tarte&kb=notes&kind=documents&folder=a"));
    expect(last()).toMatchObject({ on: true, kb: "notes" });
    cleanup();
    render(tree("/search?q=tarte&kb=notes&kind=documents"));
    expect(last().on).toBe(true);
    expect(last().kb).toBeUndefined();
  });

  it("a conversation or a post that was found has every word, so none is called missing", () => {
    const last = () => h.askedWords.at(-1) as { on: boolean };
    h.slates = [{ slug: "garden", updated_unix: 1 }];
    h.here = { hits: [], pending: false, error: null };
    const empty = { ...h.wide, documents: done([]), conversations: done([]), memories: done([]), boards: done([]) };
    for (const [over, on] of [
      [{}, true],
      [{ conversations: done([talk("s1")]) }, false],
      [{ boards: done([post(7)]) }, false],
    ] as const) {
      h.wide = { ...empty, ...over };
      render(tree(NOTES));
      expect(last().on).toBe(on);
      cleanup();
    }
  });

  it("under a short list the word that finds nothing is named, after everything else", () => {
    h.here = { hits: [hit("notes", "n1")], pending: false, error: null };
    h.wide = { documents: done([]), conversations: done([]), memories: done([]) };
    h.words = { waiting: false, answer: { missing: ["tarte"], near: { text: "raspberry tart", changed: [] }, each_found: false } };
    render(tree("/search?q=raspberry%20tarte&kb=notes"));
    const said = screen.getByText("“tarte” is the word that finds nothing.");
    const card = document.querySelector(".kb-search-card__link")!;
    expect(card.compareDocumentPosition(said) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    press("Search “raspberry tart”?");
    expect(where()).toMatch(/q=raspberry(\+|%20)tart(&|$)/);
  });

  it("with a filter on the documents the way out is the filter, unless a word that is there is near", () => {
    h.here = { hits: [], pending: false, error: null };
    h.wide = { ...h.wide, documents: done([]) };
    h.words = { waiting: false, answer: { missing: ["tarte"], near: null, each_found: false } };
    render(tree("/search?q=raspberry%20tarte&kb=notes&kind=documents&sort=title"));
    expect(screen.queryByText(/is the word that finds nothing/)).toBeNull();
    expect(screen.getAllByRole("button", { name: "Clear filter" }).length).toBeGreaterThan(0);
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
    expect(["here", "elsewhere", "conversations", "memories"].map((id) => group(id).querySelectorAll('[role="listitem"]').length)).toEqual([3, 3, 3, 3]);
    press("More conversations");
    expect(where()).toContain("kind=conversations");
    expect(titles()).toEqual(["Conversations"]);
    expect(rows()).toHaveLength(4);
    expect(screen.getByRole("button", { name: "Conversations" }).getAttribute("aria-pressed")).toBe("true");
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
  it("are for documents: an old address with one opens these, and nothing else is asked", () => {
    render(tree(`${NOTES}&tags=pm`));
    expect(screen.getByRole("button", { name: "Documents" }).getAttribute("aria-pressed")).toBe("true");
    expect(lastWide()).toMatchObject({ documents: true, conversations: false, memories: false, filters: { tags: ["pm"] } });
    expect(screen.getByRole("button", { name: "Filter, 1 in force" })).toBeTruthy();
    press("Remove filter: Tag: pm");
    expect(where()).not.toContain("tags");
    // The page stays on the documents: without a filter it would be All, and the rows would be others.
    expect(screen.getByRole("button", { name: "Documents" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("are left behind on the way to another kind", () => {
    render(tree(`${NOTES}&tags=pm&sort=title`));
    press("Memories");
    expect(where()).toBe(`${NOTES}&kind=memories`);
  });

  it("a folder is of one corpus: no other is asked", () => {
    render(tree(`${NOTES}&folder=plans`));
    expect(lastWide().documents).toBe(false);
    expect(titles()).toEqual(["In notes"]);
  });

  it("stay behind one button, under Documents alone", () => {
    for (const kind of ["", "&kind=conversations", "&kind=memories"]) {
      render(tree(NOTES + kind));
      expect(screen.queryByRole("button", { name: /^Filter/ })).toBeNull();
      cleanup();
    }
    render(tree(`${NOTES}&kind=documents`));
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

describe("under Conversations", () => {
  const TALKS = `${NOTES}&kind=conversations`;

  it("each line opens its own message", () => {
    render(tree(TALKS));
    expect(screen.getByRole("link", { name: "Open the conversation Talk s1" }).getAttribute("href")).toBe("/sessions/s1#t-000000000001");
    expect(screen.getByRole("link", { name: /nine tabs/ }).getAttribute("href")).toBe("/sessions/s1#t-000000000002");
  });

  it("a time and a project can be chosen, and one button takes both off when they leave nothing", async () => {
    h.wide.conversations = done([]);
    render(tree(TALKS));
    press("When: Any time");
    press("Last 7 days");
    expect(where()).toContain("when=week");
    press("Project: Any project");
    fireEvent.click(await screen.findByRole("button", { name: "kb" }));
    expect(where()).toContain("project=kb");
    expect(lastWide().talks).toMatchObject({ project: "kb", since_unix: expect.any(Number) });
    expect(screen.getByText("Nothing with these words and these choices.")).toBeTruthy();
    press("Take off the choices");
    expect(where()).toBe(TALKS);
  });

  it("one name of two projects shows both, and says so", () => {
    h.wide.conversations = { ...done([talk("s1")]), called: 2 };
    render(tree(`${TALKS}&project=kb`));
    const said = "2 projects have this name. All of them are here.";
    expect(group("conversations").textContent).toContain(said);
    cleanup();
    h.wide.conversations = { ...done([talk("s1")]), called: 1 };
    render(tree(`${TALKS}&project=kb`));
    expect(group("conversations").textContent).not.toContain("have this name");
  });

  it("the choices are not carried to another kind", () => {
    render(tree(`${TALKS}&when=today&project=kb`));
    press("All");
    expect(where()).toBe(NOTES);
    expect(lastWide().talks).toBeUndefined();
  });

  it("what is about the same thing is one closed line, and opens by itself only when nothing holds the words", () => {
    h.wide.conversations = done([talk("s1")], [], [about("s2")]);
    render(tree(TALKS));
    const line = () => screen.getByRole("button", { name: "About the same thing" });
    expect(line().getAttribute("aria-expanded")).toBe("false");
    expect(rows()).toEqual(["Talk s1"]);
    press("About the same thing");
    expect(rows()).toEqual(["Talk s1", "About s2"]);
    cleanup();
    h.wide.conversations = done([], [], [about("s2")]);
    render(tree(TALKS));
    expect(line().getAttribute("aria-expanded")).toBe("true");
    expect(rows()).toEqual(["About s2"]);
  });

  it("runs that worked by themselves are one closed line after every group, and never 'nothing'", () => {
    h.wide.conversations = { ...done([talk("s1")], [], [about("s2")]), runs: [talk("r1"), talk("r2")] };
    render(tree(NOTES));
    const line = () => screen.getByRole("button", { name: /^\d runs? that worked/ });
    expect(line().textContent).toBe("2 runs that worked by themselves");
    expect(line().getAttribute("aria-expanded")).toBe("false");
    expect(parts()).toEqual(["here", "conversations", "elsewhere", "memories", "runs", "near"]);
    const before = rows();
    expect(before).not.toContain("Talk r1");
    press("2 runs that worked by themselves");
    expect(rows()).toEqual([...before, "Talk r1", "Talk r2"]);
    // The keyboard goes through them, and on to what is only near.
    press("Close matches");
    const at = Array.from(document.querySelectorAll<HTMLElement>("[data-kb-index]")).map((e) => Number(e.dataset.kbIndex));
    expect(at).toEqual(at.map((_, i) => i));
    cleanup();
    h.wide.conversations = { ...done<FoundConversation>([]), runs: [talk("r1")] };
    render(tree(TALKS));
    expect(line().textContent).toBe("1 run that worked by itself");
    expect(line().getAttribute("aria-expanded")).toBe("true");
    expect(rows()).toEqual(["Talk r1"]);
    expect(screen.queryByText(/^Nothing/)).toBeNull();
  });

  it("the words are not kept among the last searches", () => {
    render(tree(TALKS));
    fireEvent.click(screen.getByRole("link", { name: "Open the conversation Talk s1" }));
    expect(where()).toMatch(/^\/sessions\/s1/);
    expect(h.recordSearch).not.toHaveBeenCalled();
  });
});

describe("under Memories", () => {
  const MEMORIES = `${NOTES}&kind=memories`;

  it("the same time and project can be chosen as for conversations", async () => {
    h.wide.memories = done([]);
    render(tree(MEMORIES));
    press("When: Any time");
    press("Yesterday");
    press("Project: Any project");
    fireEvent.click(await screen.findByRole("button", { name: "kb" }));
    expect(lastWide().kept).toMatchObject({ project: "kb", since_unix: expect.any(Number), until_unix: expect.any(Number) });
    expect(lastWide().talks).toBeUndefined();
    press("Take off the choices");
    expect(where()).toBe(MEMORIES);
  });

  it("no choice is in sight under All, and none works there", () => {
    render(tree(`${NOTES}&when=today&project=kb`));
    expect(screen.queryByRole("button", { name: /^(When|Project)/ })).toBeNull();
    expect(lastWide()).toMatchObject({ talks: undefined, kept: undefined, posts: undefined });
  });
});

describe("under Boards", () => {
  const BOARDS = `${NOTES}&kind=boards`;
  beforeEach(() => {
    h.slates = [
      { slug: "attic", updated_unix: 1 },
      { slug: "garden", updated_unix: 2 },
    ];
  });

  it("one board can be chosen, the last used first", () => {
    render(tree(BOARDS));
    press("Board: All boards");
    const list = within(screen.getByRole("group", { name: "Board" }));
    expect(list.getAllByRole("button").map((b) => b.textContent)).toEqual(["All boards", "garden", "attic"]);
    press("attic");
    expect(where()).toContain("board=attic");
    expect(lastWide().posts).toEqual({ board: "attic" });
  });

  it("a time can be chosen", () => {
    h.wide.boards = done([]);
    render(tree(BOARDS));
    press("When: Any time");
    press("Today");
    expect(lastWide().posts).toMatchObject({ since_unix: expect.any(Number) });
    press("Take off the choices");
    expect(where()).toBe(BOARDS);
  });

  it("a board that could not be read is named", () => {
    h.wide.boards = done([post(7)], ["attic"]);
    render(tree(BOARDS));
    expect(within(group("boards")).getByRole("status").textContent).toContain("No answer from: attic.");
  });

  it("the keyboard unfolds a post that no board draws any more", () => {
    h.wide.boards = done([post(7, { open_at: undefined, state: "closed", body: "The whole text." })]);
    render(tree(BOARDS));
    (document.activeElement as HTMLElement).blur();
    key("j");
    key("Enter");
    expect(where()).toBe(BOARDS);
    expect(screen.getByText("The whole text.")).toBeTruthy();
  });
});

describe("a pasted link or id", () => {
  const thing: Thing = {
    thing: { kind: "conversation", ref: "0b1b1b1b-2222-3333-4444-555555555555", id: "0b1b1b1b-2222-3333-4444-555555555555", title: "The shed", tool: "omp" },
  };

  it("is a row on top, and the search is done all the same", () => {
    h.wide.reference = done([thing]);
    render(tree(`/search?q=${thing.thing.id}&kb=notes`));
    expect(parts()[0]).toBe("open");
    expect(rows()[0]).toBe("Open: conversation “The shed”");
    expect(lastWide()).toMatchObject({ reference: true, conversations: true });
  });

  it("Enter in the field searches and opens nothing", () => {
    h.wide.reference = done([thing]);
    render(tree(`/search?q=${thing.thing.id}&kb=notes`));
    fireEvent.submit(screen.getByRole("searchbox").closest("form") ?? screen.getByRole("searchbox"));
    fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Enter" });
    expect(where()).toMatch(/^\/search/);
  });

  it("the beginning of an id that fits more than one asks for more signs", () => {
    h.wide.reference = { ...done([thing]), more: true };
    render(tree("/search?q=019a3f2c&kb=notes"));
    expect(screen.getByText("More begin like this. Add more signs of the id.")).toBeTruthy();
  });

  it("every document of a name is shown under All: no other page lists them", () => {
    const named = (kb: string): Thing => ({ thing: { kind: "document", ref: `${kb}/3f2a9c01b7de`, id: "3f2a9c01b7de", kb, title: kb }, path: "plan.html" });
    h.wide.reference = done(["a1", "a2", "a3", "a4", "a5"].map(named));
    render(tree("/search?q=plan.html&kb=notes"));
    expect(group("open").querySelectorAll('[role="listitem"]')).toHaveLength(5);
  });

  it("plain words are not looked up", () => {
    render(tree(NOTES));
    expect(lastWide().reference).toBe(false);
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
    for (let i = 0; i < 3; i++) key("j");
    key("Enter");
    expect(h.recordSearch).toHaveBeenCalledWith("notes", "tabs");
    expect(where()).toMatch(/^\/sessions\/s1/);
    // Its arrow back leads to these results.
    expect(JSON.parse(screen.getByTestId("said").textContent ?? "")).toEqual({ from: NOTES });
  });

  it("stays on its row when a group arrives", () => {
    h.wide.documents = part("waiting");
    const view = render(tree(NOTES));
    (document.activeElement as HTMLElement).blur();
    key("j");
    key("j");
    expect(document.querySelector('[data-kb-cursor="true"] .kb-search-card__link')?.textContent).toBe("n2");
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
